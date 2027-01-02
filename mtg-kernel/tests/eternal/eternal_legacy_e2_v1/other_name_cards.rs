//! Disruptor Flute, Anointed Peacekeeper, Phyrexian Revoker and Petrified
//! Hamlet name either face of a double-faced card (#1828).

use super::*;
use mtg_kernel::eternal_legacy_e5b_v1::hamlet_name_options;
use mtg_kernel::eternal_lurrus_v1::needle_name_options;
use mtg_kernel::eternal_vintage_v1::nameable_definitions;

const FLUTE: &str = "Disruptor Flute";
const PEACEKEEPER: &str = "Anointed Peacekeeper";
const REVOKER: &str = "Phyrexian Revoker";
const HAMLET: &str = "Petrified Hamlet";
const STUDENT: &str = "Tamiyo, Inquisitive Student";
const JACE: &str = "Jace, Vryn's Prodigy";
const SINK: &str = "Sink into Stupor";

/// `me`'s first main phase.
fn main_phase(me: PlayerId) -> GameState {
    let mut state = islands();
    state.active_player = me;
    state.priority_player = me;
    state
}

/// The number of options in the question that `source` asks `me`.
fn asked(state: &mut GameState, me: PlayerId, source: ObjectId) -> u16 {
    match settle(state) {
        Some(Decision::ChooseEffectOption {
            player,
            source: asking,
            option_count,
        }) => {
            assert_eq!((player, asking), (me, source));
            option_count
        }
        other => panic!("expected a question, got {other:?}"),
    }
}

/// `me` casts `namer` up to the choice of a name. Disruptor Flute and Anointed
/// Peacekeeper ask for a first letter before that, here the one of `card`.
/// Returns the front names offered, in menu order, and the number of options.
fn cast_namer(state: &mut GameState, me: PlayerId, namer: &str, card: &str) -> (Vec<u16>, u16) {
    let source = put(state, me, namer, Zone::Hand);
    if namer == PEACEKEEPER {
        pool(state, me, &[ManaColor::W], 0);
    }
    pool(state, me, &[], 2);
    cast(state, source, &[]);
    let count = asked(state, me, source);
    if namer == REVOKER {
        let mut fronts = needle_name_options(state, me);
        fronts.retain(|&id| !CARD_DEFS[usize::from(id)].has_type(CardType::Land));
        return (fronts, count);
    }
    let id = card_id_by_name(card).unwrap();
    let mut letters = nameable_definitions().iter();
    let letter = letters.position(|ids| ids.contains(&id)).unwrap();
    let option = u16::try_from(letter).unwrap();
    act(state, Action::ChooseEffectOption(option));
    let count = asked(state, me, source);
    (nameable_definitions()[letter].clone(), count)
}

/// The place of the front name of `card` in the menu.
fn front_option(fronts: &[u16], card: &str) -> u16 {
    let id = card_id_by_name(card).unwrap();
    let option = fronts.iter().position(|&named| named == id).unwrap();
    u16::try_from(option).unwrap()
}

/// The name that the only `namer` has saved.
fn chosen(state: &GameState, namer: &str) -> serde_json::Value {
    let rows = match namer {
        FLUTE => "/eternal_v1/s1a/flute_names",
        PEACEKEEPER => "/eternal_v1/vintage/chosen_names",
        REVOKER => "/eternal_v1/e7b/revoker_names",
        HAMLET => "/eternal_v1/e5b/hamlet_names",
        _ => panic!("{namer} chooses no name"),
    };
    let saved = serde_json::to_value(state).unwrap();
    let rows = saved.pointer(rows).expect("a saved name");
    assert_eq!(rows.as_array().unwrap().len(), 1, "{namer}");
    rows[0][1].clone()
}

/// Chooses `option` and lets everything resolve, loaded from a save before and
/// after the answer if `reload`.
fn choose(state: &GameState, option: u16, reload: bool) -> GameState {
    let load = |state: GameState| if reload { restored(&state) } else { state };
    let mut state = load(state.clone());
    act(&mut state, Action::ChooseEffectOption(option));
    settled(&mut state);
    load(state)
}

/// The option that names the back of `card`. The back names follow the front
/// names, so the front names keep their places.
fn back_option(state: &GameState, namer: &str, card: &str, fronts: usize, count: u16) -> u16 {
    let [_, back] = names_of(card);
    (u16::try_from(fronts).unwrap()..count)
        .find(|&option| chosen(&choose(state, option, false), namer) == back)
        .unwrap_or_else(|| panic!("{namer} doesn't offer the back of {card}"))
}

/// Whether the player who controls `card` can activate its first ability in
/// their next main phase, with `mana` colorless mana.
fn usable_with(state: &GameState, card: ObjectId, mana: u8) -> bool {
    let mut state = state.clone();
    let controller = state.objects.get(card).controller;
    pass_until(&mut state, |state| {
        state.active_player == controller && state.step == Step::Main1
    });
    pool(&mut state, controller, &[], mana);
    let offered = activatable(&mut state, card, 0);
    if !offered {
        assert!(engine::step(&mut state, Action::ActivateAbility(card, 0)).is_err());
    }
    offered
}

/// The opponent's Tamiyo is a planeswalker, their Jace is a creature. Only the
/// name of the face that is up counts: Flute and Revoker stop its ability, and
/// Peacekeeper makes it cost {2} more.
#[test]
fn issue1828_flute_peacekeeper_and_revoker_can_name_either_face() {
    for namer in [FLUTE, PEACEKEEPER, REVOKER] {
        for (card, back_is_up) in [(STUDENT, true), (JACE, false)] {
            for me in [P0, P1] {
                let (mut state, object) = facing(me, card, back_is_up);
                let (fronts, count) = cast_namer(&mut state, me, namer, card);
                let front = front_option(&fronts, card);
                let back = back_option(&state, namer, card, fronts.len(), count);
                for (option, name, is_up) in [(front, 0, !back_is_up), (back, 1, back_is_up)] {
                    for reload in [false, true] {
                        let label = format!("{namer}, {card}, name {name}, {me:?}, {reload}");
                        let state = choose(&state, option, reload);
                        assert_eq!(chosen(&state, namer), names_of(card)[name], "{label}");
                        for mana in [0, 2] {
                            let usable = !is_up || (namer == PEACEKEEPER && mana == 2);
                            assert_eq!(usable_with(&state, object, mana), usable, "{label}");
                        }
                    }
                }
            }
        }
    }
}

/// Tamiyo is cast as her front face, so the name of her back adds nothing to
/// the cost of the spell.
#[test]
fn issue1828_the_name_of_a_back_face_does_not_tax_the_front_spell() {
    for namer in [FLUTE, PEACEKEEPER] {
        for me in [P0, P1] {
            let mut state = main_phase(me);
            let (fronts, count) = cast_namer(&mut state, me, namer, STUDENT);
            let front = front_option(&fronts, STUDENT);
            let back = back_option(&state, namer, STUDENT, fronts.len(), count);
            for (option, one_mana_is_enough) in [(front, false), (back, true)] {
                let mut state = choose(&state, option, true);
                let opponent = me.opponent();
                pass_until(&mut state, |state| {
                    state.active_player == opponent && state.step == Step::Main1
                });
                let student = put(&mut state, opponent, STUDENT, Zone::Hand);
                pool(&mut state, opponent, &[ManaColor::U], 0);
                let castable = castable(&mut state, student);
                assert_eq!(castable, one_mana_is_enough, "{namer}, {me:?}");
            }
        }
    }
}

/// Phyrexian Revoker needs a nonland name, so the land side of Sink into Stupor
/// isn't offered. The opponent's hand adds no name, and the chooser's own hand
/// adds a front name only.
#[test]
fn issue1828_phyrexian_revoker_offers_no_land_side_and_no_hidden_card() {
    for me in [P0, P1] {
        let mut state = main_phase(me);
        put(&mut state, me.opponent(), SINK, Zone::Graveyard);
        put(&mut state, me.opponent(), STUDENT, Zone::Hand);
        put(&mut state, me, JACE, Zone::Hand);
        let (_, count) = cast_namer(&mut state, me, REVOKER, SINK);
        let mut fronts = [SINK, JACE, REVOKER].map(|name| card_id_by_name(name).unwrap());
        fronts.sort_unstable();
        let menu: Vec<_> = (0..count)
            .map(|option| chosen(&choose(&state, option, false), REVOKER))
            .collect();
        assert_eq!(menu, fronts.map(|id| serde_json::json!(id)), "{me:?}");
    }
}

/// A game that an older program saved at the choice of a name keeps the list it
/// was saved with, without the back names, and plays on.
#[test]
fn issue1828_an_older_question_of_disruptor_flute_plays_on() {
    for me in [P0, P1] {
        let (mut state, jace) = facing(me, JACE, false);
        let (fronts, _) = cast_namer(&mut state, me, FLUTE, JACE);
        let mut saved = serde_json::to_value(&state).unwrap();
        let options = "/engine/pending_effect/choice/ChooseOption/options";
        let options = saved.pointer_mut(options).unwrap().as_array_mut().unwrap();
        options.truncate(fronts.len());
        let mut state: GameState = serde_json::from_value(saved).unwrap();
        let Decision::ChooseEffectOption { option_count, .. } = next(&mut state) else {
            panic!("{me:?}: the question is gone");
        };
        assert_eq!(usize::from(option_count), fronts.len());
        let state = choose(&state, front_option(&fronts, JACE), true);
        assert_eq!(chosen(&state, FLUTE), names_of(JACE)[0]);
        assert!(!usable_with(&state, jace, 0), "{me:?}");
    }
}

/// Petrified Hamlet names the land side of Sink into Stupor, which then taps
/// for {C} too. The front is no land, so its name isn't offered.
#[test]
fn issue1828_petrified_hamlet_can_name_a_land_side() {
    let fronts = hamlet_name_options();
    assert!(!fronts.contains(&card_id_by_name(SINK).unwrap()));
    for me in [P0, P1] {
        let mut state = main_phase(me);
        let springs = put(&mut state, me, SINK, Zone::Hand);
        act(&mut state, Action::PlayLand(springs));
        // It enters untapped for 3 life.
        act(&mut state, Action::ChooseEffectOption(1));
        assert!(!state.objects.get(springs).tapped);
        state.players[me.index()].lands_played_this_turn = 0;
        let hamlet = put(&mut state, me, HAMLET, Zone::Hand);
        act(&mut state, Action::PlayLand(hamlet));
        let count = asked(&mut state, me, hamlet);
        let back = back_option(&state, HAMLET, SINK, fronts.len(), count);
        for (option, granted) in [(0, false), (back, true)] {
            for reload in [false, true] {
                let mut state = choose(&state, option, reload);
                next(&mut state);
                let tap = Action::ActivateManaAbilityChoice(springs, ManaColor::C);
                let label = format!("option {option}, {me:?}, {reload}");
                assert_eq!(engine::step(&mut state, tap).is_ok(), granted, "{label}");
                let mana = state.players[me.index()].mana_pool[ManaColor::C.pool_index()];
                assert_eq!(mana, u8::from(granted), "{label}");
            }
        }
    }
}
