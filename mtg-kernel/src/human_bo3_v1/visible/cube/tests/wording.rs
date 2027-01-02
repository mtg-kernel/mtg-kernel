use super::*;
use crate::card_def::{card_id_by_name, CardDef, CARD_DEFS};
use crate::effect::{
    EffectOp as Op, LibraryCardFilter as Filter, LibrarySearchDestinationV1 as Destination,
    PlayerRef,
};
use crate::engine::{issue_and_step_for_test as act, Action};
use crate::eternal_cards_v1::EternalOpV1 as E;
use crate::ids::StackItemId;
use crate::rl_session::human_opening_v1::cube_client_state_for;
use crate::standard_cards_v1::StandardOpV1;
use crate::state::{GameState, ObjectLinkV4, Target};

const P0: PlayerId = PlayerId::P0;
const P1: PlayerId = PlayerId::P1;

fn definition(name: &str) -> &'static CardDef {
    &CARD_DEFS[usize::from(card_id_by_name(name).unwrap())]
}

fn eternal(effect: E) -> Op {
    Op::StandardV1(StandardOpV1::EternalV1(effect))
}

fn fixture(hidden: &str) -> GameState {
    let mut state = cube_client_state_for(P0);
    put(&mut state, P1, hidden, Zone::Hand);
    put(&mut state, P1, "Island", Zone::Hand);
    put(&mut state, P1, hidden, Zone::Library);
    state
}

fn resolve(mut state: GameState, actions: impl IntoIterator<Item = Action>) -> Session {
    for action in actions.into_iter().chain([Action::Pass, Action::Pass]) {
        act(&mut state, action).unwrap();
    }
    Session::from_cube_v1_engine_windows_fixture_state(state)
}

// Recover the original option order through the projector's permutation.
// A correct set of words on the wrong buttons must fail too.
fn offered(session: &Session) -> Vec<String> {
    let d = decision(session);
    let mut projector = Projector::new_v4(d.acting_player);
    let menu = projector.project_current(session, d).unwrap();
    let mut labels = vec![String::new(); menu.actions.len()];
    for (row, i) in menu
        .actions
        .into_iter()
        .zip(projector.pending.unwrap().engine_action_indexes)
    {
        labels[i as usize] = row.label;
    }
    labels
}

fn permanent(menu: &HumanDecisionV1, name: &str) -> String {
    let card = &menu.state.public.battlefield[0]
        .iter()
        .find(|c| c.stable.name == name)
        .unwrap()
        .stable;
    format!("{name} [{}]", card.handle)
}

#[test]
fn tamiyo_offers_catalog_letters_then_names_before_looking() {
    let mut baseline = None;
    let name = "Tamiyo, Collector of Tales";
    for hidden in ["Mountain", "Swamp"] {
        let mut state = fixture(hidden);
        let source = put(&mut state, P0, name, Zone::Battlefield);
        crate::planeswalker_v1::after_zone_change(&mut state, source, None);
        let bolt = put(&mut state, P0, "Lightning Bolt", Zone::Library);
        put(&mut state, P0, hidden, Zone::Library);
        let groups = resolve(state, [Action::ActivateAbility(source, 0)]);
        let first = offered(&groups);
        let catalog = crate::eternal_sideboard_s1b_v1::nameable_nonland();
        let prefix = format!("{name} [c1]");
        let mut expected_names = Vec::new();
        assert_eq!(first.len(), catalog.len());
        for (row, ids) in first.iter().zip(catalog) {
            let letter = CARD_DEFS[usize::from(ids[0])]
                .object_name
                .chars()
                .next()
                .unwrap()
                .to_ascii_uppercase();
            assert_eq!(*row, format!("{prefix}: Choose letter {letter}"));
            if letter == 'L' {
                expected_names = ids
                    .iter()
                    .map(|&id| format!("{prefix}: Name {}", CARD_DEFS[usize::from(id)].object_name))
                    .collect();
            }
        }
        let names = choose(&groups, ": Choose letter L");
        let second = offered(&names);
        assert_eq!(second, expected_names);
        let selected = choose(&names, ": Name Lightning Bolt");
        assert_eq!(selected.game_state().objects.get(bolt).zone, Zone::Hand);
        let menus = (first, second);
        assert_eq!(baseline.get_or_insert_with(|| menus.clone()), &menus);
    }
}

#[test]
fn protection_choices_follow_the_resolving_colors_including_colorless() {
    for (name, count) in [("Mother of Runes", 5), ("Giver of Runes", 6)] {
        let mut state = fixture("Mountain");
        let source = put(&mut state, P0, name, Zone::Battlefield);
        let target = put(&mut state, P0, "Llanowar Elves", Zone::Battlefield);
        let session = resolve(
            state,
            [
                Action::ActivateAbility(source, 0),
                Action::ChooseTarget(Target::Object(target)),
            ],
        );
        let source = permanent(&prompt(&session), name);
        let expected: Vec<_> = ["white", "blue", "black", "red", "green", "colorless"]
            .into_iter()
            .take(count)
            .map(|color| format!("{source}: Protection from {color} until end of turn"))
            .collect();
        assert_eq!(offered(&session), expected);
    }
}

#[test]
fn mana_and_energy_options_use_the_amount_and_colors_of_each_operation() {
    let session = mana_choice(fixture("Mountain"));
    let colors = ["W", "U", "B", "R", "G"];
    let mut expected = Vec::new();
    for (i, a) in colors.iter().enumerate() {
        for b in &colors[i..] {
            expected.push(format!("Manamorphose [c1]: Add {{{a}}}{{{b}}}"));
        }
    }
    assert_eq!(offered(&session), expected);

    let mut state = fixture("Island");
    let shaman = put(&mut state, P0, "Deathrite Shaman", Zone::Battlefield);
    let land = put(&mut state, P0, "Forest", Zone::Graveyard);
    let session = resolve(
        state,
        [
            Action::ActivateAbility(shaman, 0),
            Action::ChooseTarget(Target::Object(land)),
        ],
    );
    let source = permanent(&prompt(&session), "Deathrite Shaman");
    assert_eq!(
        offered(&session),
        colors.map(|c| format!("{source}: Add {{{c}}}"))
    );

    let mut state = fixture("Island");
    state.players[0].mana_pool = [5; 6];
    let target = put(&mut state, P0, "Llanowar Elves", Zone::Battlefield);
    let spell = put(&mut state, P0, "Galvanic Discharge", Zone::Hand);
    let session = resolve(
        state,
        [
            Action::CastSpell(spell),
            Action::ChooseTarget(Target::Object(target)),
        ],
    );
    let rows = offered(&session);
    assert_eq!(rows.len(), 4);
    for (i, row) in rows.iter().enumerate() {
        assert_eq!(
            row.split_once(": ").unwrap().1,
            format!("Pay {i} energy to deal {i} damage")
        );
    }
}

#[test]
fn splice_names_only_payable_combinations_and_submits_the_packed_value() {
    for available in [4, 8] {
        let mut state = fixture("Through the Breach");
        state.players[0].mana_pool[ManaColor::R.pool_index()] = available;
        put(&mut state, P0, "Through the Breach", Zone::Hand);
        put(&mut state, P0, "Desperate Ritual", Zone::Hand);
        let session = cast_to_choice(state, "Desperate Ritual");
        let rows = offered(&session);
        let expected = [
            (0, "Do not splice"),
            (1, "Splice Desperate Ritual ({1}{R})"),
            (16, "Splice Through the Breach ({2}{R}{R})"),
            (
                17,
                "Splice Desperate Ritual ({1}{R}) and Through the Breach ({2}{R}{R})",
            ),
        ];
        assert_eq!(rows.len(), if available == 4 { 2 } else { 4 });
        for (row, (code, text)) in rows.iter().zip(expected) {
            assert_eq!(row.split_once(": ").unwrap().1, text);
            let chosen = choose(&session, row);
            assert_eq!(chosen.game_state().stack.last().unwrap().v4.x_value, code);
        }
    }
}

#[test]
fn forced_zero_splice_is_neither_a_kicker_nor_a_generic_number() {
    let mut state = fixture("Through the Breach");
    state.engine.spellbench_neutral_v1.choices = true;
    state.players[0].mana_pool[ManaColor::R.pool_index()] = 2;
    let session = cast_to_choice(state, "Desperate Ritual");
    assert_eq!(offered(&session), ["Desperate Ritual [c1]: Do not splice"]);
    let d = decision(&session);
    let (obs, actions, _) = Projector::new_v4(d.acting_player)
        .decision_input(&session, d)
        .unwrap();
    let [A::ChooseEffectNumber { .. }] = actions.as_slice() else {
        panic!("expected a singleton number")
    };
    let mut handles = Handles::new(&obs).unwrap();
    project_state(&obs, &mut handles).unwrap();
    // A catch-all additional X cost alone never proves kicker.
    let renderer = Renderer {
        facts: facts::Facts::default(),
        numbers: Some((crate::engine::x_choices::Kind::Kicker, vec![0])),
        observation: &obs,
        handles: &handles,
    };
    assert_eq!(
        renderer.label(&actions[0], 0),
        "Desperate Ritual [c1]: Do not splice"
    );
}

#[test]
fn two_mode_removal_distinguishes_the_effect_or_the_additional_cost() {
    for (name, words) in [
        (
            "Abrade",
            ["Deal 3 damage to a creature", "Destroy an artifact"],
        ),
        (
            "Bone Shards",
            [
                "Additional cost: sacrifice a creature",
                "Additional cost: discard a card",
            ],
        ),
    ] {
        let mut state = fixture("Forest");
        state.players[0].mana_pool = [5; 6];
        put(&mut state, P0, "Llanowar Elves", Zone::Battlefield);
        put(&mut state, P0, "Sol Ring", Zone::Battlefield);
        put(&mut state, P0, "Mountain", Zone::Hand);
        let session = cast_to_choice(state, name);
        let rows = offered(&session);
        assert_eq!(rows.len(), 2);
        for (row, expected) in rows.iter().zip(words) {
            assert_eq!(row.split_once(": ").unwrap().1, expected);
        }
    }
}

// Follow priority passes and the small target/trigger menus in these
// fixtures. In particular, exercise the order where evoke sacrifices
// Subtlety before its other trigger resolves.
fn departed_choice(state: GameState, id: crate::ids::ObjectId) -> Session {
    let mut pending = vec![Session::from_cube_v1_engine_windows_fixture_state(state)];
    while let Some(session) = pending.pop() {
        let FastActorResponseV1::Decision(d) = session.current_response() else {
            continue;
        };
        let actions = session.diagnostic_current_action_semantics().unwrap();
        if matches!(actions[0], A::ChooseEffectOption { .. }) {
            if session.game_state().objects.get(id).zone == Zone::Graveyard {
                return session;
            }
            continue;
        }
        let pass = actions.iter().position(|a| matches!(a, A::Pass { .. }));
        if pass.is_some() && session.game_state().stack.is_empty() {
            continue;
        }
        for index in 0..actions.len() {
            if pass.is_some_and(|p| p != index) {
                continue;
            }
            let mut next = session.clone();
            next.step(d.episode_id, d.step, index as u32).unwrap();
            pending.push(next);
        }
    }
    panic!("expected a choice after the source entered the graveyard")
}

fn check_departed(session: &Session, name: &str, origin: Zone, words: &[&str]) -> Vec<String> {
    let menu = prompt(session);
    let source = &menu
        .state
        .extensions
        .historical_public_sources
        .iter()
        .find(|row| row.context == v6::HistoricalSourceContextV6::PendingEffect)
        .unwrap()
        .source;
    assert_eq!(source.name, name);
    assert_eq!(source.zone, origin);
    let expected: Vec<_> = words
        .iter()
        .map(|word| format!("{name} [{}]: {word}", source.handle))
        .collect();
    let rows = offered(session);
    assert_eq!(rows, expected);
    rows
}

fn boseiju_choice(hidden: &str) -> Session {
    let mut state = fixture("Forest");
    let channel = put(&mut state, P0, "Boseiju, Who Endures", Zone::Hand);
    put(&mut state, P0, hidden, Zone::Hand);
    put(&mut state, P0, hidden, Zone::Library);
    put(&mut state, P1, "Sol Ring", Zone::Battlefield);
    state.players[0].mana_pool = [5; 6];
    act(&mut state, Action::ActivateAbility(channel, 0)).unwrap();
    departed_choice(state, channel)
}

#[test]
fn boseiju_search_uses_the_public_channel_source_after_discard() {
    let mut baseline = None;
    for hidden in ["Mountain", "Swamp"] {
        let session = boseiju_choice(hidden);
        assert_eq!(decision(&session).acting_player, PlayerSeatV1::P1);
        let rows = check_departed(
            &session,
            "Boseiju, Who Endures",
            Zone::Hand,
            &[
                "Decline",
                "Search your library for a land with a basic land type to put onto the battlefield",
            ],
        );
        assert_eq!(baseline.get_or_insert_with(|| rows.clone()), &rows);
    }
}

#[test]
fn cam_leave_trigger_offers_tap_untap_and_neither_after_sacrifice() {
    let mut state = fixture("Swamp");
    let name = "Sewer-veillance Cam";
    let cam = put(&mut state, P0, name, Zone::Battlefield);
    put(&mut state, P1, "Llanowar Elves", Zone::Battlefield);
    state.players[0].mana_pool = [5; 6];
    act(&mut state, Action::ActivateAbility(cam, 0)).unwrap();
    let session = departed_choice(state, cam);
    check_departed(
        &session,
        name,
        Zone::Battlefield,
        &["Tap the target", "Untap the target", "Leave unchanged"],
    );
}

#[test]
fn evoked_subtlety_still_offers_both_destinations_after_sacrifice() {
    let mut state = cube_client_state_for(P1);
    let name = "Subtlety";
    let spell = put(&mut state, P1, "Llanowar Elves", Zone::Hand);
    let source = put(&mut state, P0, name, Zone::Hand);
    put(&mut state, P0, "Brainstorm", Zone::Hand);
    put(&mut state, P0, "Mountain", Zone::Hand);
    put(&mut state, P0, "Island", Zone::Library);
    state.players[1].mana_pool[ManaColor::G.pool_index()] = 1;
    act(&mut state, Action::CastSpell(spell)).unwrap();
    act(&mut state, Action::Pass).unwrap();
    act(&mut state, Action::CastSpell(source)).unwrap();
    let session = departed_choice(state, source);
    assert_eq!(decision(&session).acting_player, PlayerSeatV1::P1);
    check_departed(
        &session,
        name,
        Zone::Battlefield,
        &[
            "Put the spell on top of its owner's library",
            "Put the spell on the bottom of its owner's library",
        ],
    );
}

fn mana_choice(mut state: GameState) -> Session {
    state.players[0].mana_pool = [5; 6];
    put(&mut state, P0, "Forest", Zone::Library);
    cast_to_choice(state, "Manamorphose")
}

fn pending_effect(session: &mut Session) -> &mut crate::effect::EffectContinuation {
    session
        .kernel_search_state_mut_for_test_v1()
        .engine
        .pending_effect
        .as_mut()
        .unwrap()
}

fn option_input(session: &Session) -> (v6::ObservationV6, Vec<A>) {
    let d = decision(session);
    let (obs, actions, _) = Projector::new_v4(d.acting_player)
        .decision_input(session, d)
        .unwrap();
    (obs, actions)
}

// Keep the live issuer and action order. Never submit edited fixtures.
fn option_words(session: &Session, obs: &v6::ObservationV6, actions: &[A]) -> Vec<String> {
    let mut handles = Handles::new(obs).unwrap();
    project_state(obs, &mut handles).unwrap();
    let menu = CubeMenu {
        session,
        observation: obs,
        actions,
    };
    let renderer = Renderer {
        facts: facts::Facts::read(&menu, &handles),
        numbers: None,
        observation: obs,
        handles: &handles,
    };
    actions
        .iter()
        .enumerate()
        .map(|(i, action)| {
            renderer
                .label(action, i)
                .split_once(": ")
                .unwrap()
                .1
                .to_owned()
        })
        .collect()
}

fn program_labels(state: GameState) -> impl Fn(&[Op]) -> Vec<String> {
    use crate::effect::{EffectOptionChoicePurpose, PendingEffectChoice};
    let session = mana_choice(state);
    let (obs, actions) = option_input(&session);
    let A::ChooseEffectOption { source, .. } = &actions[0] else {
        panic!("expected a mana choice")
    };
    let source = source.clone();
    move |ops| {
        let mut changed = session.clone();
        let choice = &mut pending_effect(&mut changed).choice;
        let Some(PendingEffectChoice::ChooseOption {
            options, purpose, ..
        }) = choice
        else {
            panic!("expected a suspended choice")
        };
        *options = ops.to_vec();
        *purpose = EffectOptionChoicePurpose::Generic;
        let option_count = u16::try_from(ops.len()).unwrap();
        let actions: Vec<_> = (0..option_count)
            .map(|option_index| A::ChooseEffectOption {
                actor: PlayerSeatV1::P0,
                source: source.clone(),
                option_count,
                option_index,
            })
            .collect();
        option_words(&changed, &obs, &actions)
    }
}

fn check_controller_search(search: Op, words: &str) {
    use crate::effect::PendingEffectChoice;
    // Boseiju gives us a genuine P1 choice for a P0 effect. Change just
    // the search operation, then change only its controller for the control.
    let mut session = boseiju_choice("Mountain");
    let (obs, actions) = option_input(&session);
    assert_eq!(obs.acting_player, PlayerSeatV1::P1);
    let effect = pending_effect(&mut session);
    assert_eq!(effect.ctx.controller, P0);
    let Some(PendingEffectChoice::ChooseOption {
        options, player, ..
    }) = &mut effect.choice
    else {
        panic!("expected Boseiju's search")
    };
    assert_eq!(*player, P1);
    options[1] = search;
    assert_eq!(
        option_words(&session, &obs, &actions),
        ["option 1 of 2", "option 2 of 2"]
    );
    pending_effect(&mut session).ctx.controller = P1;
    assert_eq!(option_words(&session, &obs, &actions), ["Decline", words]);
}

#[test]
fn stoneforge_search_requires_the_controller_to_choose() {
    use crate::eternal_legacy_e8a_v1::E8aOpV1::StoneforgeSearchV1;
    check_controller_search(
        eternal(E::E8aV1(StoneforgeSearchV1)),
        "Search your library for an Equipment card to put into your hand",
    );
}

#[test]
fn engineer_search_requires_the_controller_to_choose() {
    use crate::eternal_legacy_e7a_v1::E7aOpV1::EngineerSearchV1;
    check_controller_search(
        eternal(E::E7aV1(EngineerSearchV1)),
        "Search your library for an artifact to put into your graveyard",
    );
}

#[test]
fn effect_option_actor_must_match_the_observer() {
    let session = mana_choice(fixture("Mountain"));
    let (mut obs, actions) = option_input(&session);
    // Mana text is independent of who chooses. Keep the pending player
    // and the action actor in agreement while changing only the observer.
    assert_eq!(obs.acting_player, PlayerSeatV1::P0);
    assert_eq!(option_words(&session, &obs, &actions)[0], "Add {W}{W}");
    obs.acting_player = PlayerSeatV1::P1;
    assert_eq!(option_words(&session, &obs, &actions)[0], "option 1 of 15");
}

#[test]
fn search_wording_requires_the_chooser_to_be_the_searcher() {
    use crate::eternal_legacy_e8a_v1::E8aOpV1::BasicLandSearchTappedV1;
    let labels = program_labels(fixture("Mountain"));
    let search = |player| {
        [
            Op::SearchLibraryCardsToDestination {
                player,
                filter: Filter::LandWithBasicLandType,
                max_targets: 1,
                destination: Destination::Battlefield { tapped: false },
            },
            Op::SearchLibraryCardsToDestination {
                player,
                filter: Filter::BasicLand,
                max_targets: 1,
                destination: Destination::Battlefield { tapped: true },
            },
            Op::SearchLibraryToHand {
                player,
                filter: Filter::InstantOrSorceryManaValueAtMostV1(2),
            },
            Op::SearchLibraryToHandUpTo {
                player,
                filter: Filter::ArtifactCreatureOrEnchantmentManaValueAtMost(1),
                max_targets: 2,
            },
        ]
    };
    let tapped = |player| eternal(E::E8aV1(BasicLandSearchTappedV1 { player }));
    let options = |op| labels(&[Op::Sequence(vec![]), op]);
    for (own, other) in search(PlayerRef::Controller)
        .into_iter()
        .zip(search(PlayerRef::Opponent))
        .chain([(tapped(P0), tapped(P1))])
    {
        assert!(options(own)[1].starts_with("Search your library"));
        assert_eq!(options(other), ["option 1 of 2", "option 2 of 2"]);
    }
}

// Typed fixtures exercise both branch orders, including a changed amount or
// program with the same issuer. Unknown branches must keep the safe fallback.
#[test]
fn option_text_follows_the_program_and_preserves_declines() {
    use crate::eternal_cube_c1a_v1::C1aOpV1 as Mystic;
    use crate::eternal_cube_c6c_v1::C6cOpV1 as Walker;
    use crate::eternal_cube_c7b_v1::C7bOpV1 as Spy;
    use crate::eternal_cube_c9c_v1::C9cOpV1 as Tales;
    use crate::eternal_e5a_v1::E5aOpV1 as Flash;
    use crate::eternal_e9b_v1::E9bOpV1 as Mill;
    use crate::eternal_legacy_e7a_v1::E7aOpV1 as Engineer;
    use crate::eternal_legacy_e8a_v1::E8aOpV1 as Search;
    use crate::eternal_legacy_e9a_v1::E9aOpV1 as Protect;
    use crate::eternal_pauper_e6a_v1::E6aOpV1 as Cam;
    use crate::eternal_vintage_e7b_v1::E7bOpV1 as Spell;
    let mut state = fixture("Mountain");
    let creature = put(&mut state, P0, "Llanowar Elves", Zone::Battlefield);
    let labels = program_labels(state);
    let link = ObjectLinkV4 {
        object: creature,
        zone_change_count: 0,
    };
    let creature = crate::effect::EffectObjectBinding {
        object: creature,
        expected_zone: Zone::Battlefield,
        expected_zone_change_count: 0,
    };
    let spell = StackItemId(1);
    let empty = Op::Sequence(vec![]);
    let check = |ops: Vec<Op>, expected: &[&str]| {
        assert_eq!(labels(&ops), expected);
        let mut reversed = expected.to_vec();
        reversed.reverse();
        assert_eq!(labels(&ops.into_iter().rev().collect::<Vec<_>>()), reversed);
    };
    check(
        vec![
            eternal(E::E9aV1(Protect::ProtectionFromV1 {
                color: ManaColor::G,
            })),
            eternal(E::E9aV1(Protect::ProtectionFromV1 {
                color: ManaColor::U,
            })),
        ],
        &[
            "Protection from green until end of turn",
            "Protection from blue until end of turn",
        ],
    );
    let name = |n| {
        eternal(E::C9cV1(Tales::TamiyoPlusOneNamedV1 {
            named: card_id_by_name(n).unwrap(),
        }))
    };
    check(
        vec![name("Ponder"), name("Lightning Bolt")],
        &["Name Ponder", "Name Lightning Bolt"],
    );
    let group = |options| Op::Choice {
        controller: PlayerRef::Controller,
        options,
    };
    check(
        vec![
            group(vec![name("Ponder")]),
            group(vec![name("Lightning Bolt")]),
        ],
        &["Choose letter P", "Choose letter L"],
    );
    assert_eq!(
        labels(&[group(vec![name("Ponder"), name("Lightning Bolt")])]),
        ["option 1 of 1"]
    );
    check(
        vec![
            eternal(E::E6aV1(Cam::TapTargetV1)),
            eternal(E::E6aV1(Cam::UntapTargetV1)),
            empty.clone(),
        ],
        &["Tap the target", "Untap the target", "Leave unchanged"],
    );
    check(
        vec![
            eternal(E::C1aV1(Mystic::MysticPayV1 { spell })),
            eternal(E::C1aV1(Mystic::MysticCounterV1 { spell })),
        ],
        &["Pay {3}", "Decline payment and counter the spell"],
    );
    check(
        vec![
            eternal(E::E7bV1(Spell::SpellToLibraryV1 {
                spell: link,
                bottom: false,
            })),
            eternal(E::E7bV1(Spell::SpellToLibraryV1 {
                spell: link,
                bottom: true,
            })),
        ],
        &[
            "Put the spell on top of its owner's library",
            "Put the spell on the bottom of its owner's library",
        ],
    );
    check(
        vec![
            eternal(E::E5aV1(Flash::FlashPayV1 { creature })),
            eternal(E::E5aV1(Flash::FlashSacrificeV1 { creature })),
        ],
        &[
            "Try to pay the creature's mana cost reduced by {2}, otherwise sacrifice it",
            "Sacrifice the creature",
        ],
    );
    check(
        vec![
            empty.clone(),
            eternal(E::C6cV1(Walker::BottomLookedCardV1 {
                player: P1,
                card: link,
            })),
        ],
        &[
            "Keep on top of your opponent's library",
            "Put on the bottom of your opponent's library",
        ],
    );
    check(
        vec![
            empty.clone(),
            eternal(E::C6cV1(Walker::BottomLookedCardV1 {
                player: P0,
                card: link,
            })),
        ],
        &[
            "Keep on top of your library",
            "Put on the bottom of your library",
        ],
    );
    for (op, words) in [
        (
            Op::SearchLibraryToHand {
                player: PlayerRef::Controller,
                filter: Filter::InstantOrSorceryManaValueAtMostV1(2),
            },
            "Search your library for an instant or sorcery with mana value at most 2",
        ),
        (
            Op::SearchLibraryToHandUpTo {
                player: PlayerRef::Controller,
                filter: Filter::ArtifactCreatureOrEnchantmentManaValueAtMost(1),
                max_targets: 2,
            },
            "Search your library for up to 2 artifacts, creatures or enchantments with mana value at most 1",
        ),
        (
            Op::SearchLibraryCardsToDestination {
                player: PlayerRef::Controller,
                filter: Filter::LandWithBasicLandType,
                max_targets: 1,
                destination: Destination::Battlefield { tapped: false },
            },
            "Search your library for a land with a basic land type to put onto the battlefield",
        ),
        (
            Op::SearchLibraryCardsToDestination {
                player: PlayerRef::Controller,
                filter: Filter::BasicLand,
                max_targets: 1,
                destination: Destination::Battlefield { tapped: true },
            },
            "Search your library for a basic land to put onto the battlefield tapped",
        ),
        (
            eternal(E::E8aV1(Search::BasicLandSearchTappedV1 { player: P0 })),
            "Search your library for a basic land to put onto the battlefield tapped",
        ),
        (
            eternal(E::E8aV1(Search::StoneforgeSearchV1)),
            "Search your library for an Equipment card to put into your hand",
        ),
        (
            eternal(E::E7aV1(Engineer::EngineerSearchV1)),
            "Search your library for an artifact to put into your graveyard",
        ),
        (
            eternal(E::E7aV1(Engineer::DiscardHandThenDrawV1 { count: 3 })),
            "Discard your hand and draw 3 cards",
        ),
        (
            eternal(E::E9bV1(Mill::BarrowgoyfMillV1 { amount: 4 })),
            "Mill 4 cards, then you may put a creature card milled this way into your hand",
        ),
        (
            eternal(E::C7bV1(Spy::BlackWidowCounterV1)),
            "Put a +1/+1 counter on this creature",
        ),
        (
            Op::CreateToken {
                controller: PlayerRef::Controller,
                token_def: card_id_by_name("Boo Token").unwrap(),
            },
            "Create Boo",
        ),
    ] {
        check(vec![empty.clone(), op], &["Decline", words]);
    }
    assert_eq!(
        labels(&[empty, Op::AddPlusOneCounterToAbilitySource]),
        ["option 1 of 2", "option 2 of 2"]
    );
}

#[test]
fn object_options_need_the_exact_visible_incarnation_and_zone() {
    use crate::eternal_cube_c3c_v1::C3cOpV1 as Converter;
    use crate::eternal_cube_c6c_v1::C6cOpV1 as Karn;
    use crate::eternal_cube_c7b_v1::C7bOpV1 as Spy;
    use crate::eternal_e9b_v1::E9bOpV1 as Cascade;
    let mut state = fixture("Mountain");
    let hidden = state.players[1].hand[0];
    let library = state.players[1].library[0];
    let discarded = put(&mut state, P0, "Ponder", Zone::Graveyard);
    let exiled = put(&mut state, P0, "Lightning Bolt", Zone::Exile);
    put(&mut state, P0, "Island", Zone::Hand);
    let labels = program_labels(state);
    let describe = |op| labels(&[eternal(op)]).remove(0);
    let link = |object| ObjectLinkV4 {
        object,
        zone_change_count: 0,
    };
    let exile = |card, zone_change_count| {
        E::C3cV1(Converter::ConverterExileV1 {
            card,
            zone_change_count,
        })
    };
    let cascade = |id| E::E9bV1(Cascade::CascadeCastV1 { card: link(id) });
    let cast = |card| {
        E::C7bV1(Spy::BlackWidowGrantCastV1 {
            card,
            zone_change_count: 0,
        })
    };
    assert_eq!(describe(exile(discarded, 0)), "Exile Ponder [c1]");
    assert_eq!(
        describe(E::C3cV1(Converter::ConverterPutV1 {
            card: exiled,
            zone_change_count: 0
        })),
        "Put Lightning Bolt [c2] into its owner's graveyard"
    );
    assert_eq!(
        describe(cascade(exiled)),
        "Cast Lightning Bolt [c2] without paying its mana cost"
    );
    assert_eq!(
        describe(cast(exiled)),
        "Gain permission to cast Lightning Bolt [c2] this turn"
    );
    assert_eq!(
        describe(E::C6cV1(Karn::KarnRecoverCardV1 { card: link(exiled) })),
        "Put Lightning Bolt [c2] into your hand"
    );
    assert_eq!(describe(exile(discarded, 1)), "option 1 of 1");
    assert_eq!(describe(exile(exiled, 0)), "option 1 of 1");
    for id in [hidden, library] {
        assert_eq!(describe(exile(id, 0)), "option 1 of 1");
        assert_eq!(describe(cascade(id)), "option 1 of 1");
        assert_eq!(describe(cast(id)), "option 1 of 1");
    }
}

#[test]
fn karn_names_the_revealed_pair_without_library_positions() {
    use crate::effect::PendingEffectChoice;
    use crate::eternal_cube_c6c_v1::C6cOpV1::KarnPartitionV1;
    let mut state = fixture("Swamp");
    let hidden = put(&mut state, P0, "Island", Zone::Hand);
    let source = put(&mut state, P0, "Karn, Scion of Urza", Zone::Battlefield);
    crate::planeswalker_v1::after_zone_change(&mut state, source, None);
    let ids =
        ["Ponder", "Lightning Bolt", "Forest"].map(|name| put(&mut state, P0, name, Zone::Library));
    let session = resolve(state, [Action::ActivateAbility(source, 0)]);
    let menu = prompt(&session);
    assert_eq!(menu.human_seat, PlayerSeatV1::P1);
    let known = &menu.state.known_library_cards[0];
    assert_eq!(known.len(), 2);
    let card = |name: &str| {
        let reference = &known
            .iter()
            .find(|c| c.card.stable.name == name)
            .unwrap()
            .card
            .stable;
        format!("{name} [{}]", reference.handle)
    };
    let source = permanent(&menu, "Karn, Scion of Urza");
    let names = [card("Ponder"), card("Lightning Bolt")];
    let (obs, actions) = option_input(&session);
    assert_eq!(actions.len(), 2);
    assert!(option_words(&session, &obs, &actions)
        .iter()
        .all(|row| row.contains("into your opponent's hand and exile")));
    // Both cards are still revealed. Only the chooser's relationship to
    // the effect has changed, so visibility cannot mask a missing guard.
    let fallback = ["option 1 of 2", "option 2 of 2"];
    let mut changed = session.clone();
    pending_effect(&mut changed).ctx.controller = P1;
    assert_eq!(option_words(&changed, &obs, &actions), fallback);
    // Keep the valid opponent chooser when checking hidden cards.
    for object in [hidden, ids[2]] {
        let mut changed = session.clone();
        let Some(PendingEffectChoice::ChooseOption { options, .. }) =
            &mut pending_effect(&mut changed).choice
        else {
            panic!("expected Karn's partition");
        };
        let Op::StandardV1(StandardOpV1::EternalV1(E::C6cV1(KarnPartitionV1 { hand, .. }))) =
            &mut options[0]
        else {
            panic!("expected the revealed pair");
        };
        hand.object = object;
        assert_eq!(option_words(&changed, &obs, &actions), fallback);
    }
    for (i, row) in offered(&session).iter().enumerate() {
        assert_eq!(
            *row,
            format!(
                "{source}: Put {} into your opponent's hand and exile {}",
                names[i],
                names[1 - i]
            )
        );
        let selected = choose(&session, row);
        assert_eq!(selected.game_state().objects.get(ids[i]).zone, Zone::Hand);
        assert_eq!(
            selected.game_state().objects.get(ids[1 - i]).zone,
            Zone::Exile
        );
        assert_eq!(
            selected.game_state().objects.get(ids[2]).zone,
            Zone::Library
        );
    }
}

#[test]
fn printed_summaries_identify_each_slot_in_the_projected_menu() {
    for (name, texts) in [
        (
            "Umezawa's Jitte",
            &[
                "attached creature gets +2/+2 this turn",
                "target creature gets -1/-1 this turn",
                "gain 2 life",
                "equip target creature you control",
            ][..],
        ),
        (
            "Walking Ballista",
            &["put a +1/+1 counter on this", "deal 1 damage to any target"],
        ),
        (
            "Retrofitter Foundry",
            &[
                "untap this",
                "create Servo Token",
                "create Thopter Token",
                "create Construct Token",
            ],
        ),
        (
            "Jace, the Mind Sculptor",
            &[
                "look at the top card of target player's library and you may put it on the bottom",
                "draw 3 and put 2 cards from your hand on top of your library",
                "return target creature to its owner's hand",
                "exile target player's library and shuffle their hand into it",
            ],
        ),
        (
            "Deathrite Shaman",
            &[
                "exile a land card from any graveyard for one mana of any color",
                "exile an instant or sorcery card from any graveyard, opponent loses 2 life",
                "exile a creature card from any graveyard, gain 2 life",
            ],
        ),
    ] {
        let def = definition(name);
        assert_eq!(texts.len(), def.activated_abilities.len());
        let mut state = fixture("Island");
        let id = put(&mut state, P0, name, Zone::Battlefield);
        crate::planeswalker_v1::after_zone_change(&mut state, id, None);
        if name == "Walking Ballista" {
            state.objects.get_mut(id).counters.plus1_plus1 = 2;
        }
        let session = Session::from_cube_v1_engine_windows_fixture_state(state);
        let (obs, _, _) = Projector::new_v4(PlayerSeatV1::P0)
            .decision_input(&session, decision(&session))
            .unwrap();
        // Include every printed slot, even ones that need an additional
        // resource or target before the engine would offer them together.
        let source = crate::rl::card_ref(session.game_state(), id).unwrap();
        let actions: Vec<_> = (0..texts.len())
            .map(|i| A::ActivateAbility {
                actor: PlayerSeatV1::P0,
                source: source.clone(),
                ability_index: i as u8,
                granted_ability: Default::default(),
            })
            .collect();
        let (menu, order) = super::super::project(
            CubeMenu {
                session: &session,
                observation: &obs,
                actions: &actions,
            },
            1,
        )
        .unwrap();
        for (row, index) in menu.actions.iter().zip(order) {
            let label = row
                .label
                .strip_suffix(", sorcery speed")
                .unwrap_or(&row.label);
            let expected = texts[index as usize];
            assert!(
                label.ends_with(&format!(", {expected}")),
                "{name} slot {index}: {label} lacks {expected}"
            );
        }
    }
}

// The live catalog and its effect factories are immutable. Exercise changed
// definitions directly, in addition to projecting the real slots above.
#[test]
fn changed_ability_programs_and_targets_cannot_keep_stale_summaries() {
    use crate::card_def::TargetSpec;
    let mut ability = definition("Umezawa's Jitte").activated_abilities[2];
    ability.effect = || Op::GainLife {
        player: PlayerRef::Controller,
        amount: 7,
    };
    assert_eq!(modes::ability(&ability).unwrap(), "gain 7 life");
    ability.effect = || Op::GainLife {
        player: PlayerRef::Opponent,
        amount: 7,
    };
    assert!(modes::ability(&ability).is_none());
    let mut ability = definition("Walking Ballista").activated_abilities[1];
    ability.target_spec = TargetSpec::None;
    assert!(modes::ability(&ability).is_none());
    let mut ability = definition("Deathrite Shaman").activated_abilities[2];
    ability.effect = || {
        let Op::Sequence(mut steps) = crate::eternal_vintage_e7b_v1::deathrite_gain() else {
            panic!("changed exile program")
        };
        steps[1] = Op::GainLife {
            player: PlayerRef::Controller,
            amount: 5,
        };
        Op::Sequence(steps)
    };
    assert_eq!(
        modes::ability(&ability).unwrap(),
        "exile a creature card from any graveyard, gain 5 life"
    );
    let mut ability = definition("Thespian's Stage").activated_abilities[0];
    ability.effect = crate::eternal_e5a_v1::untap_source;
    assert!(!modes::copies_land(&ability));
    let abrade = definition("Abrade");
    assert!(modes::removal(abrade, 0, &abrade.printed_mode_effect(1).unwrap()).is_none());
    assert!(modes::removal(definition("Bone Shards"), 1, &Op::Sequence(vec![])).is_none());
}

#[test]
fn jitte_same_cost_activations_say_what_the_counter_buys() {
    let mut state = fixture("Mountain");
    let name = "Umezawa's Jitte";
    let source = put(&mut state, P0, name, Zone::Battlefield);
    state.objects.get_mut(source).counters.charge = 2;
    put(&mut state, P0, "Llanowar Elves", Zone::Battlefield);
    let session = Session::from_cube_v1_engine_windows_fixture_state(state);
    let menu = prompt(&session);
    let source = permanent(&menu, name);
    for (slot, summary) in [
        (1, "attached creature gets +2/+2 this turn"),
        (2, "target creature gets -1/-1 this turn"),
        (3, "gain 2 life"),
    ] {
        let expected =
            format!("Activate {source}, ability {slot} of 4, remove a charge counter, {summary}");
        assert!(
            menu.actions.iter().any(|a| a.label == expected),
            "{expected} in {:?}",
            menu.actions
        );
    }
}

#[test]
fn retained_stage_is_separate_from_the_copied_lands_own_ability() {
    use crate::event::{propose_and_commit, ProposedEvent};
    let mut state = fixture("Island");
    state.players[0].mana_pool = [5; 6];
    let source = put(&mut state, P0, "Thespian's Stage", Zone::Battlefield);
    let land = put(&mut state, P0, "Strip Mine", Zone::Battlefield);
    let mountain = put(&mut state, P0, "Mountain", Zone::Battlefield);
    for (target, index, name) in [(land, 0, "Strip Mine"), (mountain, 1, "Mountain")] {
        let copy = resolve(
            state,
            [
                Action::ActivateAbility(source, index),
                Action::ChooseTarget(Target::Object(target)),
            ],
        );
        state = copy.game_state().clone();
        state.objects.get_mut(source).tapped = false;
        let session = Session::from_cube_v1_engine_windows_fixture_state(state.clone());
        let menu = prompt(&session);
        let retained: Vec<_> = menu
            .actions
            .iter()
            .filter(|a| a.label.contains("retained"))
            .collect();
        assert_eq!(
            retained.len(),
            1,
            "expected a retained ability label in {:?}",
            menu.actions
        );
        let (source_text, detail) = retained[0].label.split_once(", ").unwrap();
        assert!(source_text.starts_with(&format!("Activate {name} [")));
        assert_eq!(
            detail,
            "retained Thespian's Stage ability, pay {2}, tap, copy target land"
        );
        if index == 0 {
            let own = format!("{source_text}, ability 1 of 1, tap, sacrifice this");
            assert!(menu.actions.iter().any(|a| a.label == own));
        }
    }
    for zone in [Zone::Hand, Zone::Battlefield] {
        propose_and_commit(&mut state, ProposedEvent::zone_change(source, zone));
    }
    let menu = prompt(&Session::from_cube_v1_engine_windows_fixture_state(state));
    assert!(menu.actions.iter().all(|a| !a.label.contains("retained")));
    assert!(menu
        .actions
        .iter()
        .any(|a| a.label.starts_with("Activate Thespian's Stage [")
            && a.label.ends_with("tap, copy target land")));
}

#[test]
fn bonus_mana_follows_effective_types_and_the_submitted_pool() {
    for (name, nissa, cubs, extra, green) in [
        ("Forest", true, 0, " plus {G} from Nissa", 2),
        (
            "Llanowar Elves",
            false,
            1,
            " plus {G} from Badgermole Cub",
            2,
        ),
        (
            "Dryad Arbor",
            true,
            2,
            " plus {G} from Nissa plus {G}{G} from Badgermole Cub",
            4,
        ),
        ("Forest", false, 1, "", 1),
        ("Llanowar Elves", true, 0, "", 1),
    ] {
        let mut state = fixture("Badgermole Cub");
        put(&mut state, P0, name, Zone::Battlefield);
        for player in [P0, P1] {
            if nissa || player == P1 {
                let walker = put(
                    &mut state,
                    player,
                    "Nissa, Who Shakes the World",
                    Zone::Battlefield,
                );
                crate::planeswalker_v1::after_zone_change(&mut state, walker, None);
            }
            for _ in 0..if player == P1 { 1 } else { cubs } {
                put(&mut state, player, "Badgermole Cub", Zone::Battlefield);
            }
        }
        let session = Session::from_cube_v1_engine_windows_fixture_state(state);
        let source = permanent(&prompt(&session), name);
        let text = format!("Tap {source}: add 1 {{G}}{extra}");
        assert!(offered(&session).contains(&text), "missing {text}");
        let selected = choose(&session, &text);
        let player = &selected.game_state().players[0];
        assert_eq!(player.mana_pool[ManaColor::G.pool_index()], green);
        assert!(player.restricted_mana_pool.0.is_empty());
    }
    let mut state = fixture("Forest");
    put(&mut state, P0, "Wall of Roots", Zone::Battlefield);
    put(&mut state, P0, "Badgermole Cub", Zone::Battlefield);
    let session = Session::from_cube_v1_engine_windows_fixture_state(state);
    let menu = prompt(&session);
    let source = permanent(&menu, "Wall of Roots");
    let chosen = choose(
        &session,
        &format!("Put a -0/-1 counter on {source}: add 1 {{G}}"),
    );
    assert_eq!(
        chosen.game_state().players[0].mana_pool[ManaColor::G.pool_index()],
        1
    );
}

/// #1651: Urza's Saga keeps its first chapter's tap as a copy of a Scion or
/// Spawn. The row names the tap, which is what the engine does, and names the
/// sacrifice once the Saga is tapped. Badgermole Cub adds {G} for the tap only.
#[test]
fn issue1651_a_kept_tap_is_not_called_a_sacrifice() {
    use crate::xmage_graph_v1::tests::saga_as_copy_of;
    for name in ["Eldrazi Scion Token", "Eldrazi Spawn Token"] {
        for (cub, extra) in [(false, ""), (true, " plus {G} from Badgermole Cub")] {
            let mut state = fixture("Island");
            let token = put(&mut state, P0, name, Zone::Battlefield);
            let saga = saga_as_copy_of(&mut state, P0, token);
            if cub {
                put(&mut state, P0, "Badgermole Cub", Zone::Battlefield);
            }
            let session = Session::from_cube_v1_engine_windows_fixture_state(state);
            let rows = |session: &Session, start: &str| {
                let mut rows = offered(session);
                rows.retain(|row| row.starts_with(start));
                rows
            };
            let label = format!("{name}, Cub {cub}");
            assert_eq!(rows(&session, "Sacrifice ").len(), 1, "{label}");
            let taps = rows(&session, "Tap ");
            let [tap] = &taps[..] else {
                panic!("{label}: {taps:?}");
            };
            assert!(tap.ends_with(&format!(": add 1 {{C}}{extra}")), "{tap}");

            let tapped = choose(&session, tap);
            let live = tapped.game_state();
            assert!(live.objects.get(saga).tapped, "{label}");
            assert_eq!(live.objects.get(saga).zone, Zone::Battlefield, "{label}");
            let pool = live.players[0].mana_pool;
            assert_eq!(pool[ManaColor::C.pool_index()], 1, "{label}");
            assert_eq!(pool[ManaColor::G.pool_index()], u8::from(cub), "{label}");
            assert!(rows(&tapped, "Tap ").is_empty(), "{label}");
            let sacrifices = rows(&tapped, "Sacrifice ");
            assert_eq!(sacrifices.len(), 2, "{label}: {sacrifices:?}");
            assert!(sacrifices.iter().all(|row| !row.contains("plus")));
        }
    }
}
