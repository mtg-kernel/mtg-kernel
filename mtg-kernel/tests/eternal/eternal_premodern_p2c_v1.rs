//! Eternal wave P2c: native rules tests for the Premodern Reanimator and
//! Full English Breakfast cards built so far.
#![cfg(feature = "eternal-fixtures")]

use mtg_kernel::card_def::{card_id_by_name, CardDef, CardType, Keywords, Subtype, CARD_DEFS};
use mtg_kernel::engine::{self, Action, Decision, OptionalCostChoice};
use mtg_kernel::eternal_cards_v1::EternalStateV1;
use mtg_kernel::eternal_premodern_p2c_v1::P2cStateV1;
use mtg_kernel::ids::{ObjectId, PlayerId};
use mtg_kernel::mana::ManaColor;
use mtg_kernel::state::{GameObject, GameState, ObjectLinkV4, ObjectStateV4, Step, Target, Zone};
use std::hash::{Hash, Hasher};

const P0: PlayerId = PlayerId::P0;
const P1: PlayerId = PlayerId::P1;

#[test]
fn empty_p2c_state_preserves_legacy_hash_input_and_json() {
    #[derive(Default)]
    struct HashInput(Vec<u8>);

    impl Hasher for HashInput {
        fn finish(&self) -> u64 {
            0
        }

        fn write(&mut self, bytes: &[u8]) {
            self.0.extend_from_slice(bytes);
        }
    }

    let mut empty_input = HashInput::default();
    P2cStateV1::default().hash(&mut empty_input);
    assert!(empty_input.0.is_empty());

    let mut eternal = EternalStateV1 {
        energy: [3, 0],
        ..Default::default()
    };
    let legacy_json = serde_json::to_value(&eternal).unwrap();
    assert!(legacy_json.get("p2c").is_none());
    assert_eq!(
        serde_json::from_value::<EternalStateV1>(legacy_json).unwrap(),
        eternal
    );

    let mut legacy_input = HashInput::default();
    eternal.hash(&mut legacy_input);
    eternal.p2c.paradise_returns.push(ObjectLinkV4 {
        object: ObjectId(7),
        zone_change_count: 2,
    });
    let mut populated_input = HashInput::default();
    eternal.hash(&mut populated_input);
    assert_ne!(legacy_input.0, populated_input.0);

    // An older save's return, which names no player, hashes as before
    // `paradise_return_players` existed, and that field is left out.
    let old = &eternal.p2c;
    let mut expected = HashInput::default();
    b"premodern-p2c/v1".hash(&mut expected);
    old.paradise_returns.hash(&mut expected);
    old.petradon_exiled.hash(&mut expected);
    old.life_lands.hash(&mut expected);
    old.devourer_triggered.hash(&mut expected);
    old.nishoba_batch.hash(&mut expected);
    let mut found = HashInput::default();
    old.hash(&mut found);
    assert_eq!(found.0, expected.0);
    let json = serde_json::to_value(old).unwrap();
    assert!(json.get("paradise_return_players").is_none());

    // A return that names the player is saved, and counts for the hash.
    let link = old.paradise_returns[0];
    let named = P2cStateV1 {
        paradise_return_players: vec![(link, P1)],
        ..Default::default()
    };
    let json = serde_json::to_value(&named).unwrap();
    assert_eq!(serde_json::from_value::<P2cStateV1>(json).unwrap(), named);
    let hash = |state: &P2cStateV1| {
        let mut input = HashInput::default();
        state.hash(&mut input);
        input.0
    };
    let other = P2cStateV1 {
        paradise_return_players: vec![(link, P0)],
        ..Default::default()
    };
    assert_ne!(hash(&named), hash(&other));
}

fn id(name: &str) -> u16 {
    card_id_by_name(name).unwrap_or_else(|| panic!("{name}"))
}

fn def(name: &str) -> &'static CardDef {
    &CARD_DEFS[id(name) as usize]
}

fn name_of(state: &GameState, object: ObjectId) -> &'static str {
    CARD_DEFS[state.objects.get(object).card_def as usize].name
}

/// A first main phase with P0 active and holding priority. Each library
/// holds `library` in order, top first.
fn game(library: &[&str]) -> GameState {
    let ids: Vec<u16> = library.iter().map(|name| id(name)).collect();
    let mut state = GameState::new_from_libraries(
        &ids,
        &ids,
        |id| CARD_DEFS[id as usize].object_name.into(),
        0x5031_4121_0001,
    );
    state.active_player = P0;
    state.priority_player = P0;
    state.step = Step::Main1;
    state
}

fn islands() -> GameState {
    game(&["Island"; 20])
}

fn put(state: &mut GameState, player: PlayerId, name: &str, zone: Zone) -> ObjectId {
    let card_def = id(name);
    let object = state.objects.push(GameObject {
        card_def,
        name: CARD_DEFS[card_def as usize].object_name.into(),
        owner: player,
        controller: player,
        zone,
        tapped: false,
        summoning_sick: false,
        damage: 0,
        counters: Default::default(),
        attachments: Vec::new(),
        v4: ObjectStateV4::from_card_def(card_def),
        spell_copy_origin: None,
        plotted_turn: None,
        zone_change_count: 0,
    });
    let seat = &mut state.players[player.index()];
    match zone {
        Zone::Hand => seat.hand.push(object),
        Zone::Battlefield => seat.battlefield.push(object),
        Zone::Graveyard => seat.graveyard.push(object),
        Zone::Exile => state.exile.push(object),
        Zone::Library => seat.library.insert(0, object),
        _ => panic!("helper zone"),
    }
    object
}

fn pool(state: &mut GameState, player: PlayerId, colored: &[ManaColor], colorless: u8) {
    let pool = &mut state.players[player.index()].mana_pool;
    for color in colored {
        pool[color.pool_index()] += 1;
    }
    pool[ManaColor::C.pool_index()] += colorless;
}

fn zone(state: &GameState, object: ObjectId) -> Zone {
    state.objects.get(object).zone
}

fn controls(state: &GameState, player: PlayerId, name: &str) -> Vec<ObjectId> {
    state.players[player.index()]
        .battlefield
        .iter()
        .copied()
        .filter(|&object| name_of(state, object) == name)
        .collect()
}

fn power_toughness(state: &GameState, object: ObjectId) -> (i32, i32) {
    (
        engine::effective_power(state, object),
        engine::effective_toughness(state, object),
    )
}

fn keyword(state: &GameState, object: ObjectId, keyword: Keywords) -> bool {
    engine::has_effective_keyword(state, object, keyword)
}

fn next(state: &mut GameState) -> Decision {
    let decision = engine::advance_until_decision(state);
    assert!(
        !matches!(decision, Decision::Halted { .. }),
        "{decision:?}\nstack: {:#?}\npending triggers: {:#?}",
        state.stack,
        state.engine.pending_triggers
    );
    decision
}

fn act(state: &mut GameState, action: Action) {
    // The answer replies to the decision the driver issues for this world.
    let _ = engine::advance_until_decision(state);
    engine::step(state, action.clone()).unwrap_or_else(|error| panic!("{action:?}: {error}"));
}

/// Passes priority and orders triggers until the stack and pending triggers
/// are empty, returning the first other decision if one interrupts.
fn settle(state: &mut GameState) -> Option<Decision> {
    for _ in 0..200 {
        match next(state) {
            Decision::OrderTriggers { pending, .. } => {
                act(state, Action::OrderTriggers((0..pending.len()).collect()))
            }
            Decision::CastSpellOrPass { .. }
                if state.stack.is_empty() && state.engine.pending_triggers.is_empty() =>
            {
                return None
            }
            Decision::CastSpellOrPass { .. } => act(state, Action::Pass),
            other => return Some(other),
        }
    }
    panic!("did not settle");
}

fn settled(state: &mut GameState) {
    if let Some(other) = settle(state) {
        panic!("unexpected choice: {other:?}");
    }
}

/// The first legal answer to any choice: the first target or option,
/// finishing a selection that may finish, declining a Boolean or kicker.
fn first_answer(decision: Decision) -> Action {
    match decision {
        Decision::ChooseTargets {
            legal_targets,
            can_finish: true,
            ..
        } if legal_targets.is_empty() => Action::FinishEffectSelection,
        Decision::ChooseTargets { legal_targets, .. } => Action::ChooseTarget(legal_targets[0]),
        Decision::ChooseEffectTargets {
            can_finish: true, ..
        } => Action::FinishEffectSelection,
        Decision::ChooseEffectTargets { legal_targets, .. } => {
            Action::ChooseEffectTarget(legal_targets[0])
        }
        Decision::ChooseEffectOption { .. } => Action::ChooseEffectOption(0),
        Decision::ChooseEffectBoolean { .. } => Action::ChooseEffectBoolean(false),
        Decision::ChooseCostTargets { candidates, .. } => Action::ChooseCostTarget(candidates[0]),
        Decision::ChooseCastMode { options, .. } => Action::ChooseCastMode(options[0]),
        Decision::ChooseKicker { .. } => Action::ChooseKicker(false),
        Decision::ChooseSpellMode { legal_modes, .. } => Action::ChooseSpellMode(legal_modes[0]),
        Decision::ChooseTriggerMode { legal_modes, .. } => {
            Action::ChooseTriggerMode(legal_modes[0])
        }
        Decision::ChooseOptionalCost { .. } => {
            Action::ChooseOptionalCost(OptionalCostChoice::Decline)
        }
        Decision::Discard { count, choices, .. } => {
            Action::Discard(choices.into_iter().take(count as usize).collect())
        }
        other => panic!("unexpected choice: {other:?}"),
    }
}

/// Settles, answering every choice with `answer`.
fn settle_with(state: &mut GameState, mut answer: impl FnMut(&GameState, Decision) -> Action) {
    while let Some(decision) = settle(state) {
        let action = answer(state, decision);
        act(state, action);
    }
}

fn priority(state: &mut GameState) -> (Vec<ObjectId>, Vec<(ObjectId, u8)>) {
    match next(state) {
        Decision::CastSpellOrPass {
            castable_spells,
            activatable_abilities,
            ..
        } => (castable_spells, activatable_abilities),
        other => panic!("expected priority, got {other:?}"),
    }
}

fn castable(state: &mut GameState, spell: ObjectId) -> bool {
    priority(state).0.contains(&spell)
}

fn activatable(state: &mut GameState, source: ObjectId, index: u8) -> bool {
    priority(state).1.contains(&(source, index))
}

/// Casts `spell`, answering each target prompt from `targets` in order.
fn cast(state: &mut GameState, spell: ObjectId, targets: &[Target]) {
    assert!(
        castable(state, spell),
        "{} not castable",
        state.objects.get(spell).name
    );
    act(state, Action::CastSpell(spell));
    for target in targets {
        choose_target(state, *target);
    }
}

fn choose_target(state: &mut GameState, target: Target) {
    match next(state) {
        Decision::ChooseTargets { legal_targets, .. } => {
            assert!(
                legal_targets.contains(&target),
                "{target:?} not in {legal_targets:?}"
            );
            act(state, Action::ChooseTarget(target));
        }
        Decision::ChooseEffectTargets { legal_targets, .. } => {
            assert!(
                legal_targets.contains(&target),
                "{target:?} not in {legal_targets:?}"
            );
            act(state, Action::ChooseEffectTarget(target));
        }
        other => panic!("expected targets, got {other:?}"),
    }
}

/// Activates `source`'s ability `index`, answering each target prompt.
fn activate(state: &mut GameState, source: ObjectId, index: u8, targets: &[Target]) {
    assert!(
        activatable(state, source, index),
        "{} ability {index} not activatable",
        state.objects.get(source).name
    );
    act(state, Action::ActivateAbility(source, index));
    for target in targets {
        choose_target(state, *target);
    }
}

/// Plays on until `stop` holds before a decision: passing priority, not
/// attacking or blocking, ordering triggers as given and answering any
/// other choice with `answer` (or the first legal answer).
fn run_until(
    state: &mut GameState,
    stop: impl Fn(&GameState) -> bool,
    mut answer: impl FnMut(&GameState, &Decision) -> Option<Action>,
) {
    for _ in 0..2000 {
        let decision = next(state);
        if stop(state) {
            return;
        }
        if let Some(action) = answer(state, &decision) {
            act(state, action);
            continue;
        }
        let action = match decision {
            Decision::CastSpellOrPass { .. } => Action::Pass,
            Decision::DeclareAttackers { .. } => Action::DeclareAttackers(Vec::new()),
            Decision::DeclareBlockers { .. } => Action::DeclareBlockers(Vec::new()),
            Decision::OrderTriggers { pending, .. } => {
                Action::OrderTriggers((0..pending.len()).collect())
            }
            other => first_answer(other),
        };
        act(state, action);
    }
    panic!("condition never held");
}

fn hand_contains(state: &GameState, player: PlayerId, object: ObjectId) -> bool {
    state.players[player.index()].hand.contains(&object)
}

fn mana(state: &GameState, player: PlayerId, color: ManaColor) -> u8 {
    state.players[player.index()].mana_pool[color.pool_index()]
}

#[test]
fn akroma_has_its_keywords_and_protection_from_black_and_red() {
    let mut state = islands();
    let akroma = put(&mut state, P0, "Akroma, Angel of Wrath", Zone::Battlefield);
    assert_eq!(power_toughness(&state, akroma), (6, 6));
    for kw in [
        Keywords::FLYING,
        Keywords::FIRST_STRIKE,
        Keywords::VIGILANCE,
        Keywords::TRAMPLE,
        Keywords::HASTE,
    ] {
        assert!(keyword(&state, akroma, kw));
    }
    let specter = put(&mut state, P1, "Hypnotic Specter", Zone::Battlefield);
    let piledriver = put(&mut state, P1, "Goblin Piledriver", Zone::Battlefield);
    let angel = put(&mut state, P1, "Exalted Angel", Zone::Battlefield);
    let target = Target::Object(akroma);
    assert!(engine::damage_is_prevented_by_protection(
        &state, specter, target
    ));
    assert!(engine::damage_is_prevented_by_protection(
        &state, piledriver, target
    ));
    assert!(!engine::damage_is_prevented_by_protection(
        &state, angel, target
    ));
    assert_eq!(controls(&state, P0, "Akroma, Angel of Wrath"), vec![akroma]);
    assert_eq!(name_of(&state, akroma), "Akroma, Angel of Wrath");
}

#[test]
fn careful_study_draws_two_then_discards_two() {
    let mut state = islands();
    let study = put(&mut state, P0, "Careful Study", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::U], 0);
    let library = state.players[0].library.len();
    cast(&mut state, study, &[]);
    settle_with(&mut state, |_, decision| first_answer(decision));
    assert_eq!(state.players[0].library.len(), library - 2);
    assert!(state.players[0].hand.is_empty());
    assert_eq!(state.players[0].graveyard.len(), 3);
}

#[test]
fn triskelion_enters_with_three_counters_and_pings() {
    let mut state = islands();
    let triskelion = put(&mut state, P0, "Triskelion", Zone::Hand);
    pool(&mut state, P0, &[], 6);
    cast(&mut state, triskelion, &[]);
    settled(&mut state);
    assert_eq!(zone(&state, triskelion), Zone::Battlefield);
    assert_eq!(power_toughness(&state, triskelion), (4, 4));
    activate(&mut state, triskelion, 0, &[Target::Player(P1)]);
    settled(&mut state);
    assert_eq!(state.players[1].life, 19);
    assert_eq!(power_toughness(&state, triskelion), (3, 3));
}

#[test]
fn unearth_returns_a_cheap_creature_only_and_cycles() {
    let mut state = islands();
    let piledriver = put(&mut state, P0, "Goblin Piledriver", Zone::Graveyard);
    let angel = put(&mut state, P0, "Exalted Angel", Zone::Graveyard);
    let unearth = put(&mut state, P0, "Unearth", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::B], 0);
    assert!(castable(&mut state, unearth));
    act(&mut state, Action::CastSpell(unearth));
    match next(&mut state) {
        Decision::ChooseTargets { legal_targets, .. } => {
            assert!(legal_targets.contains(&Target::Object(piledriver)));
            assert!(!legal_targets.contains(&Target::Object(angel)));
        }
        other => panic!("expected targets, got {other:?}"),
    }
    act(&mut state, Action::ChooseTarget(Target::Object(piledriver)));
    settled(&mut state);
    assert_eq!(zone(&state, piledriver), Zone::Battlefield);
    assert_eq!(zone(&state, angel), Zone::Graveyard);

    let mut state = islands();
    let unearth = put(&mut state, P0, "Unearth", Zone::Hand);
    pool(&mut state, P0, &[], 2);
    activate(&mut state, unearth, 0, &[]);
    settled(&mut state);
    assert_eq!(zone(&state, unearth), Zone::Graveyard);
    assert_eq!(state.players[0].hand.len(), 1);
}

#[test]
fn trevas_ruins_returns_a_non_lair_land_or_is_sacrificed() {
    let mut state = islands();
    let forest = put(&mut state, P0, "Forest", Zone::Battlefield);
    let ruins = put(&mut state, P0, "Treva's Ruins", Zone::Hand);
    assert!(def("Treva's Ruins").subtypes.contains(&Subtype::Lair));
    next(&mut state);
    act(&mut state, Action::PlayLand(ruins));
    settle_with(&mut state, |_, decision| match decision {
        Decision::ChooseEffectTargets {
            legal_targets,
            selected_count: 0,
            ..
        } => {
            assert_eq!(legal_targets, vec![Target::Object(forest)]);
            Action::ChooseEffectTarget(Target::Object(forest))
        }
        other => first_answer(other),
    });
    assert!(hand_contains(&state, P0, forest));
    assert_eq!(zone(&state, ruins), Zone::Battlefield);
    next(&mut state);
    for color in [ManaColor::G, ManaColor::W, ManaColor::U] {
        state.objects.get_mut(ruins).tapped = false;
        act(&mut state, Action::ActivateManaAbilityChoice(ruins, color));
        assert_eq!(mana(&state, P0, color), 1);
    }

    let mut state = islands();
    let ruins = put(&mut state, P0, "Treva's Ruins", Zone::Hand);
    next(&mut state);
    act(&mut state, Action::PlayLand(ruins));
    settled(&mut state);
    assert_eq!(zone(&state, ruins), Zone::Graveyard);
}

#[test]
fn palinchron_untaps_lands_and_returns_to_hand() {
    let mut state = islands();
    let island = put(&mut state, P0, "Island", Zone::Battlefield);
    state.objects.get_mut(island).tapped = true;
    let palinchron = put(&mut state, P0, "Palinchron", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::U, ManaColor::U], 5);
    cast(&mut state, palinchron, &[]);
    settle_with(&mut state, |_, decision| match decision {
        Decision::ChooseEffectTargets {
            legal_targets,
            selected_count: 0,
            ..
        } => Action::ChooseEffectTarget(legal_targets[0]),
        other => first_answer(other),
    });
    assert_eq!(zone(&state, palinchron), Zone::Battlefield);
    assert!(!state.objects.get(island).tapped);
    assert!(keyword(&state, palinchron, Keywords::FLYING));
    pool(&mut state, P0, &[ManaColor::U, ManaColor::U], 2);
    activate(&mut state, palinchron, 0, &[]);
    settled(&mut state);
    assert_eq!(zone(&state, palinchron), Zone::Hand);
}

#[test]
fn verdant_force_makes_a_saproling_in_each_upkeep() {
    let mut state = islands();
    put(&mut state, P0, "Verdant Force", Zone::Battlefield);
    assert!(def("Saproling Token")
        .subtypes
        .contains(&Subtype::Saproling));
    // The opponent's upkeep comes first.
    run_until(
        &mut state,
        |state| !controls(state, P0, "Saproling Token").is_empty(),
        |_, _| None,
    );
    let tokens = controls(&state, P0, "Saproling Token");
    assert_eq!(tokens.len(), 1);
    assert_eq!(power_toughness(&state, tokens[0]), (1, 1));
    assert!(controls(&state, P1, "Saproling Token").is_empty());
}

// ---- Reanimator ------------------------------------------------------------------------

fn fill_graveyard(state: &mut GameState, player: PlayerId, count: usize) {
    for _ in 0..count {
        put(state, player, "Island", Zone::Graveyard);
    }
}

/// Plays on, attacking with `attackers`, until the blockers are declared;
/// returns the legal blockers of that decision.
fn attack_and_get_blockers(
    state: &mut GameState,
    attackers: &[ObjectId],
) -> Vec<(ObjectId, Vec<ObjectId>)> {
    for _ in 0..200 {
        match next(state) {
            Decision::DeclareAttackers { .. } => {
                act(state, Action::DeclareAttackers(attackers.to_vec()))
            }
            Decision::DeclareBlockers { legal_blockers, .. } => return legal_blockers,
            // No block was possible: the decision never came.
            Decision::CastSpellOrPass { .. }
                if matches!(
                    state.step,
                    Step::DeclareBlockers | Step::CombatDamage | Step::EndCombat | Step::Main2
                ) =>
            {
                return Vec::new()
            }
            Decision::CastSpellOrPass { .. } => act(state, Action::Pass),
            Decision::OrderTriggers { pending, .. } => {
                act(state, Action::OrderTriggers((0..pending.len()).collect()))
            }
            other => act(state, first_answer(other)),
        }
    }
    panic!("blockers were never declared");
}

#[test]
fn undiscovered_paradise_taps_for_any_color_and_returns_next_untap_step() {
    let mut state = islands();
    let paradise = put(&mut state, P0, "Undiscovered Paradise", Zone::Battlefield);
    let other = put(&mut state, P0, "Undiscovered Paradise", Zone::Battlefield);
    next(&mut state);
    for color in [ManaColor::W, ManaColor::R] {
        let mut probe = state.clone();
        act(
            &mut probe,
            Action::ActivateManaAbilityChoice(paradise, color),
        );
        assert_eq!(mana(&probe, P0, color), 1);
    }
    act(
        &mut state,
        Action::ActivateManaAbilityChoice(paradise, ManaColor::R),
    );
    assert_eq!(mana(&state, P0, ManaColor::R), 1);
    // The untapped one is not returned: only the tapped-for-mana land is.
    run_until(&mut state, |s| zone(s, paradise) == Zone::Hand, |_, _| None);
    assert!(hand_contains(&state, P0, paradise));
    assert_eq!(zone(&state, other), Zone::Battlefield);
}

#[test]
fn reflecting_pool_adds_types_other_lands_could_produce() {
    let mut state = islands();
    let pool_land = put(&mut state, P0, "Reflecting Pool", Zone::Battlefield);
    next(&mut state);
    assert!(engine::step(
        &mut state,
        Action::ActivateManaAbilityChoice(pool_land, ManaColor::G)
    )
    .is_err());
    put(&mut state, P0, "Treva's Ruins", Zone::Battlefield);
    put(&mut state, P1, "Swamp", Zone::Battlefield);
    next(&mut state);
    assert!(engine::step(
        &mut state,
        Action::ActivateManaAbilityChoice(pool_land, ManaColor::B)
    )
    .is_err());
    act(
        &mut state,
        Action::ActivateManaAbilityChoice(pool_land, ManaColor::U),
    );
    assert_eq!(mana(&state, P0, ManaColor::U), 1);

    // The planner can pay with it even while Treva's Ruins is tapped.
    let mut state = islands();
    let pool_land = put(&mut state, P0, "Reflecting Pool", Zone::Battlefield);
    let ruins = put(&mut state, P0, "Treva's Ruins", Zone::Battlefield);
    state.objects.get_mut(ruins).tapped = true;
    let study = put(&mut state, P0, "Careful Study", Zone::Hand);
    assert!(castable(&mut state, study));
    cast(&mut state, study, &[]);
    next(&mut state);
    assert!(state.objects.get(pool_land).tapped);
}

#[test]
fn avatar_of_woe_costs_six_less_with_ten_creature_cards_and_has_fear() {
    let mut state = islands();
    let avatar = put(&mut state, P0, "Avatar of Woe", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::B, ManaColor::B], 0);
    assert!(!castable(&mut state, avatar), "nine creature cards");
    for _ in 0..5 {
        put(&mut state, P0, "Llanowar Elves", Zone::Graveyard);
    }
    for _ in 0..4 {
        put(&mut state, P1, "Llanowar Elves", Zone::Graveyard);
    }
    put(&mut state, P1, "Island", Zone::Graveyard);
    assert!(!castable(&mut state, avatar), "nine creature cards");
    put(&mut state, P1, "Llanowar Elves", Zone::Graveyard);
    assert!(castable(&mut state, avatar), "ten creature cards in all");
    cast(&mut state, avatar, &[]);
    settled(&mut state);
    assert_eq!(zone(&state, avatar), Zone::Battlefield);
    assert_eq!(power_toughness(&state, avatar), (6, 5));

    // Fear: only black and artifact creatures block it.
    let mut state = islands();
    let avatar = put(&mut state, P0, "Avatar of Woe", Zone::Battlefield);
    let green = put(&mut state, P1, "Llanowar Elves", Zone::Battlefield);
    let black = put(&mut state, P1, "Hypnotic Specter", Zone::Battlefield);
    let artifact = put(&mut state, P1, "Triskelion", Zone::Battlefield);
    let blockers = attack_and_get_blockers(&mut state, &[avatar]);
    let can_block = |creature: ObjectId| {
        blockers
            .iter()
            .any(|(attacker, blockers)| *attacker == avatar && blockers.contains(&creature))
    };
    assert!(!can_block(green));
    assert!(can_block(black));
    assert!(can_block(artifact));
}

#[test]
fn avatar_of_woe_destroys_a_creature_that_cannot_regenerate() {
    let mut state = islands();
    let avatar = put(&mut state, P0, "Avatar of Woe", Zone::Battlefield);
    let victim = put(&mut state, P1, "Llanowar Elves", Zone::Battlefield);
    activate(&mut state, avatar, 0, &[Target::Object(victim)]);
    settled(&mut state);
    assert_eq!(zone(&state, victim), Zone::Graveyard);
    assert!(state.objects.get(avatar).tapped);
}

#[test]
fn exhume_lets_each_player_choose_a_creature_from_their_graveyard() {
    let mut state = islands();
    let exhume = put(&mut state, P0, "Exhume", Zone::Hand);
    let elves = put(&mut state, P0, "Llanowar Elves", Zone::Graveyard);
    let piledriver = put(&mut state, P0, "Goblin Piledriver", Zone::Graveyard);
    let specter = put(&mut state, P1, "Hypnotic Specter", Zone::Graveyard);
    let angel = put(&mut state, P1, "Exalted Angel", Zone::Graveyard);
    let spell = put(&mut state, P1, "Careful Study", Zone::Graveyard);
    pool(&mut state, P0, &[ManaColor::B], 1);
    cast(&mut state, exhume, &[]);
    let mut seats = Vec::new();
    settle_with(&mut state, |_, decision| match decision {
        Decision::ChooseEffectTargets {
            legal_targets,
            player,
            ..
        } => {
            seats.push(player);
            Action::ChooseEffectTarget(legal_targets[1])
        }
        other => first_answer(other),
    });
    assert_eq!(seats, vec![P0, P1], "the active player chooses first");
    assert_eq!(zone(&state, piledriver), Zone::Battlefield);
    assert_eq!(zone(&state, angel), Zone::Battlefield);
    assert_eq!(zone(&state, elves), Zone::Graveyard);
    assert_eq!(zone(&state, specter), Zone::Graveyard);
    assert_eq!(zone(&state, spell), Zone::Graveyard);
    assert_eq!(state.objects.get(angel).controller, P1);

    // A lone creature card needs no choice, and an empty graveyard is fine.
    let mut state = islands();
    let exhume = put(&mut state, P0, "Exhume", Zone::Hand);
    let elves = put(&mut state, P0, "Llanowar Elves", Zone::Graveyard);
    pool(&mut state, P0, &[ManaColor::B], 1);
    cast(&mut state, exhume, &[]);
    settled(&mut state);
    assert_eq!(zone(&state, elves), Zone::Battlefield);
}
#[test]
fn life_animates_lands_until_end_of_turn_and_death_reanimates_for_life() {
    let mut state = islands();
    let forest = put(&mut state, P0, "Forest", Zone::Battlefield);
    let island = put(&mut state, P0, "Island", Zone::Battlefield);
    let enemy = put(&mut state, P1, "Island", Zone::Battlefield);
    let card = put(&mut state, P0, "Life // Death", Zone::Hand);
    assert_eq!(def("Life // Death").mana_value, 3);
    assert_eq!(
        def("Life // Death").adventure.as_ref().map(|d| d.name),
        Some("Death")
    );
    pool(&mut state, P0, &[ManaColor::G], 0);
    cast_split_half(&mut state, card, 0, &[]);
    settled(&mut state);
    for land in [forest, island] {
        assert!(engine::object_has_type(&state, land, CardType::Creature));
        assert!(engine::object_has_type(&state, land, CardType::Land));
        assert!(!engine::object_has_type(&state, land, CardType::Artifact));
        assert_eq!(power_toughness(&state, land), (1, 1));
    }
    assert!(!engine::object_has_type(&state, enemy, CardType::Creature));
    assert_eq!(zone(&state, card), Zone::Graveyard);
    // They are lands again after the turn ends.
    run_until(&mut state, |s| s.active_player == P1, |_, _| None);
    assert!(!engine::object_has_type(&state, forest, CardType::Creature));

    let mut state = islands();
    let angel = put(&mut state, P0, "Exalted Angel", Zone::Graveyard);
    let elves = put(&mut state, P0, "Llanowar Elves", Zone::Graveyard);
    let card = put(&mut state, P0, "Life // Death", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::B], 1);
    cast_split_half(&mut state, card, 1, &[Target::Object(angel)]);
    settled(&mut state);
    assert_eq!(zone(&state, angel), Zone::Battlefield);
    assert_eq!(zone(&state, elves), Zone::Graveyard);
    assert_eq!(
        state.players[0].life, 14,
        "six life for a mana value of six"
    );
    assert_eq!(zone(&state, card), Zone::Graveyard);
}

/// Casts one half of a split card: `half` 0 is the first, 1 the second.
fn cast_split_half(state: &mut GameState, card: ObjectId, half: usize, targets: &[Target]) {
    assert!(castable(state, card));
    act(state, Action::CastSpell(card));
    let mut targets = targets.iter();
    loop {
        match next(state) {
            Decision::ChooseSpellMode { .. } => act(state, Action::ChooseSpellMode(half as u8)),
            Decision::ChooseCastMode { options, .. } => act(
                state,
                Action::ChooseCastMode(options[half.min(options.len() - 1)]),
            ),
            Decision::ChooseTargets { legal_targets, .. } => {
                let target = targets.next().copied().unwrap_or(legal_targets[0]);
                assert!(legal_targets.contains(&target), "{target:?}");
                act(state, Action::ChooseTarget(target));
            }
            _ => return,
        }
    }
}

#[test]
fn petradon_exiles_two_lands_and_returns_them_when_it_leaves() {
    let mut state = islands();
    let forest = put(&mut state, P0, "Forest", Zone::Battlefield);
    let island = put(&mut state, P1, "Island", Zone::Battlefield);
    let keep = put(&mut state, P1, "Swamp", Zone::Battlefield);
    let petradon = put(&mut state, P0, "Petradon", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::R, ManaColor::R], 6);
    cast(&mut state, petradon, &[]);
    let mut picks = vec![Target::Object(forest), Target::Object(island)].into_iter();
    settle_with(&mut state, |_, decision| match decision {
        Decision::ChooseTargets { legal_targets, .. } => {
            let pick = picks.next().expect("two picks");
            assert!(legal_targets.contains(&pick), "{pick:?}");
            Action::ChooseTarget(pick)
        }
        other => first_answer(other),
    });
    assert_eq!(zone(&state, petradon), Zone::Battlefield);
    assert_eq!(zone(&state, forest), Zone::Exile);
    assert_eq!(zone(&state, island), Zone::Exile);
    assert_eq!(zone(&state, keep), Zone::Battlefield);
    assert_eq!(power_toughness(&state, petradon), (5, 6));
    pool(&mut state, P0, &[ManaColor::R], 0);
    activate(&mut state, petradon, 0, &[]);
    settled(&mut state);
    assert_eq!(power_toughness(&state, petradon), (6, 6));

    mtg_kernel::event::propose_and_commit(
        &mut state,
        mtg_kernel::event::ProposedEvent::zone_change(petradon, Zone::Graveyard),
    );
    settled(&mut state);
    assert_eq!(zone(&state, forest), Zone::Battlefield);
    assert_eq!(zone(&state, island), Zone::Battlefield);
    assert_eq!(state.objects.get(forest).controller, P0);
    assert_eq!(state.objects.get(island).controller, P1, "owner's control");
}

#[test]
fn phantom_nishoba_prevents_damage_for_a_counter_and_gains_life() {
    let mut state = islands();
    let nishoba = put(&mut state, P0, "Phantom Nishoba", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::G, ManaColor::W], 5);
    cast(&mut state, nishoba, &[]);
    settled(&mut state);
    assert_eq!(power_toughness(&state, nishoba), (7, 7));
    assert!(keyword(&state, nishoba, Keywords::TRAMPLE));
    let triskelion = put(&mut state, P0, "Triskelion", Zone::Battlefield);
    state.objects.get_mut(triskelion).counters.plus1_plus1 = 3;
    activate(&mut state, triskelion, 0, &[Target::Object(nishoba)]);
    settled(&mut state);
    assert_eq!(state.objects.get(nishoba).damage, 0);
    assert_eq!(
        power_toughness(&state, nishoba),
        (6, 6),
        "one counter fewer"
    );
    assert_eq!(zone(&state, nishoba), Zone::Battlefield);

    // Dealing combat damage gains that much life.
    state.objects.get_mut(nishoba).summoning_sick = false;
    run_until(
        &mut state,
        |s| s.players[1].life < 20,
        |_, decision| match decision {
            Decision::DeclareAttackers { .. } => Some(Action::DeclareAttackers(vec![nishoba])),
            _ => None,
        },
    );
    settled(&mut state);
    assert_eq!(state.players[1].life, 14);
    assert_eq!(state.players[0].life, 26);
}

#[test]
fn putrid_imp_gets_threshold_boost_cannot_block_and_flies_for_a_discard() {
    let mut state = islands();
    let imp = put(&mut state, P0, "Putrid Imp", Zone::Battlefield);
    assert_eq!(power_toughness(&state, imp), (1, 1));
    fill_graveyard(&mut state, P0, 6);
    assert_eq!(power_toughness(&state, imp), (1, 1));
    fill_graveyard(&mut state, P0, 1);
    assert_eq!(power_toughness(&state, imp), (2, 2));

    // With threshold it cannot block; without, it can.
    for (cards, can_block) in [(7, false), (6, true)] {
        let mut state = islands();
        state.active_player = P1;
        state.priority_player = P1;
        let imp = put(&mut state, P0, "Putrid Imp", Zone::Battlefield);
        let attacker = put(&mut state, P1, "Llanowar Elves", Zone::Battlefield);
        fill_graveyard(&mut state, P0, cards);
        let blockers = attack_and_get_blockers(&mut state, &[attacker]);
        let allowed = blockers.iter().any(|(_, list)| list.contains(&imp));
        assert_eq!(allowed, can_block, "{cards} cards");
    }

    let mut state = islands();
    let imp = put(&mut state, P0, "Putrid Imp", Zone::Battlefield);
    put(&mut state, P0, "Island", Zone::Hand);
    assert!(!keyword(&state, imp, Keywords::FLYING));
    activate(&mut state, imp, 0, &[]);
    settle_with(&mut state, |_, decision| first_answer(decision));
    assert!(keyword(&state, imp, Keywords::FLYING));
    assert!(state.players[0].hand.is_empty());
}
// ---- Full English Breakfast ------------------------------------------------------------

#[test]
fn hermit_druid_reveals_until_a_basic_land() {
    let mut state = game(&["Careful Study"; 20]);
    let forest = put(&mut state, P0, "Forest", Zone::Library);
    let first = put(&mut state, P0, "Careful Study", Zone::Library);
    let second = put(&mut state, P0, "Careful Study", Zone::Library);
    let druid = put(&mut state, P0, "Hermit Druid", Zone::Battlefield);
    pool(&mut state, P0, &[ManaColor::G], 0);
    activate(&mut state, druid, 0, &[]);
    settled(&mut state);
    assert!(hand_contains(&state, P0, forest));
    assert_eq!(zone(&state, first), Zone::Graveyard);
    assert_eq!(zone(&state, second), Zone::Graveyard);
    assert_eq!(state.players[0].graveyard.len(), 2);
    assert!(state.objects.get(druid).tapped);

    // No basic land: the whole library is revealed and put into the graveyard.
    let mut state = game(&["Careful Study"; 20]);
    let druid = put(&mut state, P0, "Hermit Druid", Zone::Battlefield);
    pool(&mut state, P0, &[ManaColor::G], 0);
    activate(&mut state, druid, 0, &[]);
    settled(&mut state);
    assert!(state.players[0].library.is_empty());
    assert_eq!(state.players[0].graveyard.len(), 20);
    assert!(state.players[0].hand.is_empty());
}

#[test]
fn krosan_reclamation_shuffles_up_to_two_cards_and_has_flashback() {
    let mut state = islands();
    let reclamation = put(&mut state, P0, "Krosan Reclamation", Zone::Hand);
    let one = put(&mut state, P0, "Llanowar Elves", Zone::Graveyard);
    let two = put(&mut state, P0, "Goblin Piledriver", Zone::Graveyard);
    let three = put(&mut state, P0, "Exalted Angel", Zone::Graveyard);
    let library = state.players[0].library.len();
    pool(&mut state, P0, &[ManaColor::G], 1);
    cast(
        &mut state,
        reclamation,
        &[Target::Player(P0), Target::Object(one), Target::Object(two)],
    );
    settle_with(&mut state, |_, decision| match decision {
        Decision::ChooseTargets {
            can_finish: true, ..
        } => Action::FinishEffectSelection,
        other => first_answer(other),
    });
    assert_eq!(zone(&state, one), Zone::Library);
    assert_eq!(zone(&state, two), Zone::Library);
    assert_eq!(zone(&state, three), Zone::Graveyard);
    assert_eq!(state.players[0].library.len(), library + 2);
    assert_eq!(zone(&state, reclamation), Zone::Graveyard);

    // Flashback {1}{G}: with no target cards, only the player.
    pool(&mut state, P0, &[ManaColor::G], 1);
    assert!(castable(&mut state, reclamation));
    act(&mut state, Action::CastSpell(reclamation));
    let mut chose_player = false;
    settle_with(&mut state, |_, decision| match decision {
        Decision::ChooseTargets { legal_targets, .. } if !chose_player => {
            chose_player = true;
            assert!(legal_targets.contains(&Target::Player(P0)));
            Action::ChooseTarget(Target::Player(P0))
        }
        Decision::ChooseTargets {
            can_finish: true, ..
        } => Action::FinishEffectSelection,
        other => first_answer(other),
    });
    assert_eq!(zone(&state, reclamation), Zone::Exile);
}

#[test]
fn karmic_guide_reanimates_and_has_echo() {
    let mut state = islands();
    let guide = put(&mut state, P0, "Karmic Guide", Zone::Hand);
    let elves = put(&mut state, P0, "Llanowar Elves", Zone::Graveyard);
    put(&mut state, P0, "Island", Zone::Graveyard);
    pool(&mut state, P0, &[ManaColor::W, ManaColor::W], 3);
    cast(&mut state, guide, &[]);
    settle_with(&mut state, |_, decision| match decision {
        Decision::ChooseTargets { legal_targets, .. } => {
            assert_eq!(legal_targets, vec![Target::Object(elves)]);
            Action::ChooseTarget(Target::Object(elves))
        }
        other => first_answer(other),
    });
    assert_eq!(zone(&state, guide), Zone::Battlefield);
    assert_eq!(zone(&state, elves), Zone::Battlefield);
    assert!(keyword(&state, guide, Keywords::FLYING));
    let specter = put(&mut state, P1, "Hypnotic Specter", Zone::Battlefield);
    assert!(engine::damage_is_prevented_by_protection(
        &state,
        specter,
        Target::Object(guide)
    ));

    // Unpaid echo sacrifices it in its controller's next upkeep.
    let turn = state.turn;
    let mut unpaid = state.clone();
    run_until(
        &mut unpaid,
        |s| s.turn > turn && s.active_player == P0 && s.step == Step::Main1,
        |_, decision| match decision {
            Decision::ChooseEffectOption { .. } => Some(Action::ChooseEffectOption(1)),
            _ => None,
        },
    );
    assert_eq!(zone(&unpaid, guide), Zone::Graveyard);
    // Paid echo ({3}{W}{W}) keeps it.
    for _ in 0..3 {
        put(&mut state, P0, "Island", Zone::Battlefield);
    }
    for _ in 0..2 {
        put(&mut state, P0, "Plains", Zone::Battlefield);
    }
    run_until(
        &mut state,
        |s| s.turn > turn && s.active_player == P0 && s.step == Step::Main1,
        |_, decision| match decision {
            Decision::ChooseEffectOption { .. } => Some(Action::ChooseEffectOption(0)),
            _ => None,
        },
    );
    assert_eq!(zone(&state, guide), Zone::Battlefield);
}

#[test]
fn battlefield_scrounger_needs_threshold_and_moves_three_cards_to_the_library() {
    let mut state = islands();
    let scrounger = put(&mut state, P0, "Battlefield Scrounger", Zone::Battlefield);
    assert_eq!(power_toughness(&state, scrounger), (3, 3));
    assert!(def("Battlefield Scrounger")
        .subtypes
        .contains(&Subtype::Centaur));
    fill_graveyard(&mut state, P0, 6);
    assert!(!activatable(&mut state, scrounger, 0), "six cards");
    fill_graveyard(&mut state, P0, 1);
    let library = state.players[0].library.len();
    activate(&mut state, scrounger, 0, &[]);
    settle_with(&mut state, |_, decision| match decision {
        Decision::ChooseCostTargets { candidates, .. } => Action::ChooseCostTarget(candidates[0]),
        other => first_answer(other),
    });
    assert_eq!(power_toughness(&state, scrounger), (6, 6));
    assert_eq!(state.players[0].graveyard.len(), 4);
    assert_eq!(state.players[0].library.len(), library + 3);
    // Once each turn.
    fill_graveyard(&mut state, P0, 3);
    assert!(!activatable(&mut state, scrounger, 0), "once each turn");
}

#[test]
fn phyrexian_devourer_grows_by_the_exiled_card_and_is_sacrificed_at_seven_power() {
    let mut state = islands();
    let devourer = put(&mut state, P0, "Phyrexian Devourer", Zone::Battlefield);
    let cheap = put(&mut state, P0, "Unearth", Zone::Library);
    activate(&mut state, devourer, 0, &[]);
    settled(&mut state);
    assert_eq!(zone(&state, cheap), Zone::Exile);
    assert_eq!(power_toughness(&state, devourer), (2, 2));

    let big = put(&mut state, P0, "Triskelion", Zone::Library);
    activate(&mut state, devourer, 0, &[]);
    settled(&mut state);
    assert_eq!(zone(&state, big), Zone::Exile);
    assert_eq!(zone(&state, devourer), Zone::Graveyard, "power 8");

    // A land exiled adds nothing.
    let mut state = islands();
    let devourer = put(&mut state, P0, "Phyrexian Devourer", Zone::Battlefield);
    activate(&mut state, devourer, 0, &[]);
    settled(&mut state);
    assert_eq!(power_toughness(&state, devourer), (1, 1));
    assert_eq!(state.players[0].library.len(), 19);
}

// ---- Fix round (review findings on PR #565) -------------------------------------------

/// A: two blockers deal combat damage to Phantom Nishoba at once, and only
/// one counter comes off for the batch.
#[test]
fn phantom_nishoba_loses_one_counter_per_batch_of_simultaneous_damage() {
    let mut state = islands();
    let nishoba = put(&mut state, P0, "Phantom Nishoba", Zone::Battlefield);
    state.objects.get_mut(nishoba).counters.plus1_plus1 = 7;
    let first = put(&mut state, P1, "Llanowar Elves", Zone::Battlefield);
    let second = put(&mut state, P1, "Llanowar Elves", Zone::Battlefield);
    run_until(
        &mut state,
        |s| s.step == Step::EndCombat,
        |_, decision| match decision {
            Decision::DeclareAttackers { .. } => Some(Action::DeclareAttackers(vec![nishoba])),
            Decision::DeclareBlockers { .. } => Some(Action::DeclareBlockers(vec![
                (first, nishoba),
                (second, nishoba),
            ])),
            _ => None,
        },
    );
    assert_eq!(state.objects.get(nishoba).damage, 0);
    assert_eq!(
        state.objects.get(nishoba).counters.plus1_plus1,
        6,
        "one counter for the whole batch"
    );
}

/// A: damage that cannot be prevented is dealt, and the prevention effect
/// still removes its counter (615.12).
#[test]
fn phantom_nishoba_takes_unpreventable_damage_and_still_loses_a_counter() {
    let mut state = islands();
    let nishoba = put(&mut state, P0, "Phantom Nishoba", Zone::Battlefield);
    state.objects.get_mut(nishoba).counters.plus1_plus1 = 7;
    state
        .engine
        .until_end_of_turn
        .push(engine::UntilEndOfTurnEffect::DamageCannotBePrevented {
            timestamp: 1_000_000,
            duration: engine::EffectDuration::EndOfTurn,
        });
    let triskelion = put(&mut state, P0, "Triskelion", Zone::Battlefield);
    state.objects.get_mut(triskelion).counters.plus1_plus1 = 3;
    activate(&mut state, triskelion, 0, &[Target::Object(nishoba)]);
    settled(&mut state);
    assert_eq!(state.objects.get(nishoba).damage, 1, "dealt");
    assert_eq!(state.objects.get(nishoba).counters.plus1_plus1, 6);
}

/// A: without its abilities (Dress Down) Phantom Nishoba prevents nothing
/// and gains no life from the damage it deals.
#[test]
fn phantom_nishoba_without_abilities_neither_prevents_nor_gains_life() {
    let mut state = islands();
    let dress_down = put(&mut state, P0, "Dress Down", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::U], 1);
    cast(&mut state, dress_down, &[]);
    settled(&mut state);
    let nishoba = put(&mut state, P0, "Phantom Nishoba", Zone::Battlefield);
    state.objects.get_mut(nishoba).counters.plus1_plus1 = 7;
    let bolt = put(&mut state, P0, "Lightning Bolt", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::R], 0);
    cast(&mut state, bolt, &[Target::Object(nishoba)]);
    settled(&mut state);
    assert_eq!(state.objects.get(nishoba).damage, 3, "not prevented");
    assert_eq!(state.objects.get(nishoba).counters.plus1_plus1, 7);

    state.objects.get_mut(nishoba).damage = 0;
    run_until(
        &mut state,
        |s| s.players[1].life < 20,
        |_, decision| match decision {
            Decision::DeclareAttackers { .. } => Some(Action::DeclareAttackers(vec![nishoba])),
            _ => None,
        },
    );
    settled(&mut state);
    assert_eq!(state.players[1].life, 13);
    assert_eq!(state.players[0].life, 20, "no life gain without abilities");
}

#[test]
fn nishoba_life_trigger_uses_damage_time_abilities_even_after_lethal_damage() {
    use mtg_kernel::event::{self, ProposedEvent};

    for suppressed in [false, true] {
        let mut state = islands();
        if suppressed {
            let dress_down = put(&mut state, P0, "Dress Down", Zone::Hand);
            pool(&mut state, P0, &[ManaColor::U], 1);
            cast(&mut state, dress_down, &[]);
            settled(&mut state);
        }
        let nishoba = put(&mut state, P0, "Phantom Nishoba", Zone::Battlefield);
        state.objects.get_mut(nishoba).counters.plus1_plus1 = 7;
        let other = put(&mut state, P1, "Llanowar Elves", Zone::Battlefield);
        state.engine.until_end_of_turn.push(
            engine::UntilEndOfTurnEffect::DamageCannotBePrevented {
                timestamp: 1_000_000,
                duration: engine::EffectDuration::EndOfTurn,
            },
        );
        event::propose_and_commit_batch(
            &mut state,
            vec![
                ProposedEvent::damage(nishoba, Target::Player(P1), 7),
                ProposedEvent::damage(other, Target::Object(nishoba), 7),
            ],
        );
        // The inter-wave combat SBA path can remove the source before the
        // pending damage triggers are collected.
        mtg_kernel::trigger::sba_fixed_point(&mut state);
        assert_eq!(state.objects.get(nishoba).zone, Zone::Graveyard);
        let triggers = mtg_kernel::trigger::collect_and_process(&mut state);
        state.engine.pending_triggers.extend(triggers);
        settled(&mut state);
        assert_eq!(state.players[P1.index()].life, 13);
        assert_eq!(
            state.players[P0.index()].life,
            if suppressed { 20 } else { 27 }
        );
    }
}

/// B: with Dress Down on the battlefield a creature enters without its
/// "enters with counters" replacement (614.12).
#[test]
fn entry_counters_are_not_applied_while_abilities_are_removed() {
    let mut state = islands();
    let dress_down = put(&mut state, P0, "Dress Down", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::U], 1);
    cast(&mut state, dress_down, &[]);
    settled(&mut state);
    let triskelion = put(&mut state, P0, "Triskelion", Zone::Hand);
    pool(&mut state, P0, &[], 6);
    cast(&mut state, triskelion, &[]);
    settled(&mut state);
    assert_eq!(zone(&state, triskelion), Zone::Battlefield);
    assert_eq!(state.objects.get(triskelion).counters.plus1_plus1, 0);
    let nishoba = put(&mut state, P0, "Phantom Nishoba", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::G, ManaColor::W], 5);
    cast(&mut state, nishoba, &[]);
    settled(&mut state);
    // Without its seven counters the 0/0 dies.
    assert_eq!(zone(&state, nishoba), Zone::Graveyard);
}

fn top_trigger(state: &GameState) -> Option<Target> {
    state
        .stack
        .last()
        .filter(|item| item.kind == mtg_kernel::state::StackItemKind::TriggeredAbility)
        .map(|item| Target::StackItem(item.v4.stack_item_id))
}

/// C: a state trigger triggers again once its previous instance left the
/// stack (603.8): a Stifled sacrifice trigger is replaced while the power
/// stays at 7 or more.
#[test]
fn phyrexian_devourer_triggers_again_after_its_trigger_was_countered() {
    let mut state = islands();
    let devourer = put(&mut state, P0, "Phyrexian Devourer", Zone::Battlefield);
    let big = put(&mut state, P0, "Triskelion", Zone::Library);
    let stifle = put(&mut state, P0, "Stifle", Zone::Hand);
    activate(&mut state, devourer, 0, &[]);
    run_until(&mut state, |s| top_trigger(s).is_some(), |_, _| None);
    assert_eq!(zone(&state, big), Zone::Exile);
    let trigger = top_trigger(&state).unwrap();
    pool(&mut state, P0, &[ManaColor::U], 0);
    cast(&mut state, stifle, &[trigger]);
    settled(&mut state);
    assert_eq!(zone(&state, stifle), Zone::Graveyard);
    assert_eq!(
        zone(&state, devourer),
        Zone::Graveyard,
        "the second instance sacrificed it"
    );
}

/// D: Palinchron's bounce does nothing if it left the battlefield first.
#[test]
fn palinchron_bounce_does_nothing_after_it_left_the_battlefield() {
    let mut state = islands();
    let palinchron = put(&mut state, P0, "Palinchron", Zone::Battlefield);
    pool(&mut state, P0, &[ManaColor::U, ManaColor::U], 2);
    activate(&mut state, palinchron, 0, &[]);
    assert!(matches!(next(&mut state), Decision::CastSpellOrPass { .. }));
    assert!(!state.stack.is_empty());
    mtg_kernel::event::propose_and_commit(
        &mut state,
        mtg_kernel::event::ProposedEvent::zone_change(palinchron, Zone::Graveyard),
    );
    settled(&mut state);
    assert_eq!(zone(&state, palinchron), Zone::Graveyard);
    assert!(!hand_contains(&state, P0, palinchron));
}

/// E: Reflecting Pool reads what each other land could produce now: a land
/// changed to a Swamp by Vision Charm gives {B} and no longer {U}.
#[test]
fn reflecting_pool_follows_a_land_type_change() {
    let mut state = islands();
    let pool_land = put(&mut state, P0, "Reflecting Pool", Zone::Battlefield);
    put(&mut state, P0, "Island", Zone::Battlefield);
    let charm = put(&mut state, P0, "Vision Charm", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::U], 0);
    act(&mut state, Action::CastSpell(charm));
    let mut option = 0;
    settle_with(&mut state, |_, decision| match decision {
        Decision::ChooseSpellMode { .. } => Action::ChooseSpellMode(1),
        Decision::ChooseEffectOption { .. } => {
            option += 1;
            // The Island type, then the Swamp type.
            Action::ChooseEffectOption(if option == 1 { 1 } else { 2 })
        }
        other => first_answer(other),
    });
    next(&mut state);
    // The Island is a Swamp now: the Pool has the one color, black.
    act(&mut state, Action::ActivateManaAbility(pool_land));
    assert_eq!(mana(&state, P0, ManaColor::B), 1);
    assert_eq!(mana(&state, P0, ManaColor::U), 0);
}

/// E: "could produce" ignores activation conditions (Tainted Field without a
/// Swamp still counts for {W} and {B}).
#[test]
fn reflecting_pool_ignores_activation_conditions_of_other_lands() {
    let mut state = islands();
    let pool_land = put(&mut state, P0, "Reflecting Pool", Zone::Battlefield);
    put(&mut state, P0, "Tainted Field", Zone::Battlefield);
    next(&mut state);
    assert!(engine::step(
        &mut state,
        Action::ActivateManaAbilityChoice(pool_land, ManaColor::R)
    )
    .is_err());
    for color in [ManaColor::W, ManaColor::B] {
        let mut probe = state.clone();
        act(
            &mut probe,
            Action::ActivateManaAbilityChoice(pool_land, color),
        );
        assert_eq!(mana(&probe, P0, color), 1);
    }
}

/// F: an untap step skipped by Stasis does not return Undiscovered
/// Paradise; the next untap step that happens does.
#[test]
fn undiscovered_paradise_stays_through_a_skipped_untap_step() {
    let mut state = islands();
    let paradise = put(&mut state, P0, "Undiscovered Paradise", Zone::Battlefield);
    let stasis = put(&mut state, P0, "Stasis", Zone::Battlefield);
    next(&mut state);
    act(
        &mut state,
        Action::ActivateManaAbilityChoice(paradise, ManaColor::R),
    );
    let turn = state.turn;
    run_until(
        &mut state,
        |s| s.turn > turn && s.active_player == P0 && s.step == Step::Upkeep,
        |_, decision| match decision {
            Decision::ChooseEffectBoolean { .. } => Some(Action::ChooseEffectBoolean(false)),
            _ => None,
        },
    );
    assert_eq!(zone(&state, paradise), Zone::Battlefield, "untap skipped");
    assert!(state.objects.get(paradise).tapped);
    mtg_kernel::event::propose_and_commit(
        &mut state,
        mtg_kernel::event::ProposedEvent::zone_change(stasis, Zone::Graveyard),
    );
    run_until(&mut state, |s| zone(s, paradise) == Zone::Hand, |_, _| None);
    assert!(hand_contains(&state, P0, paradise));
}

/// #1558. Revolt ("if a permanent left the battlefield under your control this
/// turn") counts an Undiscovered Paradise that returned to hand in this turn's
/// untap step, and nothing from the turn before it.
mod revolt_counts_this_turns_untap_step {
    use super::*;
    use mtg_kernel::eternal_cards_v1::permanent_left_battlefield_this_turn;
    use mtg_kernel::event::{propose_and_commit, CommittedEvent, ProposedEvent};
    use mtg_kernel::state::LifeGainTurnV1;

    const SEATS: [PlayerId; 2] = [P0, P1];

    fn reload(state: &GameState) -> GameState {
        serde_json::from_slice(&serde_json::to_vec(state).unwrap()).unwrap()
    }

    /// `player`'s first main phase.
    fn turn_of(player: PlayerId) -> GameState {
        let mut state = islands();
        state.active_player = player;
        state.priority_player = player;
        state
    }

    fn upkeeps(state: &GameState) -> usize {
        state
            .engine
            .event_history
            .iter()
            .filter(|event| matches!(event, CommittedEvent::UpkeepBegan { .. }))
            .count()
    }

    /// Plays on to the next turn's upkeep, which must be `player`'s. A Time
    /// Vault's owner skips the turn it may skip; Stasis is not paid for.
    fn to_upkeep_of(state: &mut GameState, player: PlayerId) {
        let before = upkeeps(state);
        run_until(state, |s| upkeeps(s) > before, |_, _| None);
        assert_eq!(upkeeps(state), before + 1);
        assert_eq!((state.active_player, state.step), (player, Step::Upkeep));
    }

    fn to_end_step_of(state: &mut GameState, player: PlayerId) {
        run_until(
            state,
            |s| s.active_player == player && s.step == Step::End,
            |_, _| None,
        );
    }

    fn leaves(state: &mut GameState, object: ObjectId, to: Zone) {
        propose_and_commit(state, ProposedEvent::zone_change(object, to));
        assert_eq!(zone(state, object), to);
    }

    /// The active player taps an Undiscovered Paradise they control for mana.
    fn tap_paradise(state: &mut GameState, paradise: ObjectId) {
        next(state);
        act(
            state,
            Action::ActivateManaAbilityChoice(paradise, ManaColor::R),
        );
        assert!(state.objects.get(paradise).tapped);
    }

    fn tapped_paradise(state: &mut GameState, player: PlayerId) -> ObjectId {
        assert_eq!(state.active_player, player);
        let paradise = put(state, player, "Undiscovered Paradise", Zone::Battlefield);
        tap_paradise(state, paradise);
        paradise
    }

    /// Whether `caster`'s Fatal Push, cast in this upkeep, destroys a creature
    /// of mana value 3: only with revolt. The game itself and the same game
    /// saved and loaded here must agree. `state` is left as it was.
    fn revolt(state: &GameState, caster: PlayerId) -> bool {
        assert_eq!(state.step, Step::Upkeep);
        let destroys = |mut game: GameState| {
            let creature = put(
                &mut game,
                caster.opponent(),
                "Glaring Fleshraker",
                Zone::Battlefield,
            );
            let push = put(&mut game, caster, "Fatal Push", Zone::Hand);
            if game.active_player != caster {
                act(&mut game, Action::Pass);
            }
            assert!(matches!(
                next(&mut game),
                Decision::CastSpellOrPass { player, .. } if player == caster
            ));
            assert_eq!(game.step, Step::Upkeep);
            pool(&mut game, caster, &[ManaColor::B], 0);
            cast(&mut game, push, &[Target::Object(creature)]);
            settle_with(&mut game, |_, decision| first_answer(decision));
            assert_eq!(zone(&game, push), Zone::Graveyard, "it resolved");
            zone(&game, creature) == Zone::Graveyard
        };
        let live = destroys(state.clone());
        assert_eq!(live, destroys(reload(state)), "live and reloaded differ");
        live
    }

    /// The reported case, up to the turn after it.
    #[test]
    fn fatal_push_after_paradise_returned() {
        for player in SEATS {
            let other = player.opponent();
            let mut state = turn_of(player);
            let paradise = tapped_paradise(&mut state, player);
            to_upkeep_of(&mut state, other);
            assert_eq!(zone(&state, paradise), Zone::Battlefield);
            assert!(!revolt(&state, player), "{player:?}: it hasn't left yet");

            to_upkeep_of(&mut state, player);
            assert!(hand_contains(&state, player, paradise));
            // Without the fix Fatal Push misses this departure.
            assert!(revolt(&state, player), "{player:?}: it left this turn");
            assert!(!revolt(&state, other), "{player:?}: not {other:?}'s");

            to_upkeep_of(&mut state, other);
            for caster in SEATS {
                assert!(!revolt(&state, caster), "{caster:?}: it left last turn");
            }
        }
    }

    /// Pegasus Guardian looks back from its controller's end step, both when
    /// the ability would trigger and when it resolves.
    #[test]
    fn pegasus_guardian_looks_back_to_the_untap_step() {
        for player in SEATS {
            let other = player.opponent();
            let mut state = turn_of(player);
            for seat in SEATS {
                put(&mut state, seat, "Pegasus Guardian", Zone::Battlefield);
            }
            let paradise = tapped_paradise(&mut state, player);
            to_upkeep_of(&mut state, other);
            to_upkeep_of(&mut state, player);
            assert!(hand_contains(&state, player, paradise));
            let tokens = |game: &GameState| {
                [player, other].map(|seat| controls(game, seat, "Pegasus Token").len())
            };
            assert_eq!(tokens(&state), [0, 0], "nothing had left before");
            for mut game in [state.clone(), reload(&state)] {
                to_upkeep_of(&mut game, other);
                // Without the fix there is no token.
                assert_eq!(tokens(&game), [1, 0], "{player:?}");
                to_upkeep_of(&mut game, player);
                to_upkeep_of(&mut game, other);
                assert_eq!(tokens(&game), [1, 0], "{player:?}: once only");
            }
        }
    }

    /// The untap step can wait for a choice after the Paradise has returned
    /// (Winter Orb). A game saved there still knows the land left this turn, and
    /// the turn's beginning is recorded once. With `taken` the opponent controls
    /// the land by then.
    #[test]
    fn a_save_in_the_middle_of_the_untap_step_keeps_the_departure() {
        for player in SEATS {
            let other = player.opponent();
            for taken in [false, true] {
                let what = format!("{player:?}, taken: {taken}");
                let mut state = turn_of(player);
                put(&mut state, other, "Winter Orb", Zone::Battlefield);
                for _ in 0..2 {
                    let island = put(&mut state, player, "Island", Zone::Battlefield);
                    state.objects.get_mut(island).tapped = true;
                }
                let paradise = tapped_paradise(&mut state, player);
                if taken {
                    take_control(&mut state, other, paradise);
                }
                to_upkeep_of(&mut state, other);
                run_until(
                    &mut state,
                    |s| s.active_player == player && s.step == Step::Untap,
                    |_, _| None,
                );
                assert!(hand_contains(&state, player, paradise), "{what}");
                for mut game in [state.clone(), reload(&state)] {
                    to_upkeep_of(&mut game, player);
                    let began = CommittedEvent::LifeGainTurnBeganV1 {
                        turn: game.turn,
                        active_player: player,
                    };
                    let history = game.engine.event_history.iter();
                    assert_eq!(history.filter(|e| **e == began).count(), 1, "{what}");
                    assert_eq!(revolt(&game, player), !taken, "{what}");
                    assert_eq!(revolt(&game, other), taken, "{what}");
                }
            }
        }
    }

    /// A Paradise that wasn't tapped for mana stays, and one that Stasis holds
    /// stays too. That one returns in the next untap step that happens, which is
    /// on time (614.10a), so it counts in that turn.
    #[test]
    fn a_paradise_that_stays_is_no_departure() {
        for player in SEATS {
            let other = player.opponent();
            let mut state = turn_of(player);
            let unused = put(
                &mut state,
                player,
                "Undiscovered Paradise",
                Zone::Battlefield,
            );
            to_upkeep_of(&mut state, other);
            to_upkeep_of(&mut state, player);
            assert_eq!(zone(&state, unused), Zone::Battlefield);
            assert!(!revolt(&state, player), "{player:?}: it wasn't tapped");

            let mut state = turn_of(player);
            let stasis = put(&mut state, player, "Stasis", Zone::Battlefield);
            let paradise = tapped_paradise(&mut state, player);
            to_upkeep_of(&mut state, other);
            to_upkeep_of(&mut state, player);
            assert_eq!(zone(&state, paradise), Zone::Battlefield);
            assert!(!revolt(&state, player), "{player:?}: the step was skipped");

            // Its upkeep cost isn't paid, so Stasis leaves in this turn.
            to_upkeep_of(&mut state, other);
            assert_eq!(zone(&state, stasis), Zone::Graveyard);
            assert!(!revolt(&state, player), "{player:?}: Stasis left last turn");
            to_upkeep_of(&mut state, player);
            assert!(hand_contains(&state, player, paradise));
            assert!(revolt(&state, player), "{player:?}: it left this turn");
        }
    }

    /// A Paradise returned to hand in the previous player's end step looks just
    /// like one returned in the untap step, except for when it left.
    #[test]
    fn a_paradise_returned_in_the_previous_end_step_does_not_count() {
        for player in SEATS {
            let other = player.opponent();
            let mut state = turn_of(other);
            let paradise = put(
                &mut state,
                player,
                "Undiscovered Paradise",
                Zone::Battlefield,
            );
            to_end_step_of(&mut state, other);
            leaves(&mut state, paradise, Zone::Hand);
            to_upkeep_of(&mut state, player);
            assert!(!revolt(&state, player), "{player:?}");
        }
    }

    /// `caster` casts Necromancy in this end step, so it is sacrificed in the
    /// cleanup step, and the creature it returned with it. Stops in that step.
    fn necromancy_leaves_in_cleanup(state: &mut GameState, caster: PlayerId) {
        assert_eq!(state.step, Step::End);
        let creature = put(state, caster, "Gurmag Angler", Zone::Graveyard);
        let necromancy = put(state, caster, "Necromancy", Zone::Hand);
        next(state);
        if state.active_player != caster {
            act(state, Action::Pass);
        }
        pool(state, caster, &[ManaColor::B], 2);
        cast(state, necromancy, &[]);
        settle_with(state, |_, decision| first_answer(decision));
        assert_eq!(zone(state, necromancy), Zone::Battlefield);
        assert_eq!(zone(state, creature), Zone::Battlefield);
        assert_eq!(state.step, Step::End);
        run_until(state, |s| zone(s, creature) == Zone::Graveyard, |_, _| None);
        assert_eq!(zone(state, necromancy), Zone::Graveyard);
        assert_eq!(state.step, Step::Cleanup, "they left in the cleanup step");
    }

    /// The previous turn lasts through its cleanup step: nothing that left
    /// there counts, with or without a Paradise that returns right after it.
    #[test]
    fn departures_in_the_previous_cleanup_step_do_not_count() {
        for player in SEATS {
            let other = player.opponent();
            let mut state = turn_of(other);
            to_end_step_of(&mut state, other);
            necromancy_leaves_in_cleanup(&mut state, player);
            to_upkeep_of(&mut state, player);
            assert!(!revolt(&state, player), "{player:?}: no Paradise");

            let mut state = turn_of(player);
            let paradise = tapped_paradise(&mut state, player);
            to_upkeep_of(&mut state, other);
            to_end_step_of(&mut state, other);
            necromancy_leaves_in_cleanup(&mut state, other);
            to_upkeep_of(&mut state, player);
            assert!(hand_contains(&state, player, paradise));
            assert!(revolt(&state, player), "{player:?}: the Paradise counts");
            assert!(!revolt(&state, other), "{player:?}: Necromancy doesn't");
        }
    }

    /// `player` gains control of the opponent's `land`.
    fn take_control(state: &mut GameState, player: PlayerId, land: ObjectId) {
        state.players[player.opponent().index()]
            .battlefield
            .retain(|&object| object != land);
        state.players[player.index()].battlefield.push(land);
        state.objects.get_mut(land).controller = player;
    }

    /// Revolt asks who controlled the land, not who owns it.
    #[test]
    fn a_stolen_paradise_counts_for_the_player_who_controlled_it() {
        for player in SEATS {
            let owner = player.opponent();
            let mut state = turn_of(player);
            let paradise = put(
                &mut state,
                owner,
                "Undiscovered Paradise",
                Zone::Battlefield,
            );
            take_control(&mut state, player, paradise);
            tap_paradise(&mut state, paradise);
            to_upkeep_of(&mut state, owner);
            assert_eq!(zone(&state, paradise), Zone::Battlefield);
            to_upkeep_of(&mut state, player);
            assert!(hand_contains(&state, owner, paradise));
            assert!(revolt(&state, player), "{player:?} controlled it");
            assert!(!revolt(&state, owner), "{owner:?} only owns it");
        }
    }

    /// `player` exchanges an Undiscovered Paradise for the opponent's creature
    /// with Oko's -5, after `before` used the land. Returns the land.
    fn exchanged_paradise(
        player: PlayerId,
        before: impl Fn(&mut GameState, ObjectId),
    ) -> (GameState, ObjectId) {
        exchanged_paradise_from(turn_of(player), before)
    }

    /// The same from the active player's main phase `state`.
    fn exchanged_paradise_from(
        mut state: GameState,
        before: impl Fn(&mut GameState, ObjectId),
    ) -> (GameState, ObjectId) {
        let player = state.active_player;
        let other = player.opponent();
        let raker = put(&mut state, other, "Glaring Fleshraker", Zone::Battlefield);
        // His +2 in this turn, so that he can use his -5 in the next one.
        let oko = put(&mut state, player, "Oko, Thief of Crowns", Zone::Hand);
        pool(&mut state, player, &[ManaColor::G, ManaColor::U], 1);
        cast(&mut state, oko, &[]);
        settled(&mut state);
        activate(&mut state, oko, 0, &[]);
        settled(&mut state);
        to_upkeep_of(&mut state, other);
        to_upkeep_of(&mut state, player);
        to_main_phase(&mut state);
        let paradise = put(
            &mut state,
            player,
            "Undiscovered Paradise",
            Zone::Battlefield,
        );
        coat(&mut state, player, paradise);
        before(&mut state, paradise);
        let targets = [Target::Object(paradise), Target::Object(raker)];
        activate(&mut state, oko, 2, &targets);
        settled(&mut state);
        assert_eq!(state.objects.get(paradise).controller, other);
        assert_eq!(state.objects.get(raker).controller, player);
        (state, paradise)
    }

    /// `player` makes `object` an artifact with Liquimetal Coating.
    fn coat(state: &mut GameState, player: PlayerId, object: ObjectId) {
        let coating = put(state, player, "Liquimetal Coating", Zone::Battlefield);
        activate(state, coating, 0, &[Target::Object(object)]);
        settled(state);
    }

    /// The opponent taps the land after the exchange. They tapped it, control it
    /// and untap next, so it counts for them.
    #[test]
    fn a_paradise_tapped_after_an_exchange_counts_for_its_new_controller() {
        for player in SEATS {
            let other = player.opponent();
            let (mut state, paradise) = exchanged_paradise(player, |_, _| ());
            to_upkeep_of(&mut state, other);
            to_main_phase(&mut state);
            tap_paradise(&mut state, paradise);
            to_upkeep_of(&mut state, player);
            assert_eq!(zone(&state, paradise), Zone::Battlefield, "{player:?}");
            to_upkeep_of(&mut state, other);
            assert!(hand_contains(&state, player, paradise), "{player:?}");
            assert!(revolt(&state, other), "{other:?} controlled it");
            assert!(!revolt(&state, player), "{player:?} only owns it");
        }
    }

    /// Before the exchange `player` got mana from the land in another way: Urza
    /// tapped it as an artifact, or Blood Moon made it a Mountain. Neither makes
    /// it return. The opponent then uses the land's own ability, so it returns in
    /// their untap step and not in `player`'s, and counts for them.
    #[test]
    fn mana_from_another_ability_does_not_make_a_paradise_return() {
        for player in SEATS {
            let other = player.opponent();
            for moon in [false, true] {
                let what = format!("{player:?}, Blood Moon: {moon}");
                let (mut state, paradise) = exchanged_paradise(player, |state, paradise| {
                    if moon {
                        let moon = put(state, player, "Blood Moon", Zone::Hand);
                        pool(state, player, &[ManaColor::R], 2);
                        cast(state, moon, &[]);
                        settled(state);
                        act(state, Action::ActivateManaAbility(paradise));
                    } else {
                        let urza = "Urza, Lord High Artificer";
                        let urza = put(state, player, urza, Zone::Battlefield);
                        next(state);
                        act(
                            state,
                            Action::ActivateManaAbilityWithCostTarget(urza, ManaColor::U, paradise),
                        );
                    }
                    assert!(state.objects.get(paradise).tapped);
                });
                to_upkeep_of(&mut state, other);
                assert_eq!(zone(&state, paradise), Zone::Battlefield, "{what}");
                to_main_phase(&mut state);
                if moon {
                    let moon = controls(&state, player, "Blood Moon")[0];
                    let disenchant = put(&mut state, other, "Disenchant", Zone::Hand);
                    pool(&mut state, other, &[ManaColor::W], 1);
                    cast(&mut state, disenchant, &[Target::Object(moon)]);
                    settled(&mut state);
                    assert_eq!(zone(&state, moon), Zone::Graveyard);
                }
                tap_paradise(&mut state, paradise);
                for mut game in [state.clone(), reload(&state)] {
                    to_upkeep_of(&mut game, player);
                    assert_eq!(zone(&game, paradise), Zone::Battlefield, "{what}");
                    assert!(!revolt(&game, other), "{what}: nothing left");
                    to_upkeep_of(&mut game, other);
                    assert!(hand_contains(&game, player, paradise), "{what}");
                    assert!(revolt(&game, other), "{what}: they controlled it");
                    assert!(!revolt(&game, player), "{what}");
                }
            }
        }
    }

    /// "Your next untap step" is that of the player who tapped the land, also
    /// when their opponent has it by then (109.5). So it stays through the
    /// opponent's untap step, untaps there like their other permanents, and
    /// gives them no revolt. It returns to its owner in the next one, and revolt
    /// then counts for the opponent, who controlled it.
    #[test]
    fn issue1616_an_exchanged_paradise_returns_in_the_untap_step_of_who_tapped_it() {
        for player in SEATS {
            let other = player.opponent();
            let (state, paradise) = exchanged_paradise(player, tap_paradise);
            for mut game in [state.clone(), reload(&state)] {
                to_upkeep_of(&mut game, other);
                // Without the fix it has left already.
                assert_eq!(zone(&game, paradise), Zone::Battlefield, "{player:?}");
                assert!(!game.objects.get(paradise).tapped);
                for caster in SEATS {
                    assert!(!revolt(&game, caster), "{player:?}: nothing left");
                }

                let mut game = reload(&game);
                to_upkeep_of(&mut game, player);
                assert!(hand_contains(&game, player, paradise), "{player:?}");
                assert!(revolt(&game, other), "{other:?} controlled it");
                assert!(!revolt(&game, player), "{player:?} only owns it");
            }
        }
    }

    /// The returns the game has recorded with the player who is due them.
    fn due(state: &GameState) -> Vec<(ObjectId, PlayerId)> {
        let eternal = state.eternal_v1.as_ref().unwrap();
        let entries = &eternal.p2c.paradise_return_players;
        entries
            .iter()
            .map(|(land, player)| (land.object, *player))
            .collect()
    }

    /// The lands an earlier version recorded without the player.
    fn unnamed(state: &GameState) -> Vec<ObjectId> {
        let eternal = state.eternal_v1.as_ref().unwrap();
        let entries = &eternal.p2c.paradise_returns;
        entries.iter().map(|land| land.object).collect()
    }

    /// `state` as an earlier version saved it: its pending returns name no
    /// player.
    fn as_older_save(state: &GameState) -> GameState {
        let mut json = serde_json::to_value(state).unwrap();
        let p2c = json["eternal_v1"]["p2c"].as_object_mut().unwrap();
        let named = p2c.remove("paradise_return_players").unwrap();
        let lands = named.as_array().unwrap().iter();
        let lands = lands.map(|entry| entry[0].clone()).collect::<Vec<_>>();
        assert!(!lands.is_empty());
        p2c.insert("paradise_returns".into(), lands.into());
        let older: GameState = serde_json::from_value(json).unwrap();
        assert!(due(&older).is_empty());
        older
    }

    /// Both players tap it, one before the exchange and one after. It returns
    /// in the first untap step that is due, and once: the other entry goes with
    /// it. With an extra turn that is the opponent's.
    #[test]
    fn issue1616_a_paradise_both_players_tapped_returns_in_the_first_untap_step_due() {
        for player in SEATS {
            let other = player.opponent();
            for extra in [false, true] {
                let (mut state, paradise) = exchanged_paradise(player, tap_paradise);
                to_upkeep_of(&mut state, other);
                to_main_phase(&mut state);
                tap_paradise(&mut state, paradise);
                assert_eq!(due(&state), [(paradise, player), (paradise, other)]);
                if extra {
                    time_walk(&mut state, other);
                }
                for mut game in [state.clone(), reload(&state)] {
                    let first = if extra { other } else { player };
                    to_upkeep_of(&mut game, first);
                    assert!(hand_contains(&game, player, paradise), "{player:?} {extra}");
                    assert!(revolt(&game, other), "{other:?} controlled it");
                    assert!(!revolt(&game, player), "{player:?} only owns it");
                    assert!(due(&game).is_empty(), "{player:?} {extra}");
                }
            }
        }
    }

    /// The player who tapped the land untaps it and taps it again. It is still
    /// due in their next untap step.
    #[test]
    fn issue1616_tapping_a_paradise_twice_does_not_delay_its_return() {
        for player in SEATS {
            let mut state = turn_of(player);
            let paradise = tapped_paradise(&mut state, player);
            state.objects.get_mut(paradise).tapped = false;
            tap_paradise(&mut state, paradise);
            assert_eq!(due(&state), [(paradise, player)]);
            for mut game in [state.clone(), reload(&state)] {
                to_upkeep_of(&mut game, player.opponent());
                assert_eq!(zone(&game, paradise), Zone::Battlefield);
                to_upkeep_of(&mut game, player);
                assert!(hand_contains(&game, player, paradise), "{player:?}");
                assert!(due(&game).is_empty());
            }
        }
    }

    /// Paying for a spell automatically uses the land's own ability too.
    #[test]
    fn issue1616_an_automatic_payment_makes_a_paradise_return() {
        for player in SEATS {
            let other = player.opponent();
            let mut state = turn_of(player);
            let paradise = put(
                &mut state,
                player,
                "Undiscovered Paradise",
                Zone::Battlefield,
            );
            let bolt = put(&mut state, player, "Lightning Bolt", Zone::Hand);
            cast(&mut state, bolt, &[Target::Player(other)]);
            settled(&mut state);
            assert!(state.objects.get(paradise).tapped);
            assert_eq!(due(&state), [(paradise, player)]);
            take_control(&mut state, other, paradise);
            for mut game in [state.clone(), reload(&state)] {
                to_upkeep_of(&mut game, other);
                assert_eq!(zone(&game, paradise), Zone::Battlefield, "{player:?}");
                to_upkeep_of(&mut game, player);
                assert!(hand_contains(&game, player, paradise), "{player:?}");
                assert!(revolt(&game, other), "{other:?} controlled it");
            }
        }
    }

    /// An older save doesn't say who tapped the land. It plays on as in that
    /// version: the land returns in its controller's next untap step, and
    /// nothing records that it left in this turn.
    #[test]
    fn issue1616_an_older_saves_paradise_returns_as_before() {
        for player in SEATS {
            let other = player.opponent();
            for exchanged in [false, true] {
                let (state, paradise) = if exchanged {
                    exchanged_paradise(player, tap_paradise)
                } else {
                    let mut state = turn_of(player);
                    let paradise = tapped_paradise(&mut state, player);
                    (state, paradise)
                };
                let older = as_older_save(&state);
                assert_eq!(unnamed(&older), [paradise]);
                for mut game in [older.clone(), reload(&older)] {
                    to_upkeep_of(&mut game, other);
                    if !exchanged {
                        assert_eq!(zone(&game, paradise), Zone::Battlefield);
                        to_upkeep_of(&mut game, player);
                    }
                    assert!(hand_contains(&game, player, paradise), "{player:?}");
                    assert!(unnamed(&game).is_empty());
                    for caster in SEATS {
                        assert!(!revolt(&game, caster), "{player:?} {exchanged}");
                    }
                }
            }
        }
    }

    /// A player taps the land of an older save again. The entry that names them
    /// replaces the older one, and the land returns once, for them.
    #[test]
    fn issue1616_a_new_tap_replaces_an_older_saves_entry() {
        for player in SEATS {
            let other = player.opponent();
            let mut state = turn_of(player);
            let paradise = tapped_paradise(&mut state, player);
            let mut older = as_older_save(&state);
            older.objects.get_mut(paradise).tapped = false;

            // The same player taps it, then loses it. The older entry alone would
            // return it in the opponent's untap step.
            let mut state = older.clone();
            tap_paradise(&mut state, paradise);
            assert_eq!(due(&state), [(paradise, player)]);
            assert!(unnamed(&state).is_empty());
            take_control(&mut state, other, paradise);
            for mut game in [state.clone(), reload(&state)] {
                to_upkeep_of(&mut game, other);
                assert_eq!(zone(&game, paradise), Zone::Battlefield, "{player:?}");
                to_upkeep_of(&mut game, player);
                assert!(hand_contains(&game, player, paradise), "{player:?}");
                assert!(revolt(&game, other), "{other:?} controlled it");
                assert!(due(&game).is_empty());
            }

            // The opponent gets it and taps it in the same turn, then loses it
            // again. The older entry alone would return it in `player`'s step.
            let mut state = older;
            take_control(&mut state, other, paradise);
            next(&mut state);
            act(&mut state, Action::Pass);
            tap_paradise(&mut state, paradise);
            assert_eq!(due(&state), [(paradise, other)]);
            assert!(unnamed(&state).is_empty());
            take_control(&mut state, player, paradise);
            for mut game in [state.clone(), reload(&state)] {
                to_upkeep_of(&mut game, other);
                assert!(hand_contains(&game, player, paradise), "{player:?}");
                assert!(revolt(&game, player), "{player:?} controlled it");
                assert!(due(&game).is_empty());
            }
        }
    }

    /// The land leaves before it is due. Both kinds of entry go at once, and
    /// the land that comes back is a new permanent (400.7): it returns only if
    /// it is tapped again.
    #[test]
    fn issue1616_a_paradise_that_left_has_nothing_to_return_from() {
        for player in SEATS {
            let other = player.opponent();
            for older in [false, true] {
                for tapped_again in [false, true] {
                    let mut state = turn_of(player);
                    let paradise = tapped_paradise(&mut state, player);
                    if older {
                        state = as_older_save(&state);
                    }
                    leaves(&mut state, paradise, Zone::Hand);
                    assert!(due(&state).is_empty() && unnamed(&state).is_empty());
                    leaves(&mut state, paradise, Zone::Battlefield);
                    if tapped_again {
                        tap_paradise(&mut state, paradise);
                        assert_eq!(due(&state), [(paradise, player)]);
                    }
                    for mut game in [state.clone(), reload(&state)] {
                        to_upkeep_of(&mut game, other);
                        to_upkeep_of(&mut game, player);
                        assert_eq!(
                            hand_contains(&game, player, paradise),
                            tapped_again,
                            "{player:?}, older save: {older}"
                        );
                    }
                }
            }
        }
    }

    /// Whether `caster`'s Samwise, cast in this upkeep, may return `card`: only
    /// if it went from the battlefield to the graveyard this turn.
    fn samwise_finds(state: &GameState, caster: PlayerId, card: ObjectId) -> bool {
        assert_eq!(state.step, Step::Upkeep);
        let mut game = state.clone();
        let samwise = put(&mut game, caster, "Samwise the Stouthearted", Zone::Hand);
        next(&mut game);
        if game.active_player != caster {
            act(&mut game, Action::Pass);
        }
        pool(&mut game, caster, &[ManaColor::W], 1);
        cast(&mut game, samwise, &[]);
        settle_with(&mut game, |_, decision| match decision {
            Decision::ChooseTargets { legal_targets, .. }
                if legal_targets.contains(&Target::Object(card)) =>
            {
                Action::ChooseTarget(Target::Object(card))
            }
            other => first_answer(other),
        });
        assert_eq!(zone(&game, samwise), Zone::Battlefield);
        hand_contains(&game, caster, card)
    }

    /// Whether `caster` can cast Ravenous Trap for {0} in this upkeep once two
    /// more cards of the opponent went to the graveyard: only if one did before.
    fn trap_needs_two_more(state: &GameState, caster: PlayerId) -> bool {
        assert_eq!(state.step, Step::Upkeep);
        let mut game = state.clone();
        for _ in 0..2 {
            let owner = caster.opponent();
            let card = put(&mut game, owner, "Mishra's Bauble", Zone::Battlefield);
            leaves(&mut game, card, Zone::Graveyard);
        }
        let trap = put(&mut game, caster, "Ravenous Trap", Zone::Hand);
        next(&mut game);
        if game.active_player != caster {
            act(&mut game, Action::Pass);
        }
        castable(&mut game, trap)
    }

    /// `player` casts Wild Growth on `land` in their main phase.
    fn enchants(state: &mut GameState, player: PlayerId, land: ObjectId) -> ObjectId {
        let growth = put(state, player, "Wild Growth", Zone::Hand);
        pool(state, player, &[ManaColor::G], 0);
        cast(state, growth, &[Target::Object(land)]);
        settled(state);
        assert_eq!(zone(state, growth), Zone::Battlefield);
        growth
    }

    /// `player` taps an Undiscovered Paradise with their Wild Growth on it and
    /// exchanges it. The opponent has an Undiscovered Paradise of their own,
    /// which stands before or after it, and has not used that one yet. With
    /// `both_auras` it has a Wild Growth of `player`'s too. It is `player`'s end
    /// step. Returns the exchanged land, the opponent's own and the first Wild
    /// Growth.
    fn two_paradises(
        player: PlayerId,
        own_first: bool,
        both_auras: bool,
    ) -> (GameState, [ObjectId; 3]) {
        let other = player.opponent();
        let add = |state: &mut GameState| {
            put(state, other, "Undiscovered Paradise", Zone::Battlefield);
        };
        let mut start = turn_of(player);
        if own_first {
            add(&mut start);
        }
        let (mut state, exchanged) = exchanged_paradise_from(start, |state, paradise| {
            enchants(state, player, paradise);
            tap_paradise(state, paradise);
        });
        if !own_first {
            add(&mut state);
        }
        let lands = controls(&state, other, "Undiscovered Paradise");
        let own = lands.into_iter().find(|&land| land != exchanged).unwrap();
        assert_eq!(own.0 < exchanged.0, own_first);
        let growth = controls(&state, player, "Wild Growth")[0];
        if both_auras {
            enchants(&mut state, player, own);
        }
        to_end_step_of(&mut state, player);
        (state, [exchanged, own, growth])
    }

    /// The opponent taps `land` in `player`'s end step.
    fn opponent_taps(state: &mut GameState, land: ObjectId) {
        next(state);
        act(state, Action::Pass);
        assert_eq!(state.step, Step::End);
        tap_paradise(state, land);
    }

    /// The opponent's own land returns in their untap step, and the exchanged
    /// one stays with its Aura until the untap step of the player who tapped it.
    /// So nothing `player` controlled has left in the opponent's turn, and the
    /// Aura counts in `player`'s own.
    #[test]
    fn issue1616_one_paradises_return_does_not_count_an_aura_on_another() {
        for player in SEATS {
            let other = player.opponent();
            for own_first in [false, true] {
                let what = format!("{player:?}, own land first: {own_first}");
                let (mut state, lands) = two_paradises(player, own_first, false);
                let [exchanged, own, growth] = lands;
                opponent_taps(&mut state, own);
                for mut game in [state.clone(), reload(&state)] {
                    to_upkeep_of(&mut game, other);
                    assert!(hand_contains(&game, other, own), "{what}");
                    assert!(revolt(&game, other), "{what}");
                    for permanent in [exchanged, growth] {
                        assert_eq!(zone(&game, permanent), Zone::Battlefield, "{what}");
                    }
                    assert!(!revolt(&game, player), "{what}");
                    assert!(!samwise_finds(&game, player, growth), "{what}");
                    assert!(!trap_needs_two_more(&game, other), "{what}");

                    to_upkeep_of(&mut game, player);
                    assert!(hand_contains(&game, player, exchanged), "{what}");
                    assert_eq!(zone(&game, growth), Zone::Graveyard, "{what}");
                    assert!(revolt(&game, other), "{what}: they controlled the land");
                    assert!(revolt(&game, player), "{what}: their Aura left");
                    assert!(samwise_finds(&game, player, growth), "{what}");
                    assert!(trap_needs_two_more(&game, other), "{what}");
                }
            }
        }
    }

    /// The same two lands, but the exchanged one was tapped in an older save, so
    /// it still returns in the opponent's untap step. If their own land returns
    /// in that step too, the game knows that this turn had begun, and counts
    /// everything that left in it: both lands and the Aura on either, in either
    /// order. By itself the older one still leaves no trace of when it left.
    #[test]
    fn issue1616_an_older_saves_return_counts_beside_one_that_is_due() {
        for player in SEATS {
            let other = player.opponent();
            for own_first in [false, true] {
                for tap_own in [false, true] {
                    let what = format!("{player:?}, own first: {own_first}, tapped: {tap_own}");
                    let (state, lands) = two_paradises(player, own_first, true);
                    let [exchanged, own, growth] = lands;
                    let auras = controls(&state, player, "Wild Growth");
                    let on_own = auras.into_iter().find(|&aura| aura != growth).unwrap();
                    let mut state = as_older_save(&state);
                    if tap_own {
                        opponent_taps(&mut state, own);
                    }
                    for mut game in [state.clone(), reload(&state)] {
                        to_upkeep_of(&mut game, other);
                        assert!(hand_contains(&game, player, exchanged), "{what}");
                        assert_eq!(zone(&game, growth), Zone::Graveyard, "{what}");
                        assert_eq!(hand_contains(&game, other, own), tap_own, "{what}");
                        let left = [exchanged, own].map(|land| {
                            game.engine.event_history.iter().position(|event| {
                                matches!(event, CommittedEvent::ZoneChange {
                                    object,
                                    from: Zone::Battlefield,
                                    ..
                                } if *object == land)
                            })
                        });
                        let began = CommittedEvent::LifeGainTurnBeganV1 {
                            turn: game.turn,
                            active_player: other,
                        };
                        let witness = game.engine.event_history.iter().position(|e| *e == began);
                        assert_eq!(witness.is_some(), tap_own, "{what}");
                        if let Some(witness) = witness {
                            assert!(left.iter().flatten().all(|&at| witness < at), "{what}");
                        }
                        for caster in SEATS {
                            assert_eq!(revolt(&game, caster), tap_own, "{what}: {caster:?}");
                        }
                        assert_eq!(zone(&game, on_own) == Zone::Graveyard, tap_own, "{what}");
                        for aura in [growth, on_own] {
                            assert_eq!(samwise_finds(&game, player, aura), tap_own, "{what}");
                        }
                        assert_eq!(trap_needs_two_more(&game, other), tap_own, "{what}");
                    }
                }
            }
        }
    }

    /// `player` has two lands from an older save and taps only one of them
    /// again. The other one keeps its older entry. The opponent then gains
    /// control of the one tapped again. Both return in `player`'s untap step, the
    /// opponent's first, and everything counts there as well.
    #[test]
    fn issue1616_a_new_tap_replaces_only_its_own_lands_older_entry() {
        for player in SEATS {
            let other = player.opponent();
            for older_first in [false, true] {
                let what = format!("{player:?}, older land first: {older_first}");
                let mut state = turn_of(player);
                let mut lands = [(); 2].map(|()| {
                    put(
                        &mut state,
                        player,
                        "Undiscovered Paradise",
                        Zone::Battlefield,
                    )
                });
                if !older_first {
                    lands.reverse();
                }
                let [older, retapped] = lands;
                let auras = lands.map(|land| enchants(&mut state, player, land));
                for land in lands {
                    tap_paradise(&mut state, land);
                }
                let mut state = as_older_save(&state);
                state.objects.get_mut(retapped).tapped = false;
                tap_paradise(&mut state, retapped);
                assert_eq!(due(&state), [(retapped, player)], "{what}");
                assert_eq!(unnamed(&state), [older], "{what}");
                take_control(&mut state, other, retapped);
                for mut game in [state.clone(), reload(&state)] {
                    to_upkeep_of(&mut game, other);
                    for land in lands {
                        assert_eq!(zone(&game, land), Zone::Battlefield, "{what}");
                    }
                    to_upkeep_of(&mut game, player);
                    assert!(due(&game).is_empty() && unnamed(&game).is_empty(), "{what}");
                    for land in lands {
                        assert!(hand_contains(&game, player, land), "{what}");
                    }
                    for caster in SEATS {
                        assert!(revolt(&game, caster), "{what}: {caster:?}");
                    }
                    for aura in auras {
                        assert_eq!(zone(&game, aura), Zone::Graveyard, "{what}");
                        assert!(samwise_finds(&game, player, aura), "{what}");
                    }
                    assert!(trap_needs_two_more(&game, other), "{what}");
                }
            }
        }
    }

    /// Stasis skips the untap step the exchanged land was due in. It waits for
    /// the next one of the player who tapped it, not of its controller.
    #[test]
    fn issue1616_an_exchanged_paradise_waits_for_a_skipped_untap_step() {
        for player in SEATS {
            let other = player.opponent();
            let (mut state, paradise) = exchanged_paradise(player, tap_paradise);
            let stasis = put(&mut state, player, "Stasis", Zone::Battlefield);
            for mut game in [state.clone(), reload(&state)] {
                for active in [other, player, other] {
                    to_upkeep_of(&mut game, active);
                    assert_eq!(zone(&game, paradise), Zone::Battlefield, "{player:?}");
                    assert_eq!(due(&game), [(paradise, player)]);
                }
                // Its upkeep cost wasn't paid.
                assert_eq!(zone(&game, stasis), Zone::Graveyard);
                to_upkeep_of(&mut game, player);
                assert!(hand_contains(&game, player, paradise), "{player:?}");
                assert!(revolt(&game, other), "{other:?} controlled it");
            }
        }
    }

    /// `by` makes `land` an artifact with Liquimetal Coating, and their Vision
    /// Charm phases it out.
    fn phases_out(state: &mut GameState, by: PlayerId, land: ObjectId) {
        coat(state, by, land);
        let charm = put(state, by, "Vision Charm", Zone::Hand);
        pool(state, by, &[ManaColor::U], 0);
        next(state);
        act(state, Action::CastSpell(charm));
        // "Target artifact phases out."
        act(state, Action::ChooseSpellMode(2));
        choose_target(state, Target::Object(land));
        settled(state);
        assert_eq!(zone(state, land), Zone::Command);
    }

    /// The land phases in during the untap step it is due in, before anything
    /// untaps (502.1), so it returns in that same step.
    #[test]
    fn issue1616_a_paradise_that_phases_in_when_it_is_due_returns() {
        for player in SEATS {
            let mut state = turn_of(player);
            let paradise = tapped_paradise(&mut state, player);
            phases_out(&mut state, player, paradise);
            for mut game in [state.clone(), reload(&state)] {
                to_upkeep_of(&mut game, player.opponent());
                assert_eq!(zone(&game, paradise), Zone::Command);
                assert_eq!(due(&game), [(paradise, player)]);
                to_upkeep_of(&mut game, player);
                assert!(hand_contains(&game, player, paradise), "{player:?}");
                assert!(revolt(&game, player), "{player:?}");
            }
        }
    }

    /// Both players tapped it, and it is phased out in the untap step of the
    /// one who is due first. Only that return is gone: it still returns in the
    /// other's, in which it has phased in.
    #[test]
    fn issue1616_a_phased_out_paradise_still_returns_to_the_other_player_due() {
        for player in SEATS {
            let other = player.opponent();
            let (mut state, paradise) = exchanged_paradise(player, tap_paradise);
            to_upkeep_of(&mut state, other);
            to_main_phase(&mut state);
            tap_paradise(&mut state, paradise);
            phases_out(&mut state, other, paradise);
            for mut game in [state.clone(), reload(&state)] {
                to_upkeep_of(&mut game, player);
                assert_eq!(zone(&game, paradise), Zone::Command, "{player:?}");
                assert_eq!(due(&game), [(paradise, other)]);
                assert!(!revolt(&game, other), "{player:?}: nothing left");
                to_upkeep_of(&mut game, other);
                assert!(hand_contains(&game, player, paradise), "{player:?}");
                assert!(revolt(&game, other), "{other:?} controlled it");
            }
        }
    }

    /// The opponent gives the land back in their own turn. It stayed through
    /// their untap step, and returns in the next one of the player who tapped it.
    #[test]
    fn issue1616_a_paradise_given_back_still_returns_to_who_tapped_it() {
        for player in SEATS {
            let other = player.opponent();
            let (mut state, paradise) = exchanged_paradise(player, tap_paradise);
            to_upkeep_of(&mut state, other);
            // Without the fix it has left already.
            assert_eq!(zone(&state, paradise), Zone::Battlefield, "{player:?}");
            to_main_phase(&mut state);
            take_control(&mut state, player, paradise);
            for mut game in [state.clone(), reload(&state)] {
                to_upkeep_of(&mut game, player);
                assert!(hand_contains(&game, player, paradise), "{player:?}");
                assert!(revolt(&game, player), "{player:?} controlled it again");
                assert!(!revolt(&game, other), "{player:?}");
            }
        }
    }

    /// An extra turn comes after the exchange. If it is of the player who tapped
    /// the land, it returns in it. If it is the opponent's, it stays for both of
    /// their turns.
    #[test]
    fn issue1616_an_extra_turn_after_the_exchange_counts_for_whose_it_is() {
        for player in SEATS {
            let other = player.opponent();
            for extra in SEATS {
                let (mut state, paradise) = exchanged_paradise(player, tap_paradise);
                if extra == player {
                    time_walk(&mut state, player);
                } else {
                    to_upkeep_of(&mut state, other);
                    to_main_phase(&mut state);
                    time_walk(&mut state, other);
                    to_upkeep_of(&mut state, other);
                    assert_eq!(zone(&state, paradise), Zone::Battlefield, "{player:?}");
                }
                for mut game in [state.clone(), reload(&state)] {
                    to_upkeep_of(&mut game, player);
                    assert!(hand_contains(&game, player, paradise), "{player:?}");
                    assert!(revolt(&game, other), "{other:?} controlled it");
                    assert!(!revolt(&game, player), "{player:?} only owns it");
                }
            }
        }
    }

    /// `player` taps the land. The opponent gains control of it and phases it
    /// out, so it isn't there in `player`'s next untap step. That was the step
    /// it was due in, so it stays for good.
    #[test]
    fn issue1616_a_paradise_phased_out_in_the_untap_step_it_was_due_in_stays() {
        for player in SEATS {
            let other = player.opponent();
            let mut state = turn_of(player);
            let paradise = tapped_paradise(&mut state, player);
            to_upkeep_of(&mut state, other);
            to_main_phase(&mut state);
            take_control(&mut state, other, paradise);
            phases_out(&mut state, other, paradise);
            for mut game in [state.clone(), reload(&state)] {
                to_upkeep_of(&mut game, player);
                assert_eq!(zone(&game, paradise), Zone::Command, "{player:?}");
                for active in [other, player, other] {
                    to_upkeep_of(&mut game, active);
                    // Without the fix it leaves in the first of these turns.
                    assert_eq!(zone(&game, paradise), Zone::Battlefield, "{player:?}");
                }
            }
        }
    }

    /// An extra turn is a turn of its own, though the active player and the
    /// round stay the same.
    #[test]
    fn an_extra_turn_counts_only_its_own_untap_step() {
        for player in SEATS {
            for with_paradise in [false, true] {
                let mut state = turn_of(player);
                let bauble = put(&mut state, player, "Mishra's Bauble", Zone::Battlefield);
                let walk = put(&mut state, player, "Time Walk", Zone::Hand);
                pool(&mut state, player, &[ManaColor::U], 1);
                cast(&mut state, walk, &[]);
                settled(&mut state);
                let paradise = with_paradise.then(|| tapped_paradise(&mut state, player));
                leaves(&mut state, bauble, Zone::Graveyard);
                to_upkeep_of(&mut state, player);
                if let Some(paradise) = paradise {
                    assert!(hand_contains(&state, player, paradise));
                }
                assert_eq!(revolt(&state, player), with_paradise, "{player:?}");
                assert!(!revolt(&state, player.opponent()), "{player:?}");

                to_upkeep_of(&mut state, player.opponent());
                for caster in SEATS {
                    assert!(!revolt(&state, caster), "{caster:?}: last turn");
                }
            }
        }
    }

    /// The other player skips their turn (Time Vault), so `player` has two
    /// turns in a row. The first one's departures still don't count.
    #[test]
    fn after_a_skipped_turn_only_the_new_untap_step_counts() {
        for player in SEATS {
            let other = player.opponent();
            for with_paradise in [false, true] {
                let mut state = turn_of(player);
                let vault = put(&mut state, other, "Time Vault", Zone::Battlefield);
                state.objects.get_mut(vault).tapped = true;
                let bauble = put(&mut state, player, "Mishra's Bauble", Zone::Battlefield);
                let paradise = with_paradise.then(|| tapped_paradise(&mut state, player));
                leaves(&mut state, bauble, Zone::Graveyard);
                to_upkeep_of(&mut state, player);
                assert!(!state.objects.get(vault).tapped, "the skip untapped it");
                if let Some(paradise) = paradise {
                    assert!(hand_contains(&state, player, paradise));
                }
                assert_eq!(revolt(&state, player), with_paradise, "{player:?}");
                assert!(!revolt(&state, other), "{player:?}");
            }
        }
    }

    /// The first-life-gain ledger, which a game has only if one of its cards
    /// needs it. It records every turn's beginning late in the untap step.
    fn start_ledger(state: &mut GameState) {
        let (turn, active_player) = (state.turn, state.active_player);
        let history_index = state.engine.event_history.len();
        let began = CommittedEvent::LifeGainTurnBeganV1 {
            turn,
            active_player,
        };
        assert!(state.engine.event_history.push(began).is_ok());
        state.life_gain_turn_v1 = Some(LifeGainTurnV1 {
            turn,
            active_player,
            history_index,
            captures: Vec::new(),
        });
    }

    /// `player`'s second upkeep after two Paradises they tapped have returned.
    fn after_two_returns(player: PlayerId, ledger: bool) -> (GameState, [ObjectId; 2]) {
        let mut state = turn_of(player);
        if ledger {
            start_ledger(&mut state);
        }
        let paradises = [(); 2].map(|()| tapped_paradise(&mut state, player));
        to_upkeep_of(&mut state, player.opponent());
        to_upkeep_of(&mut state, player);
        for paradise in paradises {
            assert!(hand_contains(&state, player, paradise));
        }
        assert_eq!(state.life_gain_turn_v1.is_some(), ledger);
        (state, paradises)
    }

    /// One witness that the turn has begun stands directly before the first
    /// land that returns. The ledger's record comes after both and is the one the
    /// ledger reads.
    #[test]
    fn two_paradises_count_with_and_without_the_life_gain_ledger() {
        for player in SEATS {
            for ledger in [false, true] {
                let (state, paradises) = after_two_returns(player, ledger);
                let what = format!("{player:?}, ledger: {ledger}");
                assert!(revolt(&state, player), "{what}");
                assert!(!revolt(&state, player.opponent()), "{what}");

                let began = CommittedEvent::LifeGainTurnBeganV1 {
                    turn: state.turn,
                    active_player: player,
                };
                let history = state.engine.event_history.to_vec();
                let left = |paradise: ObjectId| {
                    let returned = |event: &CommittedEvent| {
                        matches!(event, CommittedEvent::ZoneChange {
                            object,
                            from: Zone::Battlefield,
                            to: Zone::Hand,
                            ..
                        } if *object == paradise)
                    };
                    history.iter().position(returned).unwrap()
                };
                let first = paradises.map(left).into_iter().min().unwrap();
                let mut expected = vec![first - 1];
                if let Some(ledger) = &state.life_gain_turn_v1 {
                    assert!(expected.iter().all(|&at| at < ledger.history_index));
                    expected.push(ledger.history_index);
                }
                expected.sort_unstable();
                let found = history
                    .iter()
                    .enumerate()
                    .filter_map(|(at, event)| (*event == began).then_some(at))
                    .collect::<Vec<_>>();
                assert_eq!(found, expected, "{what}");
            }
        }
    }

    /// `state` as a program without the witness saved it.
    fn without_witnesses(state: &GameState) -> GameState {
        let mut json = serde_json::to_value(state).unwrap();
        let events = json["engine"]["event_history"].as_array_mut().unwrap();
        let mut removed = Vec::new();
        for at in (1..events.len()).rev() {
            let returned = &events[at]["ZoneChange"];
            if returned["from"] == "Battlefield"
                && returned["to"] == "Hand"
                && events[at - 1].get("LifeGainTurnBeganV1").is_some()
            {
                events.remove(at - 1);
                removed.push(at - 1);
            }
        }
        assert_eq!(removed.len(), 1);
        let mut older: GameState = serde_json::from_value(json).unwrap();
        if let Some(ledger) = older.life_gain_turn_v1.as_mut() {
            assert!(removed.iter().all(|&at| at < ledger.history_index));
            ledger.history_index -= removed.len();
        }
        older
    }

    /// An older save can't tell when the lands left, so they don't count, also
    /// not because of the ledger's later record. What leaves after that does.
    #[test]
    fn an_older_save_counts_only_later_departures() {
        for player in SEATS {
            for ledger in [false, true] {
                let what = format!("{player:?}, ledger: {ledger}");
                let (state, _) = after_two_returns(player, ledger);
                let mut older = without_witnesses(&state);
                assert!(!revolt(&older, player), "{what}");
                let bauble = put(&mut older, player, "Mishra's Bauble", Zone::Battlefield);
                leaves(&mut older, bauble, Zone::Graveyard);
                assert!(revolt(&older, player), "{what}: the Bauble");
                assert!(!revolt(&older, player.opponent()), "{what}");
            }
        }
    }

    /// `player` casts Time Walk in this main phase.
    fn time_walk(state: &mut GameState, player: PlayerId) {
        let walk = put(state, player, "Time Walk", Zone::Hand);
        pool(state, player, &[ManaColor::U], 1);
        cast(state, walk, &[]);
        settled(state);
    }

    fn to_main_phase(state: &mut GameState) {
        run_until(state, |s| s.step == Step::Main1, |_, _| None);
    }

    /// Scheduling the game's first extra turn changes how turns are counted. A
    /// land that returned earlier in the same turn still counts.
    #[test]
    fn a_departure_still_counts_after_an_extra_turn_is_scheduled() {
        for player in SEATS {
            let (mut state, _) = after_two_returns(player, false);
            to_main_phase(&mut state);
            time_walk(&mut state, player);
            assert!(state.extra_turn_v1.is_some());
            for game in [&state, &reload(&state)] {
                let counts = SEATS.map(|seat| permanent_left_battlefield_this_turn(game, seat));
                assert_eq!(counts, SEATS.map(|seat| seat == player));
            }
        }
    }

    /// Three turns of `player` in a row: a regular one, an extra one, and the
    /// one after the turn that the other player skips.
    #[test]
    fn an_extra_turn_and_then_a_skipped_one_leave_only_the_new_untap_step() {
        for player in SEATS {
            let other = player.opponent();
            for with_paradise in [false, true] {
                let mut state = turn_of(player);
                let vault = put(&mut state, other, "Time Vault", Zone::Battlefield);
                state.objects.get_mut(vault).tapped = true;
                time_walk(&mut state, player);
                to_upkeep_of(&mut state, player);
                assert!(state.objects.get(vault).tapped, "nothing skipped yet");
                to_main_phase(&mut state);
                let bauble = put(&mut state, player, "Mishra's Bauble", Zone::Battlefield);
                let paradise = with_paradise.then(|| tapped_paradise(&mut state, player));
                leaves(&mut state, bauble, Zone::Graveyard);
                to_upkeep_of(&mut state, player);
                assert!(!state.objects.get(vault).tapped, "the skip untapped it");
                if let Some(paradise) = paradise {
                    assert!(hand_contains(&state, player, paradise));
                }
                assert_eq!(revolt(&state, player), with_paradise, "{player:?}");
                assert!(!revolt(&state, other), "{player:?}");
            }
        }
    }

    /// Wild Growth fell off `player`'s Undiscovered Paradise as it returned, and
    /// it is their upkeep. One more card of theirs went from the battlefield to
    /// the graveyard before that, in the opponent's end step. Returns Wild
    /// Growth and that card.
    fn wild_growth_fell_off(player: PlayerId) -> (GameState, ObjectId, ObjectId) {
        let mut state = turn_of(player);
        let old = put(&mut state, player, "Mishra's Bauble", Zone::Battlefield);
        let paradise = put(
            &mut state,
            player,
            "Undiscovered Paradise",
            Zone::Battlefield,
        );
        let growth = enchants(&mut state, player, paradise);
        tap_paradise(&mut state, paradise);
        to_end_step_of(&mut state, player.opponent());
        leaves(&mut state, old, Zone::Graveyard);
        to_upkeep_of(&mut state, player);
        assert!(hand_contains(&state, player, paradise));
        assert_eq!(zone(&state, growth), Zone::Graveyard);
        (state, growth, old)
    }

    /// Samwise returns a permanent card that went from the battlefield to the
    /// graveyard this turn (#1617).
    #[test]
    fn samwise_returns_an_aura_that_fell_off_in_the_untap_step() {
        for player in SEATS {
            let (mut state, growth, old) = wild_growth_fell_off(player);
            // Whether Samwise, cast in this turn's main phase, gets it back.
            let returned = |game: &GameState| {
                let mut game = game.clone();
                to_main_phase(&mut game);
                let samwise = put(&mut game, player, "Samwise the Stouthearted", Zone::Hand);
                pool(&mut game, player, &[ManaColor::W], 1);
                cast(&mut game, samwise, &[]);
                settle_with(&mut game, |_, decision| match decision {
                    Decision::ChooseTargets { legal_targets, .. }
                        if legal_targets.contains(&Target::Object(growth)) =>
                    {
                        assert!(!legal_targets.contains(&Target::Object(old)), "last turn");
                        Action::ChooseTarget(Target::Object(growth))
                    }
                    other => first_answer(other),
                });
                assert_eq!(zone(&game, samwise), Zone::Battlefield);
                assert_eq!(zone(&game, old), Zone::Graveyard);
                hand_contains(&game, player, growth)
            };
            // Without the fix Wild Growth isn't offered.
            assert!(returned(&state), "{player:?}");
            assert!(returned(&reload(&state)), "{player:?}: reloaded");
            to_upkeep_of(&mut state, player.opponent());
            for game in [&state, &reload(&state)] {
                assert!(
                    !samwise_finds(game, player, growth),
                    "{player:?}: last turn"
                );
            }
        }
    }

    /// Ravenous Trap costs {0} if three cards went to an opponent's graveyard
    /// this turn, from anywhere (#1617).
    #[test]
    fn ravenous_trap_counts_an_aura_that_fell_off_in_the_untap_step() {
        for player in SEATS {
            let other = player.opponent();
            let (mut state, _, _) = wild_growth_fell_off(player);
            // Whether `other` can cast it once `more` further cards went there.
            let free = |game: &GameState, more: usize| {
                let mut game = game.clone();
                for _ in 0..more {
                    let card = put(&mut game, player, "Mishra's Bauble", Zone::Battlefield);
                    leaves(&mut game, card, Zone::Graveyard);
                }
                let trap = put(&mut game, other, "Ravenous Trap", Zone::Hand);
                if game.active_player != other {
                    act(&mut game, Action::Pass);
                }
                castable(&mut game, trap)
            };
            for game in [&state, &reload(&state)] {
                // Without the fix it isn't.
                assert!(free(game, 2), "{player:?}: Wild Growth is the third");
                assert!(!free(game, 1), "{player:?}: one went there last turn");
            }
            to_upkeep_of(&mut state, other);
            for game in [&state, &reload(&state)] {
                assert!(!free(game, 2), "{player:?}: Wild Growth was last turn");
                assert!(free(game, 3), "{player:?}");
            }
        }
    }
}
