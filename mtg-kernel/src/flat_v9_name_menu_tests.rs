//! FlatV9 and the as-enters questions for a name, a type, a color, a copy or
//! a life payment that open while another spell or ability still resolves.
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

/// `actor` gets `name` onto the battlefield by `way`. The run stops at the
/// first menu that `ready` accepts for the entering card. `extra` adds cards
/// to the state first.
fn enter_until_v1(
    actor: PlayerId,
    name: &str,
    way: WayV1,
    extra: impl FnOnce(&mut GameState),
    ready: impl Fn(&[ActionSemanticV1], ObjectId) -> bool,
) -> (RunV1, ObjectId) {
    let opponent = actor.opponent();
    let theirs = matches!(way, WayV1::TheirShowAndTell | WayV1::OathOfDruids);
    let mut state = cube_ready_v1(if theirs { opponent } else { actor });
    // Names, types and lands that the questions can offer, all public.
    put(&mut state, opponent, "Black Lotus", Zone::Battlefield);
    put(&mut state, opponent, "Wasteland", Zone::Graveyard);
    put(&mut state, actor, "Llanowar Elves", Zone::Graveyard);
    extra(&mut state);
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
    match way {
        WayV1::UrzasSaga | WayV1::OathOfDruids => {}
        WayV1::GoblinWelder => run.take("activate", activate_v1(producer, None)),
        _ => run.take("cast or play", |row| {
            cast_v1(producer)(row)
                || matches!(row, ActionSemanticV1::PlayLand { source, .. }
                    if source.arena_id == producer.0)
        }),
    }
    drive_until_v1(
        &mut run,
        card,
        |menu| {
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
            // Oath of Druids: reveal. No attack.
            boolean_v1(menu, true)
        },
        |menu| ready(menu, card),
    );
    (run, card)
}

/// The run at `name`'s own question.
fn question_v1(actor: PlayerId, name: &str, way: WayV1) -> (RunV1, ObjectId) {
    let (mut run, card) = enter_until_v1(actor, name, way, |_| {}, asks_v1);
    run.visit();
    (run, card)
}

/// The name of the card whose effect is suspended while `card` asks.
fn suspended_v1(run: &RunV1, card: ObjectId) -> Option<String> {
    let pending = run.state().engine.pending_effect.as_ref()?;
    let source = pending.resolving_item.source;
    (source != card).then(|| run.state().objects.get(source).name.to_string())
}

/// Every card with such a question, and the ways in that its type allows.
const CARDS_V1: &[(&str, &[WayV1])] = {
    use WayV1::*;
    &[
        (
            "Serra's Emissary",
            &[
                Ordinary,
                ShowAndTell,
                TheirShowAndTell,
                Flash,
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
                Flash,
                Tinker,
                OathOfDruids,
                GoblinWelder,
                Reanimate,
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
        ("Alpine Moon", &[Ordinary, ShowAndTell, TheirShowAndTell]),
    ]
};

/// Prints what FlatV9 makes of every question of `CARDS_V1[index]`.
fn table_v1(index: usize) {
    let mut lines = Vec::new();
    let (name, ways) = CARDS_V1[index];
    for &way in ways {
        for actor in SEATS {
            let line = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                let (mut run, card) = question_v1(actor, name, way);
                let visit = run.visits.last().unwrap();
                let text = format!(
                    "suspended {:?} | {} | {:?} | {} | {}",
                    suspended_v1(&run, card),
                    visit.menu,
                    visit.outcome,
                    visit.digest.as_deref().unwrap_or("-"),
                    run.invariance
                        .first()
                        .map_or("-".to_owned(), |(_, text)| text.chars().take(200).collect()),
                );
                let last = run.menu().len() - 1;
                run.answer(last);
                run.settle(|_, _| None);
                let zone = run.state().objects.get(card).zone;
                let others: Vec<_> = run
                    .refusals()
                    .into_iter()
                    .map(|(seat, menu, outcome)| format!("{seat} {menu} {outcome:?}"))
                    .collect();
                format!("{text} | then {zone:?} | refusals {others:?}")
            }))
            .unwrap_or_else(|error| {
                let text = error
                    .downcast_ref::<String>()
                    .cloned()
                    .or_else(|| error.downcast_ref::<&str>().map(|text| (*text).to_owned()))
                    .unwrap_or_default();
                format!("PANIC {}", text.chars().take(1500).collect::<String>())
            });
            lines.push(format!("TABLE {name} | {way:?} | {actor:?} | {line}"));
        }
    }
    panic!("\n{}", lines.join("\n"));
}

macro_rules! tables_v1 {
    ($($test:ident $index:literal)*) => {$(
        #[test]
        fn $test() {
            table_v1($index);
        }
    )*};
}

tables_v1! {
    flat_v9_name_menus_table_emissary 0
    flat_v9_name_menus_table_needle 1
    flat_v9_name_menus_table_revoker 2
    flat_v9_name_menus_table_cavern 3
    flat_v9_name_menus_table_courtyard 4
    flat_v9_name_menus_table_lair 5
    flat_v9_name_menus_table_deeps 6
    flat_v9_name_menus_table_triumph 7
    flat_v9_name_menus_table_plague 8
    flat_v9_name_menus_table_processor 9
    flat_v9_name_menus_table_moon 10
}
