//! FlatV9 and the as-enters questions for a name, a type, a color, a copy or
//! a life payment that a card asks while another spell or ability may still
//! be resolving.
//!
//! The engine asks these questions before it goes on with a suspended effect
//! (`eternal_cards_v1::e3::entry_choice_issuer_v1`). Each scenario plays real
//! engine entries on a session from the production reset (`RunV1::cube`), for
//! both seats, and stops at the question.

use super::*;

/// How the asking card gets onto the battlefield.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum WayV1 {
    /// Cast from hand, or played as a land.
    Ordinary,
    ShowAndTell,
    /// The other player's Show and Tell.
    TheirShowAndTell,
    Flash,
    Tinker,
    /// Chapter III of Urza's Saga.
    UrzasSaga,
    OathOfDruids,
    CropRotation,
    GoblinWelder,
    Reanimate,
}

/// The menu is `card`'s own question: numbered options, or their colors.
fn asks_v1(menu: &[ActionSemanticV1], card: ObjectId) -> bool {
    !menu.is_empty()
        && menu.iter().all(|row| match row {
            ActionSemanticV1::ChooseEffectOption { source, .. }
            | ActionSemanticV1::ChooseEffectColor { source, .. } => source.arena_id == card.0,
            _ => false,
        })
}

fn slug_v1(text: &str) -> String {
    text.to_lowercase()
        .replace(['\'', ','], "")
        .replace(' ', "-")
}

/// Plays until `ready`: each decision takes `pick`'s row, else a row naming
/// `card`, else Pass, else the first row.
fn drive_until_v1(
    run: &mut RunV1,
    card: ObjectId,
    pick: impl Fn(&[ActionSemanticV1]) -> Option<usize>,
    ready: impl Fn(&[ActionSemanticV1]) -> bool,
) {
    for _ in 0..48 {
        let menu = run.menu();
        if ready(&menu) {
            return;
        }
        let index = pick(&menu)
            .or_else(|| menu.iter().position(object_target_v1(card)))
            .or_else(|| menu.iter().position(is_pass_v1))
            .unwrap_or(0);
        run.answer(index);
    }
    panic!("{}: the question never came\n{}", run.label, run.text());
}

/// `actor` gets `name` onto the battlefield by `way`, as a copy of the
/// actor's `donor` if there is one. The run stops at the entering card's
/// question, with that decision visited.
fn question_v1(actor: PlayerId, name: &str, way: WayV1, donor: Option<&str>) -> (RunV1, ObjectId) {
    let opponent = actor.opponent();
    let theirs = matches!(way, WayV1::TheirShowAndTell | WayV1::OathOfDruids);
    let mut state = cube_ready_v1(if theirs { opponent } else { actor });
    // Names, types and lands that the questions can offer, all public.
    put(&mut state, opponent, "Black Lotus", Zone::Battlefield);
    put(&mut state, opponent, "Wasteland", Zone::Graveyard);
    put(&mut state, actor, "Llanowar Elves", Zone::Graveyard);
    if name == "Theorist's Sanctum" {
        // Without a Jace it enters tapped and asks nothing.
        put(&mut state, actor, "Jace, the Mind Sculptor", Zone::Hand);
    }
    let donor = donor.map(|donor| put(&mut state, actor, donor, Zone::Battlefield));
    let zone = match way {
        WayV1::Tinker | WayV1::UrzasSaga | WayV1::OathOfDruids | WayV1::CropRotation => {
            Zone::Library
        }
        WayV1::GoblinWelder | WayV1::Reanimate => Zone::Graveyard,
        _ => Zone::Hand,
    };
    let card = put(&mut state, actor, name, zone);
    if zone == Zone::Library {
        let library = &mut state.players[actor.index()].library;
        library.retain(|other| *other != card);
        library.insert(2, card);
    }
    let caster = if theirs { opponent } else { actor };
    let mut fodder = None;
    let producer = match way {
        WayV1::Ordinary => card,
        WayV1::ShowAndTell | WayV1::TheirShowAndTell => {
            put(&mut state, caster, "Show and Tell", Zone::Hand)
        }
        WayV1::Flash => put(&mut state, actor, "Flash", Zone::Hand),
        WayV1::Tinker => {
            fodder = Some(put(&mut state, actor, "Sol Ring", Zone::Battlefield));
            put(&mut state, actor, "Tinker", Zone::Hand)
        }
        WayV1::UrzasSaga => {
            let saga = put(&mut state, actor, "Urza's Saga", Zone::Battlefield);
            state.objects.get_mut(saga).counters.lore = 2;
            crate::event::add_lore_counters(&mut state, saga, 1).unwrap();
            saga
        }
        WayV1::OathOfDruids => {
            put(&mut state, opponent, "Llanowar Elves", Zone::Battlefield);
            put(&mut state, actor, "Oath of Druids", Zone::Battlefield)
        }
        WayV1::CropRotation => {
            put(&mut state, actor, "Forest", Zone::Battlefield);
            put(&mut state, actor, "Crop Rotation", Zone::Hand)
        }
        WayV1::GoblinWelder => {
            fodder = Some(put(&mut state, actor, "Sol Ring", Zone::Battlefield));
            put(&mut state, actor, "Goblin Welder", Zone::Battlefield)
        }
        WayV1::Reanimate => put(&mut state, actor, "Reanimate", Zone::Hand),
    };
    for color in [
        ManaColor::W,
        ManaColor::U,
        ManaColor::B,
        ManaColor::R,
        ManaColor::G,
        ManaColor::C,
    ] {
        add_mana_v1(&mut state, caster, &[(color, 4)]);
    }
    let label = format!("name-menu-{}-{way:?}", slug_v1(name));
    let mut run = RunV1::cube(label_v1(&label, actor), actor, state);
    if let Some(donor) = donor {
        // The donor was put there without its own answer.
        run.expect("the donor's question", |menu| asks_v1(menu, donor));
        run.answer(0);
    }
    match way {
        WayV1::UrzasSaga | WayV1::OathOfDruids => {}
        WayV1::GoblinWelder => run.take("activate", activate_v1(producer, None)),
        _ => run.take("cast or play", |row| {
            cast_v1(producer)(row)
                || matches!(row, ActionSemanticV1::PlayLand { source, .. }
                    if source.arena_id == producer.0)
        }),
    }
    let pick = |menu: &[ActionSemanticV1]| -> Option<usize> {
        // Tinker's sacrifice and Goblin Welder's trade.
        if let Some(index) =
            fodder.and_then(|fodder| menu.iter().position(object_target_v1(fodder)))
        {
            return Some(index);
        }
        // The other player shows nothing under Show and Tell.
        let others = menu.iter().any(|row| {
            matches!(row, ActionSemanticV1::ChooseEffectTarget { actor: seat, .. }
                | ActionSemanticV1::FinishEffectSelection { actor: seat, .. }
                if *seat == PlayerSeatV1::from(opponent))
        });
        if others {
            if let Some(index) = menu.iter().position(is_finish_v1) {
                return Some(index);
            }
        }
        // Oath of Druids: reveal.
        boolean_v1(menu, true)
    };
    if let Some(donor) = donor {
        drive_until_v1(&mut run, card, pick, |menu| {
            effect_source_v1(menu) == Some(card)
        });
        copy_donor_v1(&mut run, donor);
    }
    drive_until_v1(&mut run, card, pick, |menu| asks_v1(menu, card));
    run.visit();
    (run, card)
}

/// The name of the card whose effect is suspended while `card` asks.
fn suspended_v1(run: &RunV1, card: ObjectId) -> Option<String> {
    let pending = run.state().engine.pending_effect.as_ref()?;
    let source = pending.resolving_item.source;
    (source != card).then(|| run.state().objects.get(source).name.to_string())
}

/// The FlatV9 rule's own answer for the live menu.
fn proven_source_v1(session: &FastActorSessionV1) -> Option<ObjectId> {
    let (origin, candidates) = session.current_origin_and_candidates_v9().unwrap();
    crate::flat_policy_v6::interposed_source_v1(session.game_state(), origin, candidates)
}

// ---- Flash: its payment is still to come ----------------------------------------

/// The cards that ask while Flash waits for its payment: by themselves, or
/// as what the entering creature copies.
const UNDER_FLASH_V1: &[(&str, Option<&str>)] = &[
    ("Serra's Emissary", None),
    ("Phyrexian Revoker", None),
    ("Phyrexian Metamorph", Some("Pithing Needle")),
    ("Phyrexian Metamorph", Some("Phyrexian Processor")),
    ("Phyrexian Metamorph", Some("Phyrexian Revoker")),
    ("Phyrexian Metamorph", Some("Serra's Emissary")),
    ("Phantasmal Image", Some("Phyrexian Revoker")),
    ("Phantasmal Image", Some("Serra's Emissary")),
];

/// Flash puts the creature onto the battlefield and then lets its player pay
/// or sacrifice. The creature's own question comes first, while Flash is
/// suspended. FlatV9 reads it as numbered options without a marker, and the
/// game goes on.
fn assert_read_under_flash_v1(cases: &[(&str, Option<&str>)]) {
    let mut faults = Vec::new();
    for &(name, donor) in cases {
        for actor in SEATS {
            let (mut run, card) = question_v1(actor, name, WayV1::Flash, donor);
            let case = format!("{name} as {donor:?}, {actor:?}");
            let suspended = suspended_v1(&run, card);
            let visit = run.visits.last().unwrap();
            let (outcome, predecessor) = (visit.outcome, visit.predecessor);
            let asked = format!(
                "{case}: suspended {suspended:?}, {} {outcome:?}, before FlatV9 {predecessor:?}",
                visit.menu
            );
            eprintln!("QUESTION {asked}");
            // The older encoders keep their refusal.
            if suspended.as_deref() != Some("Flash")
                || outcome != OutcomeV1::Encodes
                || predecessor != action_v1(A::InvalidActionReference)
                || proven_source_v1(&run.session) != Some(card)
            {
                faults.push(asked);
                continue;
            }
            let (observation, _) = python_input_v1(&run.session);
            assert!(observation["extensions"].is_object(), "{case}");
            assert!(
                observation["extensions"]["flat_v9"]
                    .get("interposed_effect_choice")
                    .is_none(),
                "{case}: no marker"
            );
            let rows = run.menu().len();
            let (tensor, _) = encode_v1(&run.session).unwrap();
            let width = tensor.action_features.len() / rows;
            let options: Vec<_> = tensor.action_features.chunks(width).collect();
            if (1..rows).any(|index| options[..index].contains(&options[index])) {
                faults.push(format!("{case}: two options read the same"));
            }
            run.answer(0);
            let flash = run.state().engine.pending_effect.as_ref().unwrap();
            let flash = flash.resolving_item.source;
            run.expect("Flash's payment", |menu| options_of_v1(menu, flash, 2));
            run.answer(0);
            run.settle(|_, _| None);
            assert_eq!(
                run.state().objects.get(card).zone,
                Zone::Battlefield,
                "{case}\n{}",
                run.text()
            );
            if !run.refusals().is_empty() {
                faults.push(format!("{case}: refusals\n{}", run.text()));
            }
            // Rebuilding the state, other object numbers and other hidden
            // cards don't change what the network reads.
            if !run.invariance.is_empty() {
                faults.push(format!("{case}: {:?}", run.invariance));
            }
        }
    }
    assert!(faults.is_empty(), "\n{}", faults.join("\n"));
}

#[test]
fn flat_v9_name_menus_under_flash_encode() {
    assert_read_under_flash_v1(&UNDER_FLASH_V1[..2]);
}

#[test]
fn flat_v9_name_menus_of_a_metamorph_under_flash_encode() {
    assert_read_under_flash_v1(&UNDER_FLASH_V1[2..6]);
}

#[test]
fn flat_v9_name_menus_of_an_image_under_flash_encode() {
    assert_read_under_flash_v1(&UNDER_FLASH_V1[6..]);
}

/// Only the menu that the engine's chain issues is read: another number of
/// options, another source, another player and relabeled rows refuse.
#[test]
fn flat_v9_name_menus_that_the_engine_did_not_ask_refuse() {
    use crate::engine::Decision as D;
    use crate::policy_surface_v5::PolicyDecisionV5;
    use crate::surface::SurfaceDecision;
    for actor in SEATS {
        let (run, card) = question_v1(actor, "Serra's Emissary", WayV1::Flash, None);
        assert_eq!(proven_source_v1(&run.session), Some(card));
        let lotus = run.state().players[actor.opponent().index()].battlefield[0];
        let lotus = crate::rl::card_ref(run.state(), lotus).unwrap();
        for change in ["options", "source", "player", "rows"] {
            let mut altered = run.session.clone();
            altered.alter_current_v9(|origin, candidates| {
                if let PolicyDecisionV5::Surface(SurfaceDecision::Decision(
                    D::ChooseEffectOption {
                        player,
                        source,
                        option_count,
                    },
                )) = origin
                {
                    match change {
                        "options" => *option_count -= 1,
                        "source" => *source = ObjectId(lotus.arena_id),
                        "player" => *player = player.opponent(),
                        _ => {}
                    }
                }
                if change == "options" {
                    candidates.pop();
                }
                for candidate in candidates.iter_mut() {
                    let ActionSemanticV1::ChooseEffectOption {
                        actor,
                        source,
                        option_index,
                        option_count,
                    } = candidate.semantic.clone()
                    else {
                        panic!("a numbered option");
                    };
                    candidate.semantic = match change {
                        "rows" => ActionSemanticV1::ChooseEffectColor {
                            actor,
                            source,
                            color: ManaColor::W,
                        },
                        _ => ActionSemanticV1::ChooseEffectOption {
                            actor: if change == "player" {
                                PlayerSeatV1::from(player_of_v1(actor).opponent())
                            } else {
                                actor
                            },
                            source: if change == "source" {
                                lotus.clone()
                            } else {
                                source
                            },
                            option_index,
                            option_count: option_count - u16::from(change == "options"),
                        },
                    };
                }
            });
            assert_eq!(proven_source_v1(&altered), None, "{change}");
            assert_ne!(encode_v1(&altered).err(), None, "{change}");
        }
    }
}

// ---- Every other way in: nothing is suspended ------------------------------------

/// Every card with such a question, and the other ways in that its type
/// allows. No effect is suspended any more when the card asks, so the menu
/// is the card's own and encodes as before.
const NOTHING_SUSPENDED_V1: &[(&str, &[WayV1])] = {
    use WayV1::*;
    &[
        (
            "Serra's Emissary",
            &[
                Ordinary,
                ShowAndTell,
                TheirShowAndTell,
                OathOfDruids,
                Reanimate,
            ],
        ),
        (
            "Pithing Needle",
            &[
                Ordinary,
                ShowAndTell,
                TheirShowAndTell,
                Tinker,
                UrzasSaga,
                GoblinWelder,
            ],
        ),
        (
            "Phyrexian Revoker",
            &[
                Ordinary,
                ShowAndTell,
                TheirShowAndTell,
                Tinker,
                OathOfDruids,
                GoblinWelder,
                Reanimate,
            ],
        ),
        (
            "Phyrexian Processor",
            &[
                Ordinary,
                ShowAndTell,
                TheirShowAndTell,
                Tinker,
                GoblinWelder,
            ],
        ),
        (
            "Cavern of Souls",
            &[Ordinary, ShowAndTell, TheirShowAndTell, CropRotation],
        ),
        (
            "Secluded Courtyard",
            &[Ordinary, ShowAndTell, TheirShowAndTell, CropRotation],
        ),
        (
            "Valgavoth's Lair",
            &[Ordinary, ShowAndTell, TheirShowAndTell, CropRotation],
        ),
        (
            "Echoing Deeps",
            &[Ordinary, ShowAndTell, TheirShowAndTell, CropRotation],
        ),
        ("Shared Triumph", &[Ordinary, ShowAndTell, TheirShowAndTell]),
        (
            "Engineered Plague",
            &[Ordinary, ShowAndTell, TheirShowAndTell],
        ),
        ("Alpine Moon", &[Ordinary, ShowAndTell, TheirShowAndTell]),
        #[cfg(feature = "popular-202612-fixtures")]
        (
            "Theorist's Sanctum",
            &[Ordinary, ShowAndTell, TheirShowAndTell, CropRotation],
        ),
    ]
};

/// The tensors of ordinary questions on the program before Flash's menus were
/// read. Both seats read the same.
const PINNED_QUESTIONS_V1: &[(&str, WayV1, &str)] = &[
    (
        "Serra's Emissary",
        WayV1::Ordinary,
        "55b154d30bb55ea980020ecf589ad94c5062152508a70d685f71ccb4a48f1d17",
    ),
    (
        "Pithing Needle",
        WayV1::Ordinary,
        "10f0f9a4052881d15e92be5443c22392ad9dcb58516d6e90fbab74fa11da0399",
    ),
    (
        "Pithing Needle",
        WayV1::Tinker,
        "f4bd513a96af73530e4d042686242c08c10ef7996015b9c4caa4fbd6d188feb2",
    ),
    (
        "Pithing Needle",
        WayV1::UrzasSaga,
        "d70187ed5a765d26449202c62bd0550aacbd6c23597c58155e9c9f6c0eaea3c8",
    ),
    (
        "Phyrexian Revoker",
        WayV1::Ordinary,
        "c7484700dbcf74ad0525f16e7d9e0a54dc316e41723ad554d26d00f0b6eb4692",
    ),
    (
        "Cavern of Souls",
        WayV1::Ordinary,
        "3531587d589c6268714a9de5d571b4fd44fa995bc7f8bf6571d5b137c6cc92c8",
    ),
];

fn assert_nothing_suspended_v1(cards: &[(&str, &[WayV1])]) {
    let mut faults = Vec::new();
    for &(name, ways) in cards {
        for &way in ways {
            for actor in SEATS {
                let (run, card) = question_v1(actor, name, way, None);
                let visit = run.visits.last().unwrap();
                let suspended = suspended_v1(&run, card);
                let asked = format!(
                    "{} | suspended {suspended:?} | {} | {:?} | {}",
                    run.label,
                    visit.menu,
                    visit.outcome,
                    visit.digest.as_deref().unwrap_or("-")
                );
                eprintln!("QUESTION {asked}");
                let pinned = PINNED_QUESTIONS_V1
                    .iter()
                    .find(|(card, by, _)| (*card, *by) == (name, way))
                    .map(|(_, _, digest)| *digest);
                if suspended.is_some()
                    || visit.outcome != OutcomeV1::Encodes
                    || proven_source_v1(&run.session).is_some()
                    || (pinned.is_some() && pinned != visit.digest.as_deref())
                {
                    faults.push(asked);
                }
            }
        }
    }
    assert!(faults.is_empty(), "\n{}", faults.join("\n"));
}

macro_rules! nothing_suspended_v1 {
    ($($test:ident $cards:expr;)*) => {$(
        #[test]
        fn $test() {
            assert_nothing_suspended_v1(&NOTHING_SUSPENDED_V1[$cards]);
        }
    )*};
}

nothing_suspended_v1! {
    flat_v9_name_menus_of_emissary_keep_their_bytes 0..1;
    flat_v9_name_menus_of_needle_keep_their_bytes 1..2;
    flat_v9_name_menus_of_revoker_keep_their_bytes 2..3;
    flat_v9_name_menus_of_processor_keep_their_bytes 3..4;
    flat_v9_name_menus_of_cavern_and_courtyard_keep_their_bytes 4..6;
    flat_v9_name_menus_of_lair_and_deeps_keep_their_bytes 6..8;
    flat_v9_name_menus_of_triumph_keep_their_bytes 8..9;
    flat_v9_name_menus_of_plague_keep_their_bytes 9..10;
    flat_v9_name_menus_of_moon_and_december_cards_keep_their_bytes 10..;
}

/// Each player shows a card with a question under one Show and Tell. Both
/// questions come after the spell, one after the other, each to its own
/// player.
#[test]
fn flat_v9_name_menus_of_both_players_under_show_and_tell_encode() {
    for actor in SEATS {
        let opponent = actor.opponent();
        let mut state = cube_ready_v1(actor);
        let emissary = put(&mut state, actor, "Serra's Emissary", Zone::Hand);
        let needle = put(&mut state, opponent, "Pithing Needle", Zone::Hand);
        let show = put(&mut state, actor, "Show and Tell", Zone::Hand);
        add_mana_v1(&mut state, actor, &[(ManaColor::U, 3)]);
        let mut run = RunV1::cube(label_v1("name-menu-both", actor), actor, state);
        run.take("cast Show and Tell", cast_v1(show));
        let mut asked = Vec::new();
        for _ in 0..2 {
            drive_until_v1(
                &mut run,
                emissary,
                |menu| menu.iter().position(object_target_v1(needle)),
                |menu| asks_v1(menu, emissary) || asks_v1(menu, needle),
            );
            let source = effect_source_v1(&run.menu()).unwrap();
            assert_eq!(suspended_v1(&run, source), None, "{}", run.text());
            asked.push((
                source,
                player_of_v1(decision_v1(&run.session).acting_player),
            ));
            run.answer(0);
        }
        assert_eq!(asked, [(needle, opponent), (emissary, actor)]);
        run.settle(|_, _| None);
        assert_eq!(run.refusals(), Vec::new(), "{}", run.text());
    }
}
