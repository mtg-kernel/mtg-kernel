//! Eternal wave E7b: native rules tests for the cards that complete Vintage
//! Dredge, Counter-Vine, Blue Tempo, Lurrus DRS, Doomsday and RUG Control,
//! and the artifact cards of Stiflenought, Sphere Shops and Sultai Psychic
//! Frog.
#![cfg(feature = "eternal-fixtures")]

use mtg_kernel::card_def::{
    card_id_by_name, AltCostCondition, CardCapability, CardDef, CardType, Keywords, Subtype,
    Supertype, CARD_DEFS,
};
use mtg_kernel::cast_identity_v1::PublicIdentityV1;
use mtg_kernel::effect::{EffectTargetSelectionPurpose, PendingEffectChoice};
use mtg_kernel::engine::{self, Action, CastMode, Decision, OptionalCostChoice};
use mtg_kernel::event::{self, CommittedEvent, ProposedEvent};
use mtg_kernel::ids::{ObjectId, PlayerId, StackItemId};
use mtg_kernel::mana::ManaColor;
use mtg_kernel::state::{
    GameObject, GameState, ObjectStateV4, StackItemKind, StackTargetContractV4, Step, Target, Zone,
};

const P0: PlayerId = PlayerId::P0;
const P1: PlayerId = PlayerId::P1;

const E7B_CARDS: [&str; 45] = [
    "Abrupt Decay",
    "Assassin's Trophy",
    "Avatar of Burgeoning Echoes",
    "Basking Rootwalla",
    "Bayou",
    "Bazaar of Baghdad",
    "Blazing Rootwalla",
    "Carnivorous Cultivator",
    "Chain of Vapor",
    "Collector Ouphe",
    "Commandeer",
    "Creeping Chill",
    "Crucible of Worlds",
    "Dack Fayden",
    "Deathrite Shaman",
    "Demonic Consultation",
    "Golgari Grave-Troll",
    "Golgari Thug",
    "Golos, Tireless Pilgrim",
    "Grief",
    "Hollow One",
    "Ichorid",
    "Karn, Argent Defender",
    "Kishla Skimmer",
    "Lodestone Golem",
    "Master of Death",
    "Mindbreak Trap",
    "Minsc & Boo, Timeless Heroes",
    "Narcomoeba",
    "Noxious Revival",
    "Phyrexian Revoker",
    "Prized Amalgam",
    "Ragavan, Nimble Pilferer",
    "Serum Powder",
    "Shambling Shell",
    "Silversmote Ghoul",
    "Squee, Goblin Nabob",
    "Stinkweed Imp",
    "Stonecoil Serpent",
    "Subtlety",
    "Thorn of Amethyst",
    "Torpor Orb",
    "Uro, Titan of Nature's Wrath",
    "Vengevine",
    "Wrenn and Six",
];

fn def(name: &str) -> &'static CardDef {
    &CARD_DEFS[id(name) as usize]
}

fn id(name: &str) -> u16 {
    card_id_by_name(name).unwrap_or_else(|| panic!("{name}"))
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
        0x4537_4221_0001,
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

fn loyalty(state: &GameState, planeswalker: ObjectId) -> Option<u32> {
    mtg_kernel::planeswalker_v1::loyalty(state, planeswalker)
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

/// `settled`, but a player whose cards are milled together may be asked for
/// their graveyard order and keeps the order offered. Any other choice
/// panics.
fn settled_ordering_mills(state: &mut GameState) {
    while let Some(decision) = settle(state) {
        let choice = state
            .engine
            .pending_effect
            .as_ref()
            .and_then(|pending| pending.choice.as_ref());
        let (
            Decision::ChooseEffectTargets { legal_targets, .. },
            Some(PendingEffectChoice::SelectTargets {
                purpose: EffectTargetSelectionPurpose::OrderMilledIntoGraveyard,
                ..
            }),
        ) = (&decision, choice)
        else {
            panic!("unexpected choice: {decision:?}");
        };
        act(state, Action::ChooseEffectTarget(legal_targets[0]));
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

fn settle_first(state: &mut GameState) {
    settle_with(state, |_, decision| first_answer(decision));
}

/// Settles, answering effect options with `option` and choosing `object`
/// whenever a selection or target offers it; otherwise the first answer.
fn settle_picking(state: &mut GameState, option: u16, object: Option<ObjectId>) {
    settle_with(state, |_, decision| match decision {
        Decision::ChooseEffectOption { .. } => Action::ChooseEffectOption(option),
        Decision::ChooseTargets { legal_targets, .. }
            if object.is_some_and(|object| legal_targets.contains(&Target::Object(object))) =>
        {
            Action::ChooseTarget(Target::Object(object.unwrap()))
        }
        Decision::ChooseEffectTargets {
            legal_targets,
            selected_count: 0,
            ..
        } if object.is_some_and(|object| legal_targets.contains(&Target::Object(object))) => {
            Action::ChooseEffectTarget(Target::Object(object.unwrap()))
        }
        other => first_answer(other),
    });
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
            Decision::ChooseCombatDamageRange { .. } => {
                Action::ChooseCombatDamageRange { upper_half: true }
            }
            Decision::ChooseAttackTarget {
                player, candidates, ..
            } => Action::ChooseAttackTarget(
                if candidates.contains(&Target::Player(player.opponent())) {
                    Target::Player(player.opponent())
                } else {
                    candidates[0]
                },
            ),
            other => first_answer(other),
        };
        act(state, action);
    }
    panic!("condition never held");
}

/// Plays on to the active player's end step, after its beginning-of-end-step
/// triggers resolved.
fn end_step(state: &mut GameState) {
    pass_until(state, |state| {
        state.step == Step::End
            && state.stack.is_empty()
            && state.engine.pending_triggers.is_empty()
    });
}

/// Plays on with first answers until `stop` holds.
fn pass_until(state: &mut GameState, stop: impl Fn(&GameState) -> bool) {
    run_until(state, stop, |_, _| None);
}

/// P0 attacks with `attackers` in this turn's combat, then the game plays
/// on to P0's second main phase with an empty stack.
fn attack_with(
    state: &mut GameState,
    attackers: Vec<ObjectId>,
    answer: impl FnMut(&GameState, &Decision) -> Option<Action>,
) {
    pass_until(state, |state| state.step == Step::DeclareAttackers);
    act(state, Action::DeclareAttackers(attackers));
    run_until(
        state,
        |state| {
            state.step == Step::Main2
                && state.stack.is_empty()
                && state.engine.pending_triggers.is_empty()
                && state.engine.pending_effect.is_none()
        },
        answer,
    );
}

/// The game plays on to `player`'s next first main phase.
fn to_main(state: &mut GameState, player: PlayerId) {
    pass_until(state, |state| state.active_player != player);
    pass_until(state, |state| {
        state.active_player == player
            && state.step == Step::Main1
            && state.stack.is_empty()
            && state.engine.pending_triggers.is_empty()
    });
}

/// P1 becomes the active player in its first main phase, holding priority.
fn opponents_main_phase(state: &mut GameState) {
    state.active_player = P1;
    state.priority_player = P1;
    state.step = Step::Main1;
}

fn hand_contains(state: &GameState, player: PlayerId, object: ObjectId) -> bool {
    state.players[player.index()].hand.contains(&object)
}

fn mana(state: &GameState, player: PlayerId, color: ManaColor) -> u8 {
    state.players[player.index()].mana_pool[color.pool_index()]
}

// ---- Characteristics -----------------------------------------------------------

#[test]
fn e7b_cards_are_full_with_their_printed_characteristics() {
    for name in E7B_CARDS {
        assert_eq!(def(name).capability, CardCapability::Full, "{name}");
        assert!(!def(name).is_token, "{name}");
    }
    let boo = def("Boo Token");
    assert!(boo.is_token && boo.capability == CardCapability::Full);
    assert_eq!(boo.object_name, "Boo");
    assert_eq!(boo.subtypes, &[Subtype::Hamster]);
    assert!(boo.supertypes.contains(&Supertype::Legendary));
    assert!(boo.keywords.has(Keywords::TRAMPLE) && boo.keywords.has(Keywords::HASTE));
    let jace = def("Jace Token");
    assert!(jace.is_token && jace.capability == CardCapability::Full);
    assert_eq!(jace.object_name, "Jace");
    assert_eq!(jace.types, &[CardType::Planeswalker]);
    assert_eq!(jace.starting_loyalty, Some(0));
    assert_eq!(jace.activated_abilities.len(), 2);
    // Carnivorous Cultivator's prepare spell: a card in no deck.
    let enroot = def("Enroot");
    assert!(!enroot.is_token && enroot.capability == CardCapability::Full);
    assert_eq!(enroot.types, &[CardType::Sorcery]);

    for (name, loyalty) in [
        ("Dack Fayden", 3),
        ("Wrenn and Six", 3),
        ("Minsc & Boo, Timeless Heroes", 3),
    ] {
        assert_eq!(def(name).starting_loyalty, Some(loyalty), "{name}");
    }
    assert!(Subtype::Incarnation.is_creature_type());
    assert!(Subtype::Snake.is_creature_type());
    assert!(Subtype::Hamster.is_creature_type());
    assert!(!Subtype::Trap.is_creature_type());
    assert!(!Subtype::Dack.is_creature_type());
    assert_eq!(def("Bayou").subtypes, &[Subtype::Swamp, Subtype::Forest]);
    assert!(def("Abrupt Decay").spell_cannot_be_countered);
    assert!(def("Grief").keywords.has(Keywords::MENACE));
    for name in ["Ichorid", "Vengevine"] {
        assert!(def(name).keywords.has(Keywords::HASTE), "{name}");
    }
    for name in ["Kishla Skimmer", "Narcomoeba", "Stinkweed Imp", "Subtlety"] {
        assert!(def(name).keywords.has(Keywords::FLYING), "{name}");
    }
    assert!(def("Subtlety").keywords.has(Keywords::FLASH));
    let serpent = def("Stonecoil Serpent");
    assert!(serpent.keywords.has(Keywords::REACH) && serpent.keywords.has(Keywords::TRAMPLE));
    for name in ["Basking Rootwalla", "Blazing Rootwalla"] {
        let cost = def(name).madness_cost.expect("madness");
        assert_eq!((cost.generic, cost.pips.len()), (0, 0), "{name}");
    }
    assert!(def("Uro, Titan of Nature's Wrath").escape.is_some());
    assert_eq!(
        def("Mindbreak Trap").alt_cost.map(|alt| alt.condition),
        Some(AltCostCondition::OpponentCastThreeSpellsThisTurnV1)
    );
    assert_eq!(
        def("Ragavan, Nimble Pilferer")
            .alt_cost
            .map(|alt| alt.condition),
        Some(AltCostCondition::DashV1)
    );
    for name in ["Grief", "Subtlety", "Commandeer"] {
        assert_eq!(
            def(name).alt_cost.map(|alt| alt.condition),
            Some(AltCostCondition::Always),
            "{name}"
        );
    }
    assert!(def("Hollow One").generic_cost_reduction.is_some());
}

// ---- Lands and mana ---------------------------------------------------------------

#[test]
fn bayou_taps_for_black_or_green() {
    let mut state = islands();
    let bayou = put(&mut state, P0, "Bayou", Zone::Battlefield);
    let choices = def("Bayou").mana_ability_choices;
    assert!(choices.contains(&ManaColor::B) && choices.contains(&ManaColor::G));
    assert!(engine::has_effective_subtype(&state, bayou, Subtype::Swamp));
    assert!(engine::has_effective_subtype(
        &state,
        bayou,
        Subtype::Forest
    ));
}

#[test]
fn serum_powder_taps_for_colorless() {
    let mut state = islands();
    let powder = put(&mut state, P0, "Serum Powder", Zone::Battlefield);
    next(&mut state);
    act(&mut state, Action::ActivateManaAbility(powder));
    assert_eq!(mana(&state, P0, ManaColor::C), 1);
}

#[test]
fn serum_powder_exiles_the_hand_and_draws_that_many_before_the_mulligan_choice() {
    let powders = vec![id("Serum Powder"); 40];
    let islands = vec![id("Island"); 40];
    let mut state =
        mtg_kernel::rl::build_deck_pair_state_with_starting_player_v1(7, &powders, &islands, P0)
            .unwrap();
    mtg_kernel::london_mulligan_v1::enable_london_mulligans_v1(&mut state).unwrap();
    let first_hand = state.players[0].hand.clone();
    match engine::advance_until_decision(&mut state) {
        Decision::ChooseEffectOption {
            player,
            source,
            option_count,
        } => {
            assert_eq!((player, option_count), (P0, 2));
            assert!(first_hand.contains(&source));
        }
        other => panic!("{other:?}"),
    }
    act(&mut state, Action::ChooseEffectOption(1));
    assert_eq!(state.exile.len(), 7);
    assert!(first_hand
        .iter()
        .all(|card| zone(&state, *card) == Zone::Exile));
    assert_eq!(state.players[0].hand.len(), 7);
    assert_eq!(state.players[0].library.len(), 26);
    // The new hand is offered again; declining leaves the mulligan choice.
    assert!(matches!(
        engine::advance_until_decision(&mut state),
        Decision::ChooseEffectOption { player: P0, .. }
    ));
    act(&mut state, Action::ChooseEffectOption(0));
    assert_eq!(
        engine::advance_until_decision(&mut state),
        Decision::ChooseLondonMulligan {
            player: P0,
            mulligan_count: 0,
        }
    );
    act(&mut state, Action::ChooseLondonMulligan { mulligan: false });
    assert_eq!(
        engine::advance_until_decision(&mut state),
        Decision::ChooseLondonMulligan {
            player: P1,
            mulligan_count: 0,
        }
    );
    act(&mut state, Action::ChooseLondonMulligan { mulligan: false });
    engine::advance_until_decision(&mut state);
    assert!(state
        .london_mulligans_v1
        .as_ref()
        .is_some_and(|pregame| pregame.is_complete()));
    assert_eq!(state.players[0].hand.len(), 7);
}

// ---- Dredge -----------------------------------------------------------------------

#[test]
fn bazaar_of_baghdad_draws_two_then_discards_three() {
    let mut state = islands();
    let bazaar = put(&mut state, P0, "Bazaar of Baghdad", Zone::Battlefield);
    for _ in 0..3 {
        put(&mut state, P0, "Mountain", Zone::Hand);
    }
    activate(&mut state, bazaar, 0, &[]);
    settle_first(&mut state);
    assert!(state.objects.get(bazaar).tapped);
    assert_eq!(state.players[0].hand.len(), 2, "3 + 2 - 3");
    assert_eq!(state.players[0].graveyard.len(), 3);
}

#[test]
fn dredge_replaces_a_draw_with_a_mill_and_returns_the_card() {
    let mut state = islands();
    let bazaar = put(&mut state, P0, "Bazaar of Baghdad", Zone::Battlefield);
    let thug = put(&mut state, P0, "Golgari Thug", Zone::Graveyard);
    let library = state.players[0].library.len();
    activate(&mut state, bazaar, 0, &[]);
    let mut dredged = 0;
    settle_with(&mut state, |_, decision| match decision {
        // Dredge the first draw, draw the second.
        Decision::ChooseEffectTargets {
            legal_targets,
            can_finish: true,
            ..
        } if legal_targets.contains(&Target::Object(thug)) && dredged == 0 => {
            dredged += 1;
            Action::ChooseEffectTarget(Target::Object(thug))
        }
        Decision::ChooseEffectTargets {
            legal_targets,
            selected_count: 0,
            ..
        } if legal_targets.contains(&Target::Object(thug)) => Action::FinishEffectSelection,
        Decision::ChooseEffectTargets {
            selected_count: 1, ..
        } => Action::FinishEffectSelection,
        other => first_answer(other),
    });
    assert_eq!(dredged, 1);
    // Four milled, one drawn; the Thug, the drawn card and the milled cards
    // then fed the discard of three.
    assert_eq!(state.players[0].library.len(), library - 4 - 1);
    assert_eq!(
        state.players[0].hand.len() + state.players[0].graveyard.len(),
        4 + 1 + 1
    );
    assert_eq!(state.players[0].hand.len(), 0, "two cards, discard three");
}

#[test]
fn dredge_needs_as_many_library_cards_as_its_number() {
    let mut state = game(&["Island"; 3]);
    let bazaar = put(&mut state, P0, "Bazaar of Baghdad", Zone::Battlefield);
    put(&mut state, P0, "Golgari Thug", Zone::Graveyard);
    activate(&mut state, bazaar, 0, &[]);
    settle_with(&mut state, |_, decision| match decision {
        Decision::ChooseEffectTargets { .. } => panic!("dredge 4 needs four cards"),
        other => first_answer(other),
    });
    assert_eq!(state.players[0].library.len(), 1);
}

#[test]
fn the_draw_step_draw_may_be_dredged() {
    let mut state = islands();
    let imp = put(&mut state, P0, "Stinkweed Imp", Zone::Graveyard);
    let mut offered = false;
    run_until(
        &mut state,
        |state| state.active_player == P0 && state.step == Step::Main1 && state.turn > 1,
        |state, decision| match decision {
            Decision::ChooseEffectOption {
                player: P0,
                option_count: 2,
                ..
            } if state.step == Step::Draw => {
                offered = true;
                Some(Action::ChooseEffectOption(1))
            }
            _ => None,
        },
    );
    assert!(offered);
    assert!(hand_contains(&state, P0, imp));
    assert_eq!(state.players[0].graveyard.len(), 5, "dredge 5");
}

#[test]
fn riddler_draw_step_holds_the_first_dredge_trigger_across_the_second_choice() {
    let mut state = islands();
    for _ in 0..2 {
        put(&mut state, P0, "Quantum Riddler", Zone::Battlefield);
    }
    let imp = put(&mut state, P0, "Stinkweed Imp", Zone::Graveyard);
    let thug = put(&mut state, P0, "Golgari Thug", Zone::Graveyard);
    let narcomoeba = put(&mut state, P0, "Narcomoeba", Zone::Library);

    pass_until(&mut state, |state| {
        state.active_player == P0 && state.step == Step::Draw
    });
    assert!(state.players[P0.index()].hand.is_empty());
    assert!(matches!(
        next(&mut state),
        Decision::ChooseEffectOption { player: P0, source, option_count: 3 }
            if source == imp
    ));
    act(&mut state, Action::ChooseEffectOption(1));
    assert!(hand_contains(&state, P0, imp));
    assert_eq!(zone(&state, narcomoeba), Zone::Graveyard);

    let second_choice = next(&mut state);
    assert!(matches!(
        second_choice,
        Decision::ChooseEffectOption { player: P0, source, option_count: 2 }
            if source == thug
    ));
    assert!(state.engine.pending_triggers.is_empty());
    assert!(state.stack.is_empty());

    let mut restored: GameState =
        serde_json::from_slice(&serde_json::to_vec(&state).unwrap()).unwrap();
    assert_eq!(next(&mut restored), second_choice);
    assert_eq!(restored.state_hash(), state.state_hash());
    for branch in [&mut state, &mut restored] {
        act(branch, Action::ChooseEffectOption(1));
        assert!(hand_contains(branch, P0, thug));
        assert_eq!(branch.players[P0.index()].hand.len(), 3);
        assert!(matches!(next(branch), Decision::CastSpellOrPass { .. }));
        assert!(matches!(
            branch.stack.as_slice(),
            [trigger] if trigger.kind == StackItemKind::TriggeredAbility
                && trigger.source == narcomoeba && trigger.controller == P0
        ));
        assert!(branch.engine.pending_triggers.is_empty());
        settle_picking(branch, 1, None);
        assert_eq!(zone(branch, narcomoeba), Zone::Battlefield);
    }
    assert_eq!(restored.state_hash(), state.state_hash());
}

#[test]
fn golgari_grave_troll_enters_with_counters_and_regenerates() {
    let mut state = islands();
    for name in ["Golgari Thug", "Narcomoeba", "Island"] {
        put(&mut state, P0, name, Zone::Graveyard);
    }
    let troll = put(&mut state, P0, "Golgari Grave-Troll", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::G], 5);
    cast(&mut state, troll, &[]);
    settled(&mut state);
    assert_eq!(state.objects.get(troll).counters.plus1_plus1, 2);
    assert_eq!(power_toughness(&state, troll), (2, 2));

    // "{1}, Remove a +1/+1 counter: Regenerate this creature." A lethal
    // Lightning Bolt then taps it instead.
    pool(&mut state, P0, &[], 1);
    activate(&mut state, troll, 0, &[]);
    settled(&mut state);
    assert_eq!(state.objects.get(troll).counters.plus1_plus1, 1);
    let bolt = put(&mut state, P0, "Lightning Bolt", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::R], 0);
    cast(&mut state, bolt, &[Target::Object(troll)]);
    settled(&mut state);
    assert_eq!(zone(&state, troll), Zone::Battlefield, "regenerated");
    assert!(state.objects.get(troll).tapped);
    assert_eq!(state.objects.get(troll).damage, 0);
    // The shield was used up.
    let bolt = put(&mut state, P0, "Lightning Bolt", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::R], 0);
    cast(&mut state, bolt, &[Target::Object(troll)]);
    settled(&mut state);
    assert_eq!(zone(&state, troll), Zone::Graveyard);
}

#[test]
fn golgari_thug_puts_a_creature_card_on_top_when_it_dies() {
    let mut state = islands();
    let thug = put(&mut state, P0, "Golgari Thug", Zone::Battlefield);
    let narcomoeba = put(&mut state, P0, "Narcomoeba", Zone::Graveyard);
    let bolt = put(&mut state, P0, "Lightning Bolt", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::R], 0);
    cast(&mut state, bolt, &[Target::Object(thug)]);
    settle_picking(&mut state, 0, Some(narcomoeba));
    assert_eq!(state.players[0].library.first(), Some(&narcomoeba));
}

#[test]
fn shambling_shell_sacrifices_for_a_counter() {
    let mut state = islands();
    let shell = put(&mut state, P0, "Shambling Shell", Zone::Battlefield);
    let delver = put(&mut state, P0, "Delver of Secrets", Zone::Battlefield);
    activate(&mut state, shell, 0, &[Target::Object(delver)]);
    settled(&mut state);
    assert_eq!(zone(&state, shell), Zone::Graveyard);
    assert_eq!(state.objects.get(delver).counters.plus1_plus1, 1);
}

#[test]
fn stinkweed_imp_destroys_a_creature_it_deals_combat_damage_to() {
    let mut state = islands();
    let imp = put(&mut state, P0, "Stinkweed Imp", Zone::Battlefield);
    let blocker = put(&mut state, P1, "Murktide Regent", Zone::Battlefield);
    pass_until(&mut state, |state| state.step == Step::DeclareAttackers);
    act(&mut state, Action::DeclareAttackers(vec![imp]));
    run_until(
        &mut state,
        |state| state.step == Step::Main2 && state.stack.is_empty(),
        |_, decision| match decision {
            Decision::DeclareBlockers { player: P1, .. } => {
                Some(Action::DeclareBlockers(vec![(blocker, imp)]))
            }
            _ => None,
        },
    );
    assert_eq!(zone(&state, blocker), Zone::Graveyard, "destroyed");
    assert_eq!(zone(&state, imp), Zone::Graveyard, "the 3/3 killed it");
}

#[test]
fn narcomoeba_may_enter_when_milled() {
    let mut state = game(&["Narcomoeba", "Creeping Chill", "Island", "Island", "Island"]);
    let narcomoeba = state.players[0].library[0];
    let chill = state.players[0].library[1];
    let bazaar = put(&mut state, P0, "Bazaar of Baghdad", Zone::Battlefield);
    put(&mut state, P0, "Golgari Thug", Zone::Graveyard);
    activate(&mut state, bazaar, 0, &[]);
    let mut dredged = false;
    settle_with(&mut state, |_, decision| match decision {
        Decision::ChooseEffectTargets {
            legal_targets,
            selected_count: 0,
            can_finish: true,
            ..
        } if !dredged => {
            dredged = true;
            Action::ChooseEffectTarget(legal_targets[0])
        }
        Decision::ChooseEffectTargets { .. } => Action::FinishEffectSelection,
        // Both milled triggers: yes.
        Decision::ChooseEffectOption { .. } => Action::ChooseEffectOption(1),
        other => first_answer(other),
    });
    assert_eq!(zone(&state, narcomoeba), Zone::Battlefield);
    assert_eq!(zone(&state, chill), Zone::Exile);
    assert_eq!(state.players[1].life, 17);
    assert_eq!(state.players[0].life, 23);
}

#[test]
fn creeping_chill_drains_three_when_cast() {
    let mut state = islands();
    let chill = put(&mut state, P0, "Creeping Chill", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::B], 3);
    cast(&mut state, chill, &[]);
    settled(&mut state);
    assert_eq!(state.players[1].life, 17);
    assert_eq!(state.players[0].life, 23);
}

#[test]
fn ichorid_returns_by_exiling_a_black_creature_and_is_sacrificed_at_the_end_step() {
    let mut state = islands();
    let ichorid = put(&mut state, P0, "Ichorid", Zone::Graveyard);
    let fodder = put(&mut state, P0, "Golgari Thug", Zone::Graveyard);
    to_main(&mut state, P0);
    // The first answer exiled nothing: it stayed.
    assert_eq!(zone(&state, ichorid), Zone::Graveyard);
    pass_until(&mut state, |state| state.active_player == P1);
    run_until(
        &mut state,
        |state| state.active_player == P0 && state.step == Step::Main1 && state.stack.is_empty(),
        |_, decision| match decision {
            Decision::ChooseEffectTargets { legal_targets, .. }
                if legal_targets.contains(&Target::Object(fodder)) =>
            {
                Some(Action::ChooseEffectTarget(Target::Object(fodder)))
            }
            _ => None,
        },
    );
    assert_eq!(zone(&state, fodder), Zone::Exile);
    assert_eq!(zone(&state, ichorid), Zone::Battlefield);
    assert!(keyword(&state, ichorid, Keywords::HASTE));
    end_step(&mut state);
    assert_eq!(zone(&state, ichorid), Zone::Graveyard, "sacrificed");
}

#[test]
fn squee_returns_to_hand_at_upkeep() {
    let mut state = islands();
    let squee = put(&mut state, P0, "Squee, Goblin Nabob", Zone::Graveyard);
    pass_until(&mut state, |state| state.active_player == P1);
    run_until(
        &mut state,
        |state| state.active_player == P0 && state.step == Step::Main1 && state.stack.is_empty(),
        |_, decision| match decision {
            Decision::ChooseEffectOption { player: P0, .. } => Some(Action::ChooseEffectOption(1)),
            _ => None,
        },
    );
    assert!(hand_contains(&state, P0, squee));
}

#[test]
fn master_of_death_surveils_and_returns_for_one_life() {
    let mut state = game(&["Island", "Swamp", "Mountain"]);
    let master = put(&mut state, P0, "Master of Death", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::U, ManaColor::B], 1);
    cast(&mut state, master, &[]);
    settle_first(&mut state);
    assert_eq!(zone(&state, master), Zone::Battlefield);
    // Into the graveyard, then back at the next upkeep for 1 life.
    event::propose_and_commit(
        &mut state,
        ProposedEvent::zone_change(master, Zone::Graveyard),
    );
    pass_until(&mut state, |state| state.active_player == P1);
    run_until(
        &mut state,
        |state| state.active_player == P0 && state.step == Step::Main1 && state.stack.is_empty(),
        |_, decision| match decision {
            Decision::ChooseEffectOption { player: P0, .. } => Some(Action::ChooseEffectOption(1)),
            _ => None,
        },
    );
    assert!(hand_contains(&state, P0, master));
    assert_eq!(state.players[0].life, 19);
}

#[test]
fn silversmote_ghoul_returns_at_the_end_step_after_three_life_and_draws_when_sacrificed() {
    let mut state = islands();
    let ghoul = put(&mut state, P0, "Silversmote Ghoul", Zone::Graveyard);
    event::propose_and_commit(&mut state, ProposedEvent::life_gain(P0, 3));
    end_step(&mut state);
    assert_eq!(zone(&state, ghoul), Zone::Battlefield);
    assert!(state.objects.get(ghoul).tapped);

    let mut state = islands();
    let ghoul = put(&mut state, P0, "Silversmote Ghoul", Zone::Graveyard);
    event::propose_and_commit(&mut state, ProposedEvent::life_gain(P0, 2));
    end_step(&mut state);
    assert_eq!(zone(&state, ghoul), Zone::Graveyard, "only two life");

    let mut state = islands();
    let ghoul = put(&mut state, P0, "Silversmote Ghoul", Zone::Battlefield);
    pool(&mut state, P0, &[ManaColor::B], 1);
    activate(&mut state, ghoul, 0, &[]);
    settled(&mut state);
    assert_eq!(zone(&state, ghoul), Zone::Graveyard);
    assert_eq!(state.players[0].hand.len(), 1);
}

#[test]
fn prized_amalgam_returns_at_the_next_end_step_when_a_creature_enters_from_a_graveyard() {
    let mut state = game(&["Narcomoeba", "Island", "Island", "Island", "Island"]);
    let narcomoeba = state.players[0].library[0];
    let amalgam = put(&mut state, P0, "Prized Amalgam", Zone::Graveyard);
    let bazaar = put(&mut state, P0, "Bazaar of Baghdad", Zone::Battlefield);
    put(&mut state, P0, "Golgari Thug", Zone::Graveyard);
    activate(&mut state, bazaar, 0, &[]);
    let mut dredged = false;
    settle_with(&mut state, |_, decision| match decision {
        Decision::ChooseEffectTargets {
            legal_targets,
            selected_count: 0,
            can_finish: true,
            ..
        } if !dredged => {
            dredged = true;
            Action::ChooseEffectTarget(legal_targets[0])
        }
        Decision::ChooseEffectTargets { .. } => Action::FinishEffectSelection,
        Decision::ChooseEffectOption { .. } => Action::ChooseEffectOption(1),
        other => first_answer(other),
    });
    assert_eq!(zone(&state, narcomoeba), Zone::Battlefield);
    assert_eq!(zone(&state, amalgam), Zone::Graveyard, "not yet");
    end_step(&mut state);
    assert_eq!(zone(&state, amalgam), Zone::Battlefield);
    assert!(state.objects.get(amalgam).tapped);
}

#[test]
fn hollow_one_costs_two_less_per_card_discarded_and_cycles() {
    let mut state = islands();
    let hollow = put(&mut state, P0, "Hollow One", Zone::Hand);
    pool(&mut state, P0, &[], 3);
    assert!(!castable(&mut state, hollow), "five with nothing discarded");
    let other = put(&mut state, P0, "Hollow One", Zone::Hand);
    pool(&mut state, P0, &[], 2);
    activate(&mut state, other, 0, &[]);
    settled(&mut state);
    assert_eq!(zone(&state, other), Zone::Graveyard, "cycled");
    assert_eq!(state.players[0].hand.len(), 2);
    // Cycling discarded it: {2} less. Three mana remain.
    assert!(castable(&mut state, hollow));
    cast(&mut state, hollow, &[]);
    settled(&mut state);
    assert_eq!(zone(&state, hollow), Zone::Battlefield);
}

#[test]
fn basking_and_blazing_rootwalla_pump_once_each_turn() {
    let mut state = islands();
    let basking = put(&mut state, P0, "Basking Rootwalla", Zone::Battlefield);
    let blazing = put(&mut state, P0, "Blazing Rootwalla", Zone::Battlefield);
    pool(
        &mut state,
        P0,
        &[ManaColor::G, ManaColor::R, ManaColor::R],
        2,
    );
    activate(&mut state, basking, 0, &[]);
    settled(&mut state);
    activate(&mut state, blazing, 0, &[]);
    settled(&mut state);
    assert_eq!(power_toughness(&state, basking), (3, 3));
    assert_eq!(power_toughness(&state, blazing), (3, 1));
    assert!(!activatable(&mut state, blazing, 0), "once each turn");
}

#[test]
fn rootwallas_are_cast_free_for_madness() {
    let mut state = islands();
    let rootwalla = put(&mut state, P0, "Blazing Rootwalla", Zone::Hand);
    let looting = put(&mut state, P0, "Faithless Looting", Zone::Hand);
    put(&mut state, P0, "Island", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::R], 0);
    cast(&mut state, looting, &[]);
    let mut madness = false;
    settle_with(&mut state, |_, decision| match decision {
        Decision::Discard { choices, count, .. } => {
            assert!(choices.contains(&rootwalla));
            let mut discard = vec![rootwalla];
            discard.extend(
                choices
                    .into_iter()
                    .filter(|&card| card != rootwalla)
                    .take(count as usize - 1),
            );
            Action::Discard(discard)
        }
        Decision::ChooseMadnessCast { .. } => {
            madness = true;
            Action::ChooseMadnessCast(true)
        }
        other => first_answer(other),
    });
    assert!(madness);
    assert_eq!(zone(&state, rootwalla), Zone::Battlefield);
}

#[test]
fn vengevine_returns_on_the_second_creature_spell_of_a_turn() {
    let mut state = islands();
    let vengevine = put(&mut state, P0, "Vengevine", Zone::Graveyard);
    let first = put(&mut state, P0, "Delver of Secrets", Zone::Hand);
    let second = put(&mut state, P0, "Delver of Secrets", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::U, ManaColor::U], 0);
    cast(&mut state, first, &[]);
    settle_picking(&mut state, 1, None);
    assert_eq!(zone(&state, vengevine), Zone::Graveyard, "only one so far");
    cast(&mut state, second, &[]);
    settle_picking(&mut state, 1, None);
    assert_eq!(zone(&state, vengevine), Zone::Battlefield);
    assert!(keyword(&state, vengevine, Keywords::HASTE));
}

#[test]
fn kishla_skimmer_draws_once_each_turn_when_cards_leave_your_graveyard() {
    let mut state = islands();
    put(&mut state, P0, "Kishla Skimmer", Zone::Battlefield);
    let first = put(&mut state, P0, "Lightning Bolt", Zone::Graveyard);
    let second = put(&mut state, P0, "Lightning Bolt", Zone::Graveyard);
    event::propose_and_commit(&mut state, ProposedEvent::zone_change(first, Zone::Exile));
    settled(&mut state);
    assert_eq!(state.players[0].hand.len(), 1);
    event::propose_and_commit(&mut state, ProposedEvent::zone_change(second, Zone::Exile));
    settled(&mut state);
    assert_eq!(state.players[0].hand.len(), 1, "only once each turn");
}

// ---- Evoke, free spells and alternative casts -------------------------------------

#[test]
fn grief_makes_the_opponent_discard_and_is_sacrificed_when_evoked() {
    let mut state = islands();
    let grief = put(&mut state, P0, "Grief", Zone::Hand);
    let ritual = put(&mut state, P0, "Dark Ritual", Zone::Hand);
    let bolt = put(&mut state, P1, "Lightning Bolt", Zone::Hand);
    put(&mut state, P1, "Island", Zone::Hand);
    cast(&mut state, grief, &[]);
    settle_with(&mut state, |_, decision| match decision {
        Decision::ChooseCastMode { options, .. } => {
            assert!(options.contains(&CastMode::Alternative));
            Action::ChooseCastMode(CastMode::Alternative)
        }
        Decision::ChooseCostTargets { candidates, .. } => {
            assert_eq!(candidates, vec![ritual]);
            Action::ChooseCostTarget(ritual)
        }
        Decision::ChooseTargets { .. } => Action::ChooseTarget(Target::Player(P1)),
        other => first_answer(other),
    });
    assert_eq!(zone(&state, ritual), Zone::Exile, "evoked");
    assert_eq!(zone(&state, bolt), Zone::Graveyard, "the only nonland card");
    assert_eq!(zone(&state, grief), Zone::Graveyard, "evoked");
}

#[test]
fn subtlety_puts_a_creature_spell_on_top_or_bottom_of_its_owners_library() {
    let mut state = islands();
    let subtlety = put(&mut state, P0, "Subtlety", Zone::Hand);
    let regent = put(&mut state, P1, "Delver of Secrets", Zone::Hand);
    opponents_main_phase(&mut state);
    pool(&mut state, P1, &[ManaColor::U], 0);
    pool(&mut state, P0, &[ManaColor::U, ManaColor::U], 2);
    cast(&mut state, regent, &[]);
    // P1 passes; P0 flashes Subtlety in response.
    next(&mut state);
    act(&mut state, Action::Pass);
    assert!(castable(&mut state, subtlety));
    act(&mut state, Action::CastSpell(subtlety));
    settle_with(&mut state, |_, decision| match decision {
        Decision::ChooseCastMode { .. } => Action::ChooseCastMode(CastMode::Normal),
        Decision::ChooseTargets { legal_targets, .. } => {
            assert!(legal_targets.contains(&Target::Object(regent)));
            Action::ChooseTarget(Target::Object(regent))
        }
        // The owner (P1) chooses the bottom.
        Decision::ChooseEffectOption { player, .. } => {
            assert_eq!(player, P1);
            Action::ChooseEffectOption(1)
        }
        other => first_answer(other),
    });
    assert_eq!(zone(&state, regent), Zone::Library);
    assert_eq!(state.players[1].library.last(), Some(&regent));
    assert_eq!(zone(&state, subtlety), Zone::Battlefield);
}

#[test]
fn mindbreak_trap_is_free_after_three_opposing_spells_and_exiles_spells() {
    let mut state = islands();
    let trap = put(&mut state, P0, "Mindbreak Trap", Zone::Hand);
    let bolt = put(&mut state, P1, "Lightning Bolt", Zone::Hand);
    opponents_main_phase(&mut state);
    state.players[1].spells_cast_this_turn = 2;
    pool(&mut state, P1, &[ManaColor::R], 0);
    cast(&mut state, bolt, &[Target::Player(P0)]);
    next(&mut state);
    assert_eq!(state.players[1].spells_cast_this_turn, 3);
    act(&mut state, Action::Pass);
    assert!(castable(&mut state, trap), "free with no mana");
    act(&mut state, Action::CastSpell(trap));
    settle_with(&mut state, |_, decision| match decision {
        Decision::ChooseCastMode { .. } => Action::ChooseCastMode(CastMode::Alternative),
        Decision::ChooseTargets { legal_targets, .. }
            if legal_targets.contains(&Target::Object(bolt)) =>
        {
            Action::ChooseTarget(Target::Object(bolt))
        }
        other => first_answer(other),
    });
    assert_eq!(zone(&state, bolt), Zone::Exile);
    assert_eq!(state.players[0].life, 20);

    // Without three opposing spells it costs {2}{U}{U}.
    let mut state = islands();
    let trap = put(&mut state, P0, "Mindbreak Trap", Zone::Hand);
    assert!(!castable(&mut state, trap));
}

#[test]
fn commandeer_exiles_two_blue_cards_takes_a_spell_and_may_retarget_it() {
    let mut state = islands();
    let commandeer = put(&mut state, P0, "Commandeer", Zone::Hand);
    let blue_a = put(&mut state, P0, "Brainstorm", Zone::Hand);
    let blue_b = put(&mut state, P0, "Ponder", Zone::Hand);
    let bolt = put(&mut state, P1, "Lightning Bolt", Zone::Hand);
    opponents_main_phase(&mut state);
    pool(&mut state, P1, &[ManaColor::R], 0);
    cast(&mut state, bolt, &[Target::Player(P0)]);
    next(&mut state);
    act(&mut state, Action::Pass);
    assert!(castable(&mut state, commandeer));
    act(&mut state, Action::CastSpell(commandeer));
    settle_with(&mut state, |_, decision| match decision {
        Decision::ChooseCastMode { .. } => Action::ChooseCastMode(CastMode::Alternative),
        Decision::ChooseCostTargets { candidates, .. } => Action::ChooseCostTarget(candidates[0]),
        Decision::ChooseTargets { legal_targets, .. }
            if legal_targets.contains(&Target::Object(bolt)) =>
        {
            Action::ChooseTarget(Target::Object(bolt))
        }
        // The new target: P1.
        Decision::ChooseEffectTargets { legal_targets, .. } => {
            assert!(legal_targets.contains(&Target::Player(P1)));
            Action::ChooseEffectTarget(Target::Player(P1))
        }
        other => first_answer(other),
    });
    assert_eq!(zone(&state, blue_a), Zone::Exile);
    assert_eq!(zone(&state, blue_b), Zone::Exile);
    assert_eq!(state.players[0].life, 20);
    assert_eq!(state.players[1].life, 17, "the stolen Bolt hit its caster");
}

fn commandeered_pursue_the_past_dredges(caster: PlayerId) {
    let mut state = islands();
    if caster == P1 {
        opponents_main_phase(&mut state);
    }
    let drawer = caster.opponent();
    let pursue = put(&mut state, caster, "Pursue the Past", Zone::Hand);
    let commandeer = put(&mut state, drawer, "Commandeer", Zone::Hand);
    let fodder = put(&mut state, drawer, "Lightning Bolt", Zone::Hand);
    let thug = put(&mut state, drawer, "Golgari Thug", Zone::Graveyard);
    let library = state.players[drawer.index()].library.clone();

    pool(&mut state, caster, &[ManaColor::R, ManaColor::W], 0);
    pool(&mut state, drawer, &[ManaColor::U, ManaColor::U], 5);
    cast(&mut state, pursue, &[]);
    next(&mut state);
    act(&mut state, Action::Pass);
    cast(&mut state, commandeer, &[Target::Object(pursue)]);
    settle_with(&mut state, |_, decision| match decision {
        Decision::ChooseEffectTargets {
            player,
            legal_targets,
            selected_count: 0,
            ..
        } if legal_targets.contains(&Target::Object(fodder)) => {
            assert_eq!(player, drawer);
            Action::ChooseEffectTarget(Target::Object(fodder))
        }
        Decision::ChooseEffectTargets {
            player,
            legal_targets,
            selected_count: 0,
            ..
        } if legal_targets.contains(&Target::Object(thug)) => {
            assert_eq!(player, drawer);
            Action::ChooseEffectTarget(Target::Object(thug))
        }
        other => first_answer(other),
    });

    assert_eq!(state.players[drawer.index()].life, 22);
    assert!(state.players[drawer.index()].graveyard.contains(&fodder));
    assert!(library[..4]
        .iter()
        .all(|card| state.players[drawer.index()].graveyard.contains(card)));
    assert!(hand_contains(&state, drawer, thug));
    assert!(hand_contains(&state, drawer, library[4]), "second draw");
    assert_eq!(state.players[drawer.index()].library, library[5..]);
    assert!(state.players[caster.index()].graveyard.contains(&pursue));
}

#[test]
fn commandeered_pursue_dredges_after_discard_with_p0_as_caster() {
    commandeered_pursue_the_past_dredges(P0);
}

#[test]
fn commandeered_pursue_dredges_after_discard_with_p1_as_caster() {
    commandeered_pursue_the_past_dredges(P1);
}

#[test]
fn commandeered_artifact_spells_enter_under_the_new_controller() {
    let mut state = islands();
    let commandeer = put(&mut state, P0, "Commandeer", Zone::Hand);
    put(&mut state, P0, "Brainstorm", Zone::Hand);
    put(&mut state, P0, "Ponder", Zone::Hand);
    let ring = put(&mut state, P1, "Sol Ring", Zone::Hand);
    opponents_main_phase(&mut state);
    pool(&mut state, P1, &[], 1);
    cast(&mut state, ring, &[]);
    next(&mut state);
    act(&mut state, Action::Pass);
    act(&mut state, Action::CastSpell(commandeer));
    settle_with(&mut state, |_, decision| match decision {
        Decision::ChooseCastMode { .. } => Action::ChooseCastMode(CastMode::Alternative),
        Decision::ChooseTargets { .. } => Action::ChooseTarget(Target::Object(ring)),
        other => first_answer(other),
    });
    assert_eq!(zone(&state, ring), Zone::Battlefield);
    assert_eq!(state.objects.get(ring).controller, P0);
}

#[test]
fn ragavan_dashes_with_haste_returns_at_end_and_pilfers_on_combat_damage() {
    let mut state = game(&["Lightning Bolt", "Island", "Island", "Island"]);
    let ragavan = put(&mut state, P0, "Ragavan, Nimble Pilferer", Zone::Hand);
    let top = state.players[1].library[0];
    pool(&mut state, P0, &[ManaColor::R], 1);
    cast(&mut state, ragavan, &[]);
    settle_with(&mut state, |_, decision| match decision {
        Decision::ChooseCastMode { .. } => Action::ChooseCastMode(CastMode::Alternative),
        other => first_answer(other),
    });
    assert_eq!(zone(&state, ragavan), Zone::Battlefield);
    state.objects.get_mut(ragavan).summoning_sick = true;
    assert!(keyword(&state, ragavan, Keywords::HASTE), "dashed");
    attack_with(&mut state, vec![ragavan], |_, _| None);
    assert_eq!(state.players[1].life, 18);
    assert_eq!(controls(&state, P0, "Treasure Token").len(), 1);
    assert_eq!(zone(&state, top), Zone::Exile);
    pool(&mut state, P0, &[ManaColor::R], 0);
    assert!(castable(&mut state, top), "may cast the exiled card");
    end_step(&mut state);
    assert!(
        hand_contains(&state, P0, ragavan),
        "returned at the end step"
    );
}

// ---- Storm copies of a pilfered spell (#1216) ----------------------------------

/// P0 casts Lotus Petal and dashes Ragavan: two spells this turn. Ragavan's
/// combat damage exiles the top card of P1's library, the Storm spell `name`
/// that P1 owns, and P0 casts it with Ragavan's permission in its second main
/// phase. Returns that spell, waiting under its Storm trigger, with its cast
/// marker's history index and the trigger's stack identity.
fn cast_pilfered_storm_spell(
    state: &mut GameState,
    name: &str,
    color: ManaColor,
    targets: &[Target],
) -> (ObjectId, usize, StackItemId) {
    let petal = put(state, P0, "Lotus Petal", Zone::Hand);
    let ragavan = put(state, P0, "Ragavan, Nimble Pilferer", Zone::Hand);
    cast(state, petal, &[]);
    settled(state);
    pool(state, P0, &[ManaColor::R], 1);
    cast(state, ragavan, &[]);
    settle_with(state, |_, decision| match decision {
        Decision::ChooseCastMode { .. } => Action::ChooseCastMode(CastMode::Alternative),
        other => first_answer(other),
    });
    assert_eq!(zone(state, ragavan), Zone::Battlefield);
    let spell = state.players[1].library[0];
    assert_eq!(name_of(state, spell), name);
    attack_with(state, vec![ragavan], |_, _| None);
    assert_eq!(state.players[1].life, 18);
    assert_eq!(zone(state, spell), Zone::Exile);
    assert_eq!(state.objects.get(spell).owner, P1);
    let exiled = state.objects.get(spell).zone_change_count;

    pool(state, P0, &[color], 1);
    cast(state, spell, targets);
    assert!(matches!(
        next(state),
        Decision::CastSpellOrPass { player: P0, .. }
    ));
    let [original, storm] = state.stack.as_slice() else {
        panic!("expected {name} under its Storm trigger");
    };
    assert_eq!(original.kind, StackItemKind::Spell);
    assert_eq!(original.source, spell);
    assert!(!original.is_copy);
    assert_eq!(original.controller, P0);
    assert_eq!(original.targets, targets);
    assert_eq!(storm.kind, StackItemKind::TriggeredAbility);
    assert_eq!(storm.source, spell);
    assert_eq!(storm.controller, P0);
    let original_id = original.v4.stack_item_id;
    let trigger = storm.v4.stack_item_id;
    let object = state.objects.get(spell);
    assert_eq!(
        (object.owner, object.controller, object.zone),
        (P1, P0, Zone::Stack),
        "P0 controls the card P1 owns"
    );
    assert_eq!(object.zone_change_count, exiled + 1);

    // The cast: its receipt directly before its marker names P1 as the
    // owner and P0 as the controller of the card cast from exile.
    let history = &state.engine.event_history;
    let marker = history
        .iter()
        .position(|event| {
            matches!(event, CommittedEvent::SpellCast { spell: cast, .. } if *cast == spell)
        })
        .expect("the cast's marker");
    assert!(matches!(
        history.get(marker),
        Some(CommittedEvent::SpellCast { controller: P0, .. })
    ));
    let Some(CommittedEvent::PublishedCastIdentityV1 { receipt }) = history.get(marker - 1) else {
        panic!("the cast's receipt precedes its marker");
    };
    assert_eq!(receipt.spell_cast_history_index, marker as u64);
    assert_eq!(receipt.spell, spell);
    assert_eq!((receipt.owner, receipt.controller), (P1, P0));
    assert_eq!(receipt.origin_zone, Zone::Exile);
    assert_eq!(receipt.origin_zone_change_count, exiled);
    assert_eq!(receipt.stack_zone_change_count, exiled + 1);
    assert_eq!(receipt.stack_item_id, original_id);
    assert_eq!(
        receipt.public_identity,
        PublicIdentityV1::Known { card_def: id(name) }
    );

    // A positive Storm count: the trigger placed for this cast is entitled
    // to one copy for each of the two earlier spells.
    let placed: Vec<_> = history
        .iter()
        .filter_map(|event| match event {
            CommittedEvent::StormTriggerPlacedV1 {
                trigger,
                cast,
                entitled,
            } => Some((*trigger, *cast, *entitled)),
            _ => None,
        })
        .collect();
    assert_eq!(placed, [(trigger, marker as u32, 2)]);
    assert_eq!(state.players[0].spells_cast_this_turn, 3);
    (spell, marker, trigger)
}

/// Checks the copies the Storm trigger `trigger` made of P1's `spell`, cast
/// by P0 at the marker `marker`, while they wait on the stack. A copy of a
/// spell is owned by the player under whose control it was put on the stack
/// (707.10), so P0 owns and controls each copy object, while its origin
/// still names its parent as P1 owned it and P0 controlled it. Returns the
/// copies in creation order.
fn storm_copies_owned_by_p0(
    state: &GameState,
    spell: ObjectId,
    marker: usize,
    trigger: StackItemId,
) -> Vec<(ObjectId, StackItemId)> {
    let history = &state.engine.event_history;
    let parent = state.objects.get(spell);
    assert_eq!((parent.owner, parent.controller), (P1, P0));
    let batches: Vec<&Vec<StackItemId>> = history
        .iter()
        .filter_map(|event| match event {
            CommittedEvent::StormCopiesCreatedV1 {
                trigger: made_by,
                cast,
                copies,
            } if *made_by == trigger && *cast as usize == marker => Some(copies),
            _ => None,
        })
        .collect();
    let [batch] = batches.as_slice() else {
        panic!("expected one batch for the trigger: {batches:?}");
    };
    let copies: Vec<(ObjectId, StackItemId)> = state
        .stack
        .iter()
        .filter(|item| item.is_copy)
        .map(|item| (item.source, item.v4.stack_item_id))
        .collect();
    assert_eq!(copies.len(), 2, "one copy for each earlier spell");
    let ids: Vec<StackItemId> = copies.iter().map(|&(_, id)| id).collect();
    assert_eq!(&ids, *batch, "the batch lists the copies in creation order");
    for &(copy, stack_item_id) in &copies {
        let item = state
            .stack
            .iter()
            .find(|item| item.v4.stack_item_id == stack_item_id)
            .expect("the copy's stack row");
        assert_eq!(item.kind, StackItemKind::Spell);
        assert_eq!(item.controller, P0);
        let contract = item.v4.source_contract.expect("the copy's source contract");
        assert_eq!(
            (contract.source, contract.owner, contract.controller),
            (copy, P0, P0)
        );
        let object = state.objects.get(copy);
        assert_eq!(object.card_def, parent.card_def);
        assert_eq!(object.zone, Zone::Stack);
        assert_eq!(
            (object.owner, object.controller),
            (P0, P0),
            "the copy belongs to the player who controls it, not to its parent's owner"
        );
        let origin = object
            .spell_copy_origin
            .expect("a Storm copy records its parent");
        assert_eq!(origin.parent, spell);
        assert_eq!(origin.parent_card_def, parent.card_def);
        assert_eq!((origin.parent_owner, origin.parent_controller), (P1, P0));
        assert_eq!(
            origin.parent_stack_zone_change_count,
            parent.zone_change_count
        );
        assert!(!origin.parent_was_copy);
        assert!(history.iter().any(|event| matches!(
            event,
            CommittedEvent::SpellCopyCreatedV1 { copy: c, stack_item_id: s, origin: o }
                if *c == copy && *s == stack_item_id && *o == origin
        )));
    }
    copies
}

/// After everything resolved: each copy left the stack and ceased to exist
/// (its record says so and no zone holds it), and the card went to its
/// owner's graveyard.
fn storm_copies_ceased(state: &GameState, spell: ObjectId, copies: &[(ObjectId, StackItemId)]) {
    assert!(state.stack.is_empty());
    assert_eq!(zone(state, spell), Zone::Graveyard);
    assert!(
        state.players[1].graveyard.contains(&spell),
        "its owner's graveyard"
    );
    for &(copy, stack_item_id) in copies {
        assert!(state.engine.event_history.iter().any(|event| matches!(
            event,
            CommittedEvent::SpellCopyCeasedV1 { copy: c, stack_item_id: s }
                if *c == copy && *s == stack_item_id
        )));
        let held = state.players.iter().any(|seat| {
            seat.library.contains(&copy)
                || seat.hand.contains(&copy)
                || seat.battlefield.contains(&copy)
                || seat.graveyard.contains(&copy)
        }) || state.exile.contains(&copy);
        assert!(!held, "a copy that left the stack is in no zone");
    }
}

#[test]
fn pilfered_weather_the_storm_copies_belong_to_their_controller() {
    let mut state = game(&["Weather the Storm", "Island", "Island", "Island"]);
    let (weather, marker, trigger) =
        cast_pilfered_storm_spell(&mut state, "Weather the Storm", ManaColor::G, &[]);
    pass_until(&mut state, |state| {
        state.stack.iter().any(|item| item.is_copy)
    });
    assert!(
        state
            .stack
            .iter()
            .all(|item| item.v4.stack_item_id != trigger),
        "the trigger resolved"
    );
    let copies = storm_copies_owned_by_p0(&state, weather, marker, trigger);
    assert_eq!(state.stack.len(), 3, "the copies wait above the original");
    settled(&mut state);
    assert_eq!(
        state.players.each_ref().map(|p| p.life),
        [29, 18],
        "the original and both copies resolved for 3 life each"
    );
    storm_copies_ceased(&state, weather, &copies);
}

#[test]
fn pilfered_brain_freeze_storm_copies_belong_to_their_controller_and_retarget() {
    let mut library = vec!["Brain Freeze"];
    library.extend(["Island"; 12]);
    let mut state = game(&library);
    let targets = [Target::Player(P1)];
    let (freeze, marker, trigger) =
        cast_pilfered_storm_spell(&mut state, "Brain Freeze", ManaColor::U, &targets);
    assert_eq!(
        state.stack[0].v4.target_contracts,
        [StackTargetContractV4::Player(P1)]
    );
    let before = state.players.each_ref().map(|p| p.library.len());
    let finalized = |state: &GameState| {
        state
            .engine
            .event_history
            .iter()
            .filter_map(|event| match event {
                CommittedEvent::StormCopyTargetsFinalizedV1 { copy } => Some(*copy),
                _ => None,
            })
            .collect::<Vec<_>>()
    };
    // P0, the copies' controller, is offered new targets for each copy and
    // chooses P1 again.
    let mut prompts = 0;
    run_until(
        &mut state,
        |state| finalized(state).len() == 2 && state.engine.pending_effect.is_none(),
        |_, decision| match decision {
            Decision::ChooseEffectTargets {
                player: P0,
                source,
                legal_targets,
                can_finish: true,
                ..
            } if *source == freeze && legal_targets.contains(&Target::Player(P1)) => {
                prompts += 1;
                Some(Action::ChooseEffectTarget(Target::Player(P1)))
            }
            Decision::ChooseEffectTargets { .. } => panic!("{decision:?}"),
            _ => None,
        },
    );
    assert_eq!(prompts, 2, "one target choice for each copy");
    assert!(
        state
            .stack
            .iter()
            .all(|item| item.v4.stack_item_id != trigger),
        "the trigger resolved"
    );
    let copies = storm_copies_owned_by_p0(&state, freeze, marker, trigger);
    let ids: Vec<StackItemId> = copies.iter().map(|&(_, id)| id).collect();
    assert_eq!(
        finalized(&state),
        ids,
        "targets finalized in creation order"
    );
    for item in state.stack.iter().filter(|item| item.is_copy) {
        assert_eq!(item.targets, targets);
        assert_eq!(
            item.v4.target_contracts,
            [StackTargetContractV4::Player(P1)]
        );
    }
    settled_ordering_mills(&mut state);
    assert_eq!(
        state.players.each_ref().map(|p| p.library.len()),
        [before[0], before[1] - 9],
        "the original and both copies resolved, each milling P1 for 3"
    );
    storm_copies_ceased(&state, freeze, &copies);
}

/// The ordinary case: P0 casts its own Weather the Storm from hand after one
/// earlier spell. P0 owns and controls the original and its copy alike.
#[test]
fn own_weather_the_storm_copy_belongs_to_its_owner_and_controller() {
    let mut state = islands();
    let petal = put(&mut state, P0, "Lotus Petal", Zone::Hand);
    let weather = put(&mut state, P0, "Weather the Storm", Zone::Hand);
    cast(&mut state, petal, &[]);
    settled(&mut state);
    pool(&mut state, P0, &[ManaColor::G], 1);
    cast(&mut state, weather, &[]);
    assert!(matches!(
        next(&mut state),
        Decision::CastSpellOrPass { player: P0, .. }
    ));
    let [original, storm] = state.stack.as_slice() else {
        panic!("expected Weather the Storm under its Storm trigger");
    };
    assert_eq!(original.source, weather);
    assert_eq!(original.controller, P0);
    assert_eq!(storm.kind, StackItemKind::TriggeredAbility);
    assert_eq!(storm.source, weather);
    assert_eq!(storm.controller, P0);
    let trigger = storm.v4.stack_item_id;
    let object = state.objects.get(weather);
    assert_eq!(
        (object.owner, object.controller, object.zone),
        (P0, P0, Zone::Stack)
    );
    let generation = object.zone_change_count;

    pass_until(&mut state, |state| {
        state.stack.iter().any(|item| item.is_copy)
    });
    let [original, copy] = state.stack.as_slice() else {
        panic!("expected one copy above the original, the trigger resolved");
    };
    assert_eq!(original.source, weather);
    assert!(copy.is_copy);
    assert_eq!(copy.kind, StackItemKind::Spell);
    assert_eq!(copy.controller, P0);
    let (copy, copy_id) = (copy.source, copy.v4.stack_item_id);
    assert!(state.engine.event_history.iter().any(|event| matches!(
        event,
        CommittedEvent::StormCopiesCreatedV1 { trigger: t, copies, .. }
            if *t == trigger && *copies == [copy_id]
    )));
    let object = state.objects.get(copy);
    assert_eq!(
        (object.owner, object.controller, object.zone),
        (P0, P0, Zone::Stack)
    );
    let origin = object
        .spell_copy_origin
        .expect("a Storm copy records its parent");
    assert_eq!(origin.parent, weather);
    assert_eq!(origin.parent_card_def, id("Weather the Storm"));
    assert_eq!((origin.parent_owner, origin.parent_controller), (P0, P0));
    assert_eq!(origin.parent_stack_zone_change_count, generation);
    assert!(!origin.parent_was_copy);

    settled(&mut state);
    assert_eq!(
        state.players.each_ref().map(|p| p.life),
        [26, 20],
        "the original and its copy resolved for 3 life each"
    );
    assert!(state.stack.is_empty());
    assert!(state.players[0].graveyard.contains(&weather));
    assert!(state.engine.event_history.iter().any(|event| matches!(
        event,
        CommittedEvent::SpellCopyCeasedV1 { copy: c, stack_item_id: s }
            if *c == copy && *s == copy_id
    )));
    let held = state.players.iter().any(|seat| {
        seat.library.contains(&copy)
            || seat.hand.contains(&copy)
            || seat.battlefield.contains(&copy)
            || seat.graveyard.contains(&copy)
    }) || state.exile.contains(&copy);
    assert!(!held, "a copy that left the stack is in no zone");
}

// ---- Pilfered Storm copies: either caster, saved games, both views (#1216) ------

/// What a Storm copy waiting on the stack says about itself: its owner on
/// the object and on its stack row's source contract; its controller on the
/// object, on that contract and on the row; its parent with the parent's
/// owner and controller; and its targets.
#[derive(Debug, PartialEq)]
struct Issue1216Copy {
    copy: ObjectId,
    stack_item_id: StackItemId,
    owners: [PlayerId; 2],
    controllers: [PlayerId; 3],
    parent: (ObjectId, PlayerId, PlayerId),
    targets: Vec<Target>,
    target_contracts: Vec<StackTargetContractV4>,
}

/// The copies on the stack, in stack order.
fn issue1216_copies(state: &GameState) -> Vec<Issue1216Copy> {
    state
        .stack
        .iter()
        .filter(|item| item.is_copy)
        .map(|item| {
            let object = state.objects.get(item.source);
            let contract = item.v4.source_contract.expect("the copy's source contract");
            let origin = object
                .spell_copy_origin
                .expect("a Storm copy records its parent");
            Issue1216Copy {
                copy: item.source,
                stack_item_id: item.v4.stack_item_id,
                owners: [object.owner, contract.owner],
                controllers: [object.controller, contract.controller, item.controller],
                parent: (origin.parent, origin.parent_owner, origin.parent_controller),
                targets: item.targets.clone(),
                target_contracts: item.v4.target_contracts.clone(),
            }
        })
        .collect()
}

/// Every cast, its receipt, and each Storm trigger's placement and batch,
/// with their history positions, and the spells each player cast this turn.
fn issue1216_casts(state: &GameState) -> (Vec<(usize, CommittedEvent)>, [u16; 2]) {
    let casts = state
        .engine
        .event_history
        .iter()
        .enumerate()
        .filter(|(_, event)| {
            matches!(
                event,
                CommittedEvent::SpellCast { .. }
                    | CommittedEvent::PublishedCastIdentityV1 { .. }
                    | CommittedEvent::StormTriggerPlacedV1 { .. }
                    | CommittedEvent::StormCopiesCreatedV1 { .. }
            )
        })
        .map(|(at, event)| (at, event.clone()))
        .collect();
    let counts = state
        .players
        .each_ref()
        .map(|player| player.spells_cast_this_turn);
    (casts, counts)
}

/// The targets of the Storm spell `name`: its owner for Brain Freeze, none
/// for Weather the Storm.
fn issue1216_targets(name: &str, owner: PlayerId) -> Vec<Target> {
    if name == "Brain Freeze" {
        vec![Target::Player(owner)]
    } else {
        Vec::new()
    }
}

/// `caster` casts Lotus Petal and dashes Ragavan, whose combat damage exiles
/// the opponent's Storm spell `name`. `caster` casts that card, whose Storm
/// trigger waits above it. Returns the game and the card.
fn issue1216_storm_trigger(caster: PlayerId, name: &str) -> (GameState, ObjectId) {
    let owner = caster.opponent();
    let mut library = vec![name];
    library.extend(["Island"; 12]);
    let mut state = game(&library);
    state.active_player = caster;
    state.priority_player = caster;
    let petal = put(&mut state, caster, "Lotus Petal", Zone::Hand);
    let ragavan = put(&mut state, caster, "Ragavan, Nimble Pilferer", Zone::Hand);
    cast(&mut state, petal, &[]);
    settled(&mut state);
    pool(&mut state, caster, &[ManaColor::R], 1);
    cast(&mut state, ragavan, &[]);
    settle_with(&mut state, |_, decision| match decision {
        Decision::ChooseCastMode { .. } => Action::ChooseCastMode(CastMode::Alternative),
        other => first_answer(other),
    });
    let spell = state.players[owner.index()].library[0];
    assert_eq!(name_of(&state, spell), name);
    attack_with(&mut state, vec![ragavan], |_, _| None);
    assert_eq!(state.players[owner.index()].life, 18);
    assert_eq!(zone(&state, spell), Zone::Exile);

    let color = if name == "Brain Freeze" {
        ManaColor::U
    } else {
        ManaColor::G
    };
    let targets = issue1216_targets(name, owner);
    pool(&mut state, caster, &[color], 1);
    cast(&mut state, spell, &targets);
    next(&mut state);
    assert_eq!(mana(&state, caster, color), 0);
    assert_eq!(mana(&state, caster, ManaColor::C), 0);
    let object = state.objects.get(spell);
    assert_eq!(
        (object.owner, object.controller, object.zone),
        (owner, caster, Zone::Stack)
    );
    assert!(state.engine.event_history.iter().any(|event| matches!(
        event,
        CommittedEvent::PublishedCastIdentityV1 { receipt }
            if receipt.spell == spell
                && (receipt.owner, receipt.controller) == (owner, caster)
                && receipt.origin_zone == Zone::Exile
    )));
    let [original, storm] = state.stack.as_slice() else {
        panic!("expected {name} under its Storm trigger");
    };
    assert_eq!((original.source, original.controller), (spell, caster));
    assert_eq!((storm.source, storm.controller), (spell, caster));
    (state, spell)
}

/// Plays `issue1216_storm_trigger` on until the two Storm copies wait above
/// the card, with Brain Freeze's copies aimed at the same player again.
/// Returns the game and the card.
fn issue1216_storm_copies(caster: PlayerId, name: &str) -> (GameState, ObjectId) {
    let owner = caster.opponent();
    let targets = issue1216_targets(name, owner);
    let (mut state, spell) = issue1216_storm_trigger(caster, name);
    let trigger = state.stack[1].v4.stack_item_id;

    // Only Brain Freeze's copies ask for targets, and they ask `caster`.
    let choices = 2 * targets.len();
    let mut prompts = 0;
    run_until(
        &mut state,
        |state| {
            let finalized = state
                .engine
                .event_history
                .iter()
                .filter(|event| matches!(event, CommittedEvent::StormCopyTargetsFinalizedV1 { .. }))
                .count();
            state.stack.iter().any(|item| item.is_copy)
                && finalized == choices
                && state.engine.pending_effect.is_none()
        },
        |_, decision| match decision {
            Decision::ChooseEffectTargets {
                player,
                source,
                legal_targets,
                can_finish: true,
                ..
            } if *player == caster
                && *source == spell
                && legal_targets.contains(&Target::Player(owner)) =>
            {
                prompts += 1;
                Some(Action::ChooseEffectTarget(Target::Player(owner)))
            }
            Decision::ChooseEffectTargets { .. } => panic!("{decision:?}"),
            _ => None,
        },
    );
    assert_eq!(prompts, choices, "one target choice for each copy");
    assert_eq!(state.stack.len(), 3, "two copies above the original");
    assert_eq!(state.stack[0].source, spell);
    let (casts, counts) = issue1216_casts(&state);
    assert_eq!(counts[caster.index()], 3);
    assert_eq!(counts[owner.index()], 0);
    let made: Vec<_> = casts
        .iter()
        .filter_map(|(_, event)| match event {
            CommittedEvent::StormCopiesCreatedV1 {
                trigger, copies, ..
            } => Some((*trigger, copies.clone())),
            _ => None,
        })
        .collect();
    let waiting: Vec<_> = issue1216_copies(&state)
        .iter()
        .map(|copy| copy.stack_item_id)
        .collect();
    assert_eq!(made, [(trigger, waiting)]);
    (state, spell)
}

/// Both copies belong to `caster` and are controlled by `caster`, while
/// their parent `spell` stays the opponent's card.
fn issue1216_assert_copies_are_the_casters(
    copies: &[Issue1216Copy],
    caster: PlayerId,
    name: &str,
    spell: ObjectId,
) {
    let owner = caster.opponent();
    let targets = issue1216_targets(name, owner);
    assert_eq!(copies.len(), 2, "one copy for each earlier spell");
    for copy in copies {
        assert_eq!(copy.owners, [caster; 2], "{caster:?} owns each {name} copy");
        assert_eq!(copy.controllers, [caster; 3]);
        assert_eq!(copy.parent, (spell, owner, caster));
        assert_eq!(copy.targets, targets);
        assert_eq!(
            copy.target_contracts,
            vec![StackTargetContractV4::Player(owner); targets.len()]
        );
    }
}

/// The original and both copies resolved: three times 3 life for `caster`,
/// or three cards milled from each target of the original and of `copies`.
/// The card is in its owner's graveyard. Each copy ceased to exist once and
/// is in no zone, and its record keeps its own owner and its parent's.
fn issue1216_assert_resolved(
    state: &GameState,
    caster: PlayerId,
    name: &str,
    spell: ObjectId,
    copies: &[Issue1216Copy],
) {
    let owner = caster.opponent();
    let life = if name == "Brain Freeze" { 20 } else { 29 };
    let mut targets = issue1216_targets(name, owner);
    targets.extend(copies.iter().flat_map(|copy| copy.targets.iter().copied()));
    let milled = |player: PlayerId| {
        3 * targets
            .iter()
            .filter(|target| **target == Target::Player(player))
            .count()
    };
    assert!(state.stack.is_empty());
    assert_eq!(state.players[caster.index()].life, life);
    assert_eq!(state.players[owner.index()].life, 18);
    assert_eq!(
        state.players[caster.index()].library.len(),
        13 - milled(caster)
    );
    assert_eq!(
        state.players[owner.index()].library.len(),
        12 - milled(owner)
    );
    assert_eq!(zone(state, spell), Zone::Graveyard);
    assert!(state.players[owner.index()].graveyard.contains(&spell));
    for copy in copies {
        let ceased = state
            .engine
            .event_history
            .iter()
            .filter(|event| {
                matches!(
                    event,
                    CommittedEvent::SpellCopyCeasedV1 { copy: c, stack_item_id: s }
                        if *c == copy.copy && *s == copy.stack_item_id
                )
            })
            .count();
        assert_eq!(ceased, 1);
        let held = state.players.iter().any(|seat| {
            seat.library.contains(&copy.copy)
                || seat.hand.contains(&copy.copy)
                || seat.battlefield.contains(&copy.copy)
                || seat.graveyard.contains(&copy.copy)
        }) || state.exile.contains(&copy.copy);
        assert!(!held, "a copy that left the stack is in no zone");
        let object = state.objects.get(copy.copy);
        assert_eq!(object.owner, copy.owners[0]);
        let origin = object
            .spell_copy_origin
            .expect("a ceased copy keeps its parent's record");
        assert_eq!((origin.parent, origin.parent_owner), (spell, owner));
    }
}

/// Saves `state` as JSON and loads it. The first decision after loading runs
/// the saved-game checks, so the loaded game must ask what the live one
/// asks, with the same copies, casts and state.
fn issue1216_reloaded(state: &mut GameState) -> GameState {
    let mut restored: GameState =
        serde_json::from_slice(&serde_json::to_vec(state).unwrap()).unwrap();
    assert_eq!(next(&mut restored), next(state));
    assert_eq!(issue1216_copies(&restored), issue1216_copies(state));
    assert_eq!(issue1216_casts(&restored), issue1216_casts(state));
    assert_eq!(restored.state_hash(), state.state_hash());
    restored
}

/// Resolves the stack. Only Brain Freeze may ask for the order of the cards it
/// mills.
fn issue1216_settled(state: &mut GameState, name: &str) {
    if name == "Brain Freeze" {
        settled_ordering_mills(state);
    } else {
        settled(state);
    }
}

/// P1 casts P0's `name`, the mirror of the pilfered P0 tests above.
fn issue1216_p1_casts(name: &str) {
    let (mut state, spell) = issue1216_storm_copies(P1, name);
    let copies = issue1216_copies(&state);
    issue1216_assert_copies_are_the_casters(&copies, P1, name, spell);
    issue1216_settled(&mut state, name);
    issue1216_assert_resolved(&state, P1, name, spell, &copies);
}

/// For either caster, a game saved while the copies wait loads unchanged and
/// plays on as the live game does. A game saved after they ceased to exist
/// loads unchanged too.
fn issue1216_reload_both_casters(name: &str) {
    for caster in [P0, P1] {
        let (mut state, spell) = issue1216_storm_copies(caster, name);
        let mut restored = issue1216_reloaded(&mut state);
        let copies = issue1216_copies(&restored);
        issue1216_assert_copies_are_the_casters(&copies, caster, name, spell);
        for branch in [&mut state, &mut restored] {
            issue1216_settled(branch, name);
            issue1216_assert_resolved(branch, caster, name, spell, &copies);
        }
        assert_eq!(restored.state_hash(), state.state_hash());
        let after = issue1216_reloaded(&mut restored);
        issue1216_assert_resolved(&after, caster, name, spell, &copies);
    }
}

#[test]
fn issue1216_p1_owns_the_copies_of_a_pilfered_weather_the_storm() {
    issue1216_p1_casts("Weather the Storm");
}

#[test]
fn issue1216_p1_owns_and_retargets_the_copies_of_a_pilfered_brain_freeze() {
    issue1216_p1_casts("Brain Freeze");
}

#[test]
fn issue1216_pilfered_weather_the_storm_copies_survive_a_json_reload_both_casters() {
    issue1216_reload_both_casters("Weather the Storm");
}

#[test]
fn issue1216_pilfered_brain_freeze_copies_survive_a_json_reload_both_casters() {
    issue1216_reload_both_casters("Brain Freeze");
}

/// `caster` is asked for a new target for a Brain Freeze copy: either player,
/// or none to keep its target.
fn issue1216_assert_retarget_prompt(state: &mut GameState, caster: PlayerId, spell: ObjectId) {
    let decision = next(state);
    let Decision::ChooseEffectTargets {
        player,
        source,
        legal_targets,
        can_finish: true,
        ..
    } = &decision
    else {
        panic!("{decision:?}");
    };
    assert_eq!((*player, *source), (caster, spell));
    assert_eq!(legal_targets.len(), 2);
    for seat in [P0, P1] {
        assert!(legal_targets.contains(&Target::Player(seat)));
    }
}

/// `caster` cast the opponent's Brain Freeze, both Storm copies are made and
/// the first one asks for a new target. Returns the game and the card.
fn issue1216_first_retarget_prompt(caster: PlayerId) -> (GameState, ObjectId) {
    let (mut state, spell) = issue1216_storm_trigger(caster, "Brain Freeze");
    pass_until(&mut state, |state| {
        state.stack.iter().any(|item| item.is_copy)
    });
    issue1216_assert_retarget_prompt(&mut state, caster, spell);
    assert_eq!(issue1216_copies(&state).len(), 2);
    (state, spell)
}

/// Checks the targets of the original and of both copies once the first
/// `answered` prompts are answered: copy `moved` aims at `caster` from its
/// own answer on, and everything else at the opponent, the original's
/// target. `copy_owner` owns the copies. Returns the copies.
fn issue1216_assert_aims(
    state: &GameState,
    caster: PlayerId,
    spell: ObjectId,
    moved: usize,
    answered: usize,
    copy_owner: PlayerId,
) -> Vec<Issue1216Copy> {
    let owner = caster.opponent();
    let original = &state.stack[0];
    assert_eq!((original.source, original.is_copy), (spell, false));
    assert_eq!(original.targets, [Target::Player(owner)]);
    assert_eq!(
        original.v4.target_contracts,
        [StackTargetContractV4::Player(owner)]
    );
    let copies = issue1216_copies(state);
    assert_eq!(copies.len(), 2);
    for (index, copy) in copies.iter().enumerate() {
        let aimed_at = if index == moved && index < answered {
            caster
        } else {
            owner
        };
        assert_eq!(copy.targets, [Target::Player(aimed_at)]);
        assert_eq!(
            copy.target_contracts,
            [StackTargetContractV4::Player(aimed_at)]
        );
        assert_eq!(copy.owners, [copy_owner; 2]);
        assert_eq!(copy.controllers, [caster; 3]);
        assert_eq!(copy.parent, (spell, owner, caster));
    }
    copies
}

/// From the first retarget prompt, aims copy `moved` at `caster` and keeps
/// the other copy's target, checking every target before each answer and
/// after the last. Returns the copies.
fn issue1216_aim_one_copy_at_the_caster(
    state: &mut GameState,
    caster: PlayerId,
    spell: ObjectId,
    moved: usize,
    copy_owner: PlayerId,
) -> Vec<Issue1216Copy> {
    for copy in 0..2 {
        issue1216_assert_retarget_prompt(state, caster, spell);
        issue1216_assert_aims(state, caster, spell, moved, copy, copy_owner);
        let answer = if copy == moved {
            Action::ChooseEffectTarget(Target::Player(caster))
        } else {
            Action::FinishEffectSelection
        };
        act(state, answer);
    }
    next(state);
    assert!(state.engine.pending_effect.is_none());
    assert_eq!(state.stack.len(), 3, "two copies above the original");
    issue1216_assert_aims(state, caster, spell, moved, 2, copy_owner)
}

/// The caster mills three cards for the copy aimed at them, and the opponent
/// six for the original and the other copy.
fn issue1216_assert_one_copy_milled_the_caster(
    state: &GameState,
    caster: PlayerId,
    spell: ObjectId,
    copies: &[Issue1216Copy],
) {
    issue1216_assert_resolved(state, caster, "Brain Freeze", spell, copies);
    assert_eq!(state.players[caster.index()].library.len(), 10);
    assert_eq!(state.players[caster.opponent().index()].library.len(), 6);
}

/// Aiming either copy of a pilfered Brain Freeze at the caster changes
/// neither the original nor the other copy, in play and after a reload.
#[test]
fn issue1216_aiming_one_pilfered_brain_freeze_copy_leaves_the_others() {
    for caster in [P0, P1] {
        for moved in [0, 1] {
            let (mut state, spell) = issue1216_first_retarget_prompt(caster);
            let copies =
                issue1216_aim_one_copy_at_the_caster(&mut state, caster, spell, moved, caster);
            let mut restored = issue1216_reloaded(&mut state);
            for branch in [&mut state, &mut restored] {
                settled_ordering_mills(branch);
                issue1216_assert_one_copy_milled_the_caster(branch, caster, spell, &copies);
            }
            assert_eq!(restored.state_hash(), state.state_hash());
        }
    }
}

/// A game saved before #1216 was fixed, at the first retarget prompt, loads,
/// keeps the owner it recorded for the copies, and plays to the end.
///
/// The old code also made both copies before this prompt. It wrote the card's
/// owner in two places, each copy's object and the source contract on its
/// stack row, and nothing else saved at this point names a copy's owner. So
/// that save is today's with those two owners put back.
#[test]
fn issue1216_older_save_at_the_first_retarget_prompt_keeps_its_copy_owner() {
    for caster in [P0, P1] {
        let owner = caster.opponent();
        let (mut state, spell) = issue1216_first_retarget_prompt(caster);
        let mut saved = state.clone();
        for item in saved.stack.iter_mut().filter(|item| item.is_copy) {
            saved.objects.get_mut(item.source).owner = owner;
            item.v4.source_contract.as_mut().unwrap().owner = owner;
        }
        let mut older: GameState =
            serde_json::from_slice(&serde_json::to_vec(&saved).unwrap()).unwrap();
        assert_eq!(next(&mut older), next(&mut state));
        for copy in issue1216_copies(&older) {
            assert_eq!(copy.owners, [owner; 2]);
            assert_eq!(copy.controllers, [caster; 3]);
        }

        let copies = issue1216_aim_one_copy_at_the_caster(&mut older, caster, spell, 0, owner);
        // It can be saved and loaded again while the copies wait.
        let mut again = issue1216_reloaded(&mut older);
        for branch in [&mut older, &mut again] {
            settled_ordering_mills(branch);
            issue1216_assert_one_copy_milled_the_caster(branch, caster, spell, &copies);
        }
        assert_eq!(again.state_hash(), older.state_hash());
    }
}

/// Both players' observations show each copy as its caster's, and the card
/// it copies as the opponent's, in the live game and after a reload.
#[test]
fn issue1216_both_players_see_the_caster_own_each_pilfered_storm_copy() {
    use mtg_kernel::{
        rl::{observe_v2, PlayerSeatV1},
        surface_v2::HarnessSurfaceV2,
    };

    for name in ["Weather the Storm", "Brain Freeze"] {
        for caster in [P0, P1] {
            let (mut state, spell) = issue1216_storm_copies(caster, name);
            let restored = issue1216_reloaded(&mut state);
            let seat = PlayerSeatV1::from(caster);
            let card_owner = PlayerSeatV1::from(caster.opponent());
            // Arena id, is it a copy, owner, controller, controller of the row.
            let mut expected = vec![(spell.0, false, card_owner, seat, seat)];
            for copy in issue1216_copies(&state) {
                expected.push((copy.copy.0, true, seat, seat, seat));
            }
            for world in [&state, &restored] {
                for viewer in [P0, P1] {
                    let seen = observe_v2(world, &HarnessSurfaceV2::default(), viewer, 0).unwrap();
                    let rows: Vec<_> = seen
                        .projection
                        .stack
                        .iter()
                        .map(|row| {
                            (
                                row.source.arena_id,
                                row.is_copy,
                                row.source.owner,
                                row.source.controller,
                                row.controller,
                            )
                        })
                        .collect();
                    assert_eq!(rows, expected, "{caster:?} cast {name}, {viewer:?} looks");
                }
            }
        }
    }
}

#[test]
fn carnivorous_cultivator_enters_prepared_and_its_enroot_copy_is_cast_from_exile() {
    let copies = |state: &GameState| {
        state
            .exile
            .iter()
            .copied()
            .filter(|&id| name_of(state, id) == "Enroot")
            .collect::<Vec<_>>()
    };
    let mut state = islands();
    let cultivator = put(&mut state, P0, "Carnivorous Cultivator", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::G], 1);
    cast(&mut state, cultivator, &[]);
    settled(&mut state);
    assert!(keyword(&state, cultivator, Keywords::DEATHTOUCH));
    let enroot = copies(&state);
    assert_eq!(enroot.len(), 1, "it enters prepared");
    let enroot = enroot[0];
    assert!(!castable(&mut state, enroot), "Enroot costs {{G}}");
    pool(&mut state, P0, &[ManaColor::G], 0);
    let library = state.players[0].library.len();
    cast(&mut state, enroot, &[]);
    settle_with(&mut state, |_, decision| match decision {
        Decision::ChooseEffectTargets {
            legal_targets,
            selected_count: 0,
            ..
        } => Action::ChooseEffectTarget(legal_targets[0]),
        other => first_answer(other),
    });
    assert_eq!(state.players[0].library.len(), library - 1);
    let graveyard: Vec<&str> = state.players[0]
        .graveyard
        .iter()
        .map(|&id| name_of(&state, id))
        .collect();
    assert_eq!(graveyard, vec!["Island"], "the copy ceased to exist");
    assert!(copies(&state).is_empty(), "no longer prepared");
    assert!(!state.engine.event_history.iter().any(|event| matches!(
        event,
        CommittedEvent::ZoneChange { object, from: Zone::Stack, .. } if *object == enroot
    )));

    // Combat damage to a player returns a land card from the graveyard.
    let island = state.players[0].graveyard[0];
    state.objects.get_mut(cultivator).summoning_sick = false;
    attack_with(&mut state, vec![cultivator], |_, _| None);
    assert_eq!(state.players[1].life, 18);
    assert!(hand_contains(&state, P0, island));

    // A prepared creature that leaves takes its copy with it.
    let mut state = islands();
    let cultivator = put(&mut state, P0, "Carnivorous Cultivator", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::G], 1);
    cast(&mut state, cultivator, &[]);
    settled(&mut state);
    let enroot = copies(&state)[0];
    let decay = put(&mut state, P1, "Abrupt Decay", Zone::Hand);
    opponents_main_phase(&mut state);
    pool(&mut state, P1, &[ManaColor::B, ManaColor::G], 0);
    cast(&mut state, decay, &[Target::Object(cultivator)]);
    settled(&mut state);
    assert_eq!(zone(&state, cultivator), Zone::Graveyard);
    assert!(!state.exile.contains(&enroot), "the copy ceases to exist");
}

#[test]
fn sailors_bane_ignores_prepared_spell_copies_in_exile() {
    let mut state = islands();
    let cultivator = put(&mut state, P0, "Carnivorous Cultivator", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::G], 1);
    cast(&mut state, cultivator, &[]);
    settled(&mut state);
    assert!(state
        .exile
        .iter()
        .any(|&id| name_of(&state, id) == "Enroot"));

    let bane = put(&mut state, P0, "Sailors' Bane", Zone::Hand);
    put(&mut state, P0, "Lightning Bolt", Zone::Graveyard);
    pool(&mut state, P0, &[ManaColor::U, ManaColor::U], 5);
    assert!(
        !castable(&mut state, bane),
        "the exiled copy does not reduce the cost"
    );

    put(&mut state, P0, "Grapeshot", Zone::Exile);
    assert!(
        castable(&mut state, bane),
        "an exiled sorcery card reduces the cost"
    );
    cast(&mut state, bane, &[]);
    settled(&mut state);
    assert_eq!(zone(&state, bane), Zone::Battlefield);
}

#[test]
fn prepared_spell_copies_cease_when_removed_from_the_stack() {
    for (caster, response, colors, generic) in [
        (P0, "Counterspell", [ManaColor::U, ManaColor::U], 0),
        (P0, "No More Lies", [ManaColor::W, ManaColor::U], 0),
        (P0, "Mindbreak Trap", [ManaColor::U, ManaColor::U], 2),
        (P1, "Counterspell", [ManaColor::U, ManaColor::U], 0),
    ] {
        let mut state = islands();
        let cultivator = put(&mut state, P0, "Carnivorous Cultivator", Zone::Hand);
        let response = put(&mut state, caster.opponent(), response, Zone::Hand);
        pool(&mut state, P0, &[ManaColor::G], 1);
        cast(&mut state, cultivator, &[]);
        settled(&mut state);
        let enroot = *state
            .exile
            .iter()
            .find(|&&id| name_of(&state, id) == "Enroot")
            .expect("prepared Enroot copy");

        if caster == P1 {
            // A control change moves the permission to the new controller,
            // while the generated spell's owner remains its original creator.
            state.players[0].battlefield.retain(|&id| id != cultivator);
            state.players[1].battlefield.push(cultivator);
            state.objects.get_mut(cultivator).controller = P1;
            state.active_player = P1;
            state.priority_player = P1;
            mtg_kernel::event::propose_and_commit(
                &mut state,
                mtg_kernel::event::ProposedEvent::mana_add(caster, vec![ManaColor::G]),
            );
            assert!(mtg_kernel::trigger::collect_and_process(&mut state).is_empty());
        } else {
            pool(&mut state, caster, &[ManaColor::G], 0);
        }
        let library = state.players[caster.index()].library.len();
        cast(&mut state, enroot, &[]);
        next(&mut state);
        assert_eq!(state.objects.get(enroot).owner, P0);
        let cast_id = state.stack.last().unwrap().v4.stack_item_id;
        assert_eq!(
            state.players[caster.index()].spells_cast_this_turn,
            1 + u16::from(caster == P0),
        );
        let mut stripped = state.clone();
        assert_eq!(stripped.stack.pop().unwrap().source, enroot);
        let mut stripped = serde_json::from_slice(&serde_json::to_vec(&stripped).unwrap()).unwrap();
        assert!(engine::step(&mut stripped, Action::Pass)
            .unwrap_err()
            .contains("physical stack source has no spell row"));
        assert!(matches!(
            engine::advance_until_decision(&mut stripped),
            Decision::Halted { mechanic: engine::UnsupportedMechanic::InvalidEffectContinuation, source }
                if source == enroot
        ));

        act(&mut state, Action::Pass);
        pool(&mut state, caster.opponent(), &colors, generic);
        cast(&mut state, response, &[Target::Object(enroot)]);
        settle_first(&mut state);

        assert_eq!(state.players[caster.index()].library.len(), library);
        assert!(state
            .players
            .iter()
            .all(|player| !player.graveyard.contains(&enroot)));
        assert!(!state.exile.contains(&enroot));
        assert!(state.stack.is_empty());
        assert!(state.engine.event_history.iter().any(|event| matches!(
            event,
            CommittedEvent::SpellCast { spell, controller } if *spell == enroot && *controller == caster
        )));
        assert!(!state.engine.event_history.iter().any(|event| matches!(
            event,
            CommittedEvent::ZoneChange { object, from: Zone::Stack, .. } if *object == enroot
        )));
        let prepare = &state.eternal_v1.as_ref().unwrap().e7b;
        assert!(prepare.prepared.is_empty());
        assert!(prepare.prepare_copies.is_empty());

        let mut without_departure = state.clone();
        let history = &mut without_departure.engine.event_history;
        let before = history.len();
        history.retain(|event| {
            !matches!(event, CommittedEvent::PrepareCopyCeasedV1 { stack_item_id } if *stack_item_id == cast_id)
        });
        assert_eq!(history.len() + 1, before);
        let history = &without_departure.engine.event_history;
        // Pin the old cast/departure layout independently of arena and
        // catalog numbering. The genuine cast is present and the arena
        // object still carries Stack, but no departure proof survives.
        let source = without_departure.objects.get(enroot);
        let projection = serde_json::json!([
            name_of(&without_departure, enroot),
            source.zone,
            source.zone_change_count,
            without_departure.stack.len(),
            without_departure.eternal_v1.as_ref().unwrap().e7b.prepare_copies.len(),
            history.iter().filter(|event| matches!(event,
                CommittedEvent::PublishedCastIdentityV1 { receipt } if receipt.stack_item_id == cast_id
            )).count(),
            history.iter().filter(|event| matches!(event, CommittedEvent::PrepareCopyCeasedV1 {
                stack_item_id
            } if *stack_item_id == cast_id)).count(),
        ]);
        assert_eq!(
            projection,
            serde_json::json!(["Enroot", "Stack", 1, 0, 0, 1, 0]),
        );
        let mut without_departure =
            serde_json::from_slice(&serde_json::to_vec(&without_departure).unwrap()).unwrap();
        assert_eq!(next(&mut without_departure), next(&mut state.clone()));

        let mut restored = serde_json::from_slice(&serde_json::to_vec(&state).unwrap()).unwrap();
        assert_eq!(next(&mut restored), next(&mut state));
        assert_eq!(restored, state);
    }
}

// ---- Removal and graveyard hate ---------------------------------------------------

#[test]
fn abrupt_decay_destroys_a_nonland_permanent_with_mana_value_three_or_less() {
    let mut state = islands();
    let decay = put(&mut state, P0, "Abrupt Decay", Zone::Hand);
    let strix = put(&mut state, P1, "Baleful Strix", Zone::Battlefield);
    let regent = put(&mut state, P1, "Murktide Regent", Zone::Battlefield);
    let land = put(&mut state, P1, "Island", Zone::Battlefield);
    pool(&mut state, P0, &[ManaColor::B, ManaColor::G], 0);
    act(&mut state, Action::CastSpell(decay));
    match next(&mut state) {
        Decision::ChooseTargets { legal_targets, .. } => {
            assert!(legal_targets.contains(&Target::Object(strix)));
            assert!(!legal_targets.contains(&Target::Object(regent)));
            assert!(!legal_targets.contains(&Target::Object(land)));
            act(&mut state, Action::ChooseTarget(Target::Object(strix)));
        }
        other => panic!("{other:?}"),
    }
    settled(&mut state);
    assert_eq!(zone(&state, strix), Zone::Graveyard);
}

#[test]
fn assassins_trophy_destroys_and_its_controller_may_search_a_basic_land() {
    let mut state = game(&["Forest", "Island", "Island"]);
    let forest = state.players[1].library[0];
    let trophy = put(&mut state, P0, "Assassin's Trophy", Zone::Hand);
    let strix = put(&mut state, P1, "Baleful Strix", Zone::Battlefield);
    pool(&mut state, P0, &[ManaColor::B, ManaColor::G], 0);
    cast(&mut state, trophy, &[Target::Object(strix)]);
    let mut searched = false;
    settle_with(&mut state, |_, decision| match decision {
        Decision::ChooseEffectOption { player, .. } => {
            assert_eq!(player, P1, "the permanent's controller chooses to search");
            Action::ChooseEffectOption(1)
        }
        Decision::ChooseEffectTargets {
            player,
            legal_targets,
            selected_count: 0,
            ..
        } => {
            assert_eq!(player, P1);
            assert!(legal_targets.contains(&Target::Object(forest)));
            searched = true;
            Action::ChooseEffectTarget(Target::Object(forest))
        }
        Decision::ChooseEffectTargets { .. } => Action::FinishEffectSelection,
        other => first_answer(other),
    });
    assert!(searched);
    assert_eq!(zone(&state, strix), Zone::Graveyard);
    assert_eq!(zone(&state, forest), Zone::Battlefield);
    assert!(!state.objects.get(forest).tapped);
    assert_eq!(state.objects.get(forest).controller, P1);

    // Declining searches nothing and does not shuffle.
    let mut state = game(&["Forest", "Island", "Island"]);
    let before = state.players[1].library.clone();
    let trophy = put(&mut state, P0, "Assassin's Trophy", Zone::Hand);
    let strix = put(&mut state, P1, "Baleful Strix", Zone::Battlefield);
    pool(&mut state, P0, &[ManaColor::B, ManaColor::G], 0);
    cast(&mut state, trophy, &[Target::Object(strix)]);
    match settle(&mut state) {
        Some(Decision::ChooseEffectOption {
            player,
            option_count: 2,
            ..
        }) => assert_eq!(player, P1),
        other => panic!("expected the choice to search, got {other:?}"),
    }
    act(&mut state, Action::ChooseEffectOption(0));
    settled(&mut state);
    assert_eq!(zone(&state, strix), Zone::Graveyard);
    assert_eq!(state.players[1].library, before);
}

#[test]
fn chain_of_vapor_bounces_and_its_controller_may_sacrifice_a_land_to_copy_it() {
    let mut state = islands();
    let chain = put(&mut state, P0, "Chain of Vapor", Zone::Hand);
    let strix = put(&mut state, P1, "Baleful Strix", Zone::Battlefield);
    let regent = put(&mut state, P1, "Murktide Regent", Zone::Battlefield);
    let mine = put(&mut state, P0, "Delver of Secrets", Zone::Battlefield);
    let land = put(&mut state, P1, "Island", Zone::Battlefield);
    pool(&mut state, P0, &[ManaColor::U], 0);
    cast(&mut state, chain, &[Target::Object(strix)]);
    settle_with(&mut state, |_, decision| match decision {
        // P1 sacrifices its Island and copies the spell onto P0's Delver.
        Decision::ChooseEffectTargets {
            player: P1,
            legal_targets,
            selected_count: 0,
            ..
        } if legal_targets.contains(&Target::Object(land)) => {
            Action::ChooseEffectTarget(Target::Object(land))
        }
        Decision::ChooseEffectTargets {
            player: P1,
            legal_targets,
            selected_count: 0,
            ..
        } if legal_targets.contains(&Target::Object(mine)) => {
            Action::ChooseEffectTarget(Target::Object(mine))
        }
        Decision::ChooseEffectTargets { .. } => Action::FinishEffectSelection,
        other => first_answer(other),
    });
    assert!(hand_contains(&state, P1, strix));
    assert_eq!(zone(&state, land), Zone::Graveyard);
    assert!(hand_contains(&state, P0, mine), "the copy returned it");
    assert_eq!(zone(&state, regent), Zone::Battlefield);
}

/// Two links: P1's copy returns P0's Delver, and P0 then sacrifices a land
/// to copy the copy onto P1's Murktide Regent. Every copy names the chain's
/// root, and the second is made while the first resolves, so the first
/// ceases after the second exists. A save after both ceased restores.
#[test]
fn chain_of_vapor_copied_twice_restores_after_both_copies_cease() {
    let mut state = islands();
    let chain = put(&mut state, P0, "Chain of Vapor", Zone::Hand);
    let strix = put(&mut state, P1, "Baleful Strix", Zone::Battlefield);
    let regent = put(&mut state, P1, "Murktide Regent", Zone::Battlefield);
    let mine = put(&mut state, P0, "Delver of Secrets", Zone::Battlefield);
    let land = put(&mut state, P1, "Island", Zone::Battlefield);
    let my_land = put(&mut state, P0, "Island", Zone::Battlefield);
    pool(&mut state, P0, &[ManaColor::U], 0);
    cast(&mut state, chain, &[Target::Object(strix)]);
    settle_with(&mut state, |_, decision| match decision {
        Decision::ChooseEffectTargets {
            player: P1,
            legal_targets,
            selected_count: 0,
            ..
        } if legal_targets.contains(&Target::Object(land)) => {
            Action::ChooseEffectTarget(Target::Object(land))
        }
        Decision::ChooseEffectTargets {
            player: P1,
            legal_targets,
            selected_count: 0,
            ..
        } if legal_targets.contains(&Target::Object(mine)) => {
            Action::ChooseEffectTarget(Target::Object(mine))
        }
        Decision::ChooseEffectTargets {
            player: P0,
            legal_targets,
            selected_count: 0,
            ..
        } if legal_targets.contains(&Target::Object(my_land)) => {
            Action::ChooseEffectTarget(Target::Object(my_land))
        }
        Decision::ChooseEffectTargets {
            player: P0,
            legal_targets,
            selected_count: 0,
            ..
        } if legal_targets.contains(&Target::Object(regent)) => {
            Action::ChooseEffectTarget(Target::Object(regent))
        }
        Decision::ChooseEffectTargets { .. } => Action::FinishEffectSelection,
        other => first_answer(other),
    });
    assert!(hand_contains(&state, P1, strix));
    assert!(hand_contains(&state, P0, mine));
    assert!(
        hand_contains(&state, P1, regent),
        "the second copy returned it"
    );
    assert_eq!(zone(&state, land), Zone::Graveyard);
    assert_eq!(zone(&state, my_land), Zone::Graveyard);
    let copies: Vec<ObjectId> = state
        .objects
        .iter()
        .filter(|(_, object)| object.spell_copy_origin.is_some_and(|o| o.parent == chain))
        .map(|(id, _)| id)
        .collect();
    assert_eq!(copies.len(), 2, "both copies name the chain's root");
    let mut restored: GameState =
        serde_json::from_str(&serde_json::to_string(&state).unwrap()).unwrap();
    let decision = engine::advance_until_decision(&mut restored);
    assert!(!matches!(decision, Decision::Halted { .. }), "{decision:?}");
}

fn continue_chain_of_vapor(
    state: &mut GameState,
    resolving: ObjectId,
    player: PlayerId,
    land: ObjectId,
    target: ObjectId,
) -> ObjectId {
    for choice in [land, target] {
        assert!(matches!(
            settle(state),
            Some(Decision::ChooseEffectTargets { player: chooser, source, legal_targets, .. })
                if chooser == player && source == resolving && legal_targets.contains(&Target::Object(choice))
        ));
        act(state, Action::ChooseEffectTarget(Target::Object(choice)));
    }
    priority(state);
    assert_eq!(zone(state, land), Zone::Graveyard);
    assert!(state.engine.event_history.iter().any(|event| matches!(
        event,
        CommittedEvent::Sacrificed { object, controller_before, .. }
            if *object == land && *controller_before == player
    )));
    let copy = state.stack.last().expect("continued Chain of Vapor");
    assert!(copy.is_copy);
    assert_eq!(name_of(state, copy.source), "Chain of Vapor");
    assert_eq!(copy.controller, player);
    assert_eq!(state.objects.get(copy.source).owner, player);
    assert_eq!(copy.v4.source_contract.unwrap().owner, player);
    assert_eq!(copy.targets, [Target::Object(target)]);
    copy.source
}

fn lutri_chain_of_vapor(counter_a: bool) {
    let ceased = |state: &GameState, id: ObjectId| {
        state.engine.event_history.iter().any(|event| {
            matches!(
                event, CommittedEvent::SpellCopyCeasedV1 { copy, .. } if *copy == id
            )
        })
    };
    let mut state = islands();
    let chain = put(&mut state, P0, "Chain of Vapor", Zone::Hand);
    let strix = put(&mut state, P1, "Baleful Strix", Zone::Battlefield);
    let delver = put(&mut state, P0, "Delver of Secrets", Zone::Battlefield);
    let their_land = put(&mut state, P1, "Island", Zone::Battlefield);
    let my_land = put(&mut state, P0, "Island", Zone::Battlefield);
    let lutri = put(&mut state, P1, "Lutri, the Spellchaser", Zone::Hand);
    let counter = counter_a.then(|| put(&mut state, P0, "Counterspell", Zone::Hand));
    pool(&mut state, P0, &[ManaColor::U; 3], 0);
    pool(&mut state, P1, &[ManaColor::U; 2], 1);

    // P1 makes A, then flashes in Lutri to copy A before it resolves.
    cast(&mut state, chain, &[Target::Object(strix)]);
    let a = continue_chain_of_vapor(&mut state, chain, P1, their_land, delver);
    assert!(hand_contains(&state, P1, strix));
    let origin_a = state.objects.get(a).spell_copy_origin.unwrap();
    assert_eq!(origin_a.parent, chain);
    assert_eq!(origin_a.parent_owner, P0);
    assert!(!origin_a.parent_was_copy);
    act(&mut state, Action::Pass);
    cast(&mut state, lutri, &[]);
    assert!(matches!(
        settle(&mut state),
        Some(Decision::ChooseTargets { player: P1, spell, legal_targets, .. })
            if spell == lutri && legal_targets == [Target::Object(a)]
    ));
    act(&mut state, Action::ChooseTarget(Target::Object(a)));
    assert!(matches!(
        settle(&mut state),
        Some(Decision::ChooseEffectOption { player: P1, source, .. }) if source == lutri
    ));
    act(&mut state, Action::ChooseEffectOption(0)); // B keeps A's target.
    priority(&mut state);
    let [lower, upper] = state.stack.as_slice() else {
        panic!("expected A and Lutri's copy B");
    };
    assert_eq!(lower.source, a);
    assert!(upper.is_copy);
    assert_eq!(upper.controller, P1);
    assert_eq!(upper.targets, [Target::Object(delver)]);
    let b = upper.source;
    let origin_b = state.objects.get(b).spell_copy_origin.unwrap();
    assert_eq!(origin_b.parent, a);
    assert_eq!(origin_b.parent_owner, P1);
    assert!(origin_b.parent_was_copy);

    if let Some(counter) = counter {
        // Inheriting B's origin would now name a copy that ceased before C existed.
        cast(&mut state, counter, &[Target::Object(a)]);
        act(&mut state, Action::Pass);
        act(&mut state, Action::Pass);
        priority(&mut state);
        assert!(matches!(state.stack.as_slice(), [item] if item.source == b));
        assert!(ceased(&state, a));
    }

    // B returns Delver. P0 sacrifices an Island to make C targeting Lutri.
    let c = continue_chain_of_vapor(&mut state, b, P0, my_land, lutri);
    assert!(hand_contains(&state, P0, delver));
    assert_eq!(zone(&state, lutri), Zone::Battlefield);
    let origin_c = state.objects.get(c).spell_copy_origin.unwrap();
    assert_eq!(origin_c.parent, b);
    assert!(origin_c.parent_was_copy);
    assert_eq!(origin_c.parent_controller, P1);
    assert_eq!(origin_c.parent_owner, P1);
    assert!(state.engine.event_history.iter().any(|event| matches!(
        event, CommittedEvent::SpellCopyCreatedV1 { copy, origin, .. }
            if *copy == c && *origin == origin_c
    )));

    let mut live: GameState = serde_json::from_slice(&serde_json::to_vec(&state).unwrap()).unwrap();
    priority(&mut live);
    assert_eq!(live.stack, state.stack);
    assert_eq!(live.stack.iter().any(|item| item.source == a), !counter_a);
    assert!(ceased(&live, b));
    assert!(!ceased(&live, c));
    settled(&mut live);
    assert!(hand_contains(&live, P1, lutri));
    let mut done: GameState = serde_json::from_slice(&serde_json::to_vec(&live).unwrap()).unwrap();
    priority(&mut done);
    assert!(done.stack.is_empty());
    assert_eq!(done.objects.get(c).spell_copy_origin, Some(origin_c));
    assert_eq!(done.objects.get(c).owner, P0);
    assert!(ceased(&done, c));
}

#[test]
fn chain_of_vapor_continues_from_lutris_copy_of_a_copy() {
    lutri_chain_of_vapor(false);
}

#[test]
fn chain_of_vapor_continues_from_lutris_copy_after_the_lower_copy_is_countered() {
    lutri_chain_of_vapor(true);
}

#[test]
fn noxious_revival_puts_a_graveyard_card_on_top_of_its_owners_library() {
    let mut state = islands();
    let revival = put(&mut state, P0, "Noxious Revival", Zone::Hand);
    let bolt = put(&mut state, P1, "Lightning Bolt", Zone::Graveyard);
    // {G/P}: two life instead of green mana.
    cast(&mut state, revival, &[Target::Object(bolt)]);
    settle_first(&mut state);
    assert_eq!(state.players[1].library.first(), Some(&bolt));
    assert_eq!(state.players[0].life, 18);
}

#[test]
fn deathrite_shaman_exiles_graveyard_cards_for_mana_drain_and_life() {
    let mut state = islands();
    let shaman = put(&mut state, P0, "Deathrite Shaman", Zone::Battlefield);
    let land = put(&mut state, P1, "Island", Zone::Graveyard);
    activate(&mut state, shaman, 0, &[Target::Object(land)]);
    settle_picking(&mut state, 4, None);
    assert_eq!(zone(&state, land), Zone::Exile);
    assert_eq!(mana(&state, P0, ManaColor::G), 1);

    let mut state = islands();
    let shaman = put(&mut state, P0, "Deathrite Shaman", Zone::Battlefield);
    let bolt = put(&mut state, P1, "Lightning Bolt", Zone::Graveyard);
    pool(&mut state, P0, &[ManaColor::B], 0);
    activate(&mut state, shaman, 1, &[Target::Object(bolt)]);
    settled(&mut state);
    assert_eq!(zone(&state, bolt), Zone::Exile);
    assert_eq!(state.players[1].life, 18);

    let mut state = islands();
    let shaman = put(&mut state, P0, "Deathrite Shaman", Zone::Battlefield);
    let delver = put(&mut state, P1, "Delver of Secrets", Zone::Graveyard);
    pool(&mut state, P0, &[ManaColor::G], 0);
    activate(&mut state, shaman, 2, &[Target::Object(delver)]);
    settled(&mut state);
    assert_eq!(zone(&state, delver), Zone::Exile);
    assert_eq!(state.players[0].life, 22);
}

#[test]
fn demonic_consultation_exiles_six_then_finds_the_named_card() {
    let mut library = vec!["Island"; 8];
    library.push("Lightning Bolt");
    library.extend(["Island"; 3]);
    let mut state = game(&library);
    let bolt = state.players[0].library[8];
    let consultation = put(&mut state, P0, "Demonic Consultation", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::B], 0);
    cast(&mut state, consultation, &[]);
    // Name "Lightning Bolt": the letter group, then the name within it.
    let bolt_id = id("Lightning Bolt");
    let groups = mtg_kernel::eternal_vintage_v1::nameable_definitions();
    let group = groups
        .iter()
        .position(|ids| ids.contains(&bolt_id))
        .unwrap();
    let within = groups[group]
        .iter()
        .position(|&named| named == bolt_id)
        .unwrap();
    let mut answers = vec![group, within].into_iter();
    settle_with(&mut state, |_, decision| match decision {
        Decision::ChooseEffectOption { .. } => {
            Action::ChooseEffectOption(u16::try_from(answers.next().unwrap()).unwrap())
        }
        other => first_answer(other),
    });
    assert!(hand_contains(&state, P0, bolt));
    assert_eq!(state.exile.len(), 8, "six, then two more revealed");
    assert_eq!(state.players[0].library.len(), 3);
}

#[test]
fn collector_ouphe_stops_artifact_abilities_including_mana_abilities() {
    let mut state = islands();
    let ring = put(&mut state, P0, "Sol Ring", Zone::Battlefield);
    put(&mut state, P1, "Collector Ouphe", Zone::Battlefield);
    next(&mut state);
    assert!(engine::step(&mut state, Action::ActivateManaAbility(ring)).is_err());
}

#[test]
fn phyrexian_revoker_names_a_nonland_card_whose_abilities_cant_be_activated() {
    let mut state = islands();
    let ring = put(&mut state, P1, "Sol Ring", Zone::Battlefield);
    let revoker = put(&mut state, P0, "Phyrexian Revoker", Zone::Hand);
    pool(&mut state, P0, &[], 2);
    cast(&mut state, revoker, &[]);
    let ring_id = id("Sol Ring");
    settle_with(&mut state, |state, decision| match decision {
        Decision::ChooseEffectOption { .. } => {
            let options = mtg_kernel::eternal_lurrus_v1::needle_name_options(state, P0)
                .into_iter()
                .filter(|&named| !CARD_DEFS[named as usize].is_land)
                .collect::<Vec<_>>();
            let index = options.iter().position(|&named| named == ring_id).unwrap();
            Action::ChooseEffectOption(u16::try_from(index).unwrap())
        }
        other => first_answer(other),
    });
    assert_eq!(
        mtg_kernel::eternal_vintage_e7b_v1::statics::revoker_name(&state, revoker),
        Some(ring_id)
    );
    opponents_main_phase(&mut state);
    next(&mut state);
    assert!(engine::step(&mut state, Action::ActivateManaAbility(ring)).is_err());
}

// ---- Statics ----------------------------------------------------------------------

#[test]
fn thorn_of_amethyst_and_lodestone_golem_tax_spells_by_type() {
    // Thorn of Amethyst: noncreature spells cost {1} more.
    let mut state = islands();
    put(&mut state, P1, "Thorn of Amethyst", Zone::Battlefield);
    let bolt = put(&mut state, P0, "Lightning Bolt", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::R], 0);
    assert!(!castable(&mut state, bolt), "red plus one");
    pool(&mut state, P0, &[], 1);
    assert!(castable(&mut state, bolt));
    let mut state = islands();
    put(&mut state, P1, "Thorn of Amethyst", Zone::Battlefield);
    let delver = put(&mut state, P0, "Delver of Secrets", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::U], 0);
    assert!(castable(&mut state, delver), "creatures are untaxed");

    // Lodestone Golem: nonartifact spells cost {1} more.
    let mut state = islands();
    put(&mut state, P1, "Lodestone Golem", Zone::Battlefield);
    let delver = put(&mut state, P0, "Delver of Secrets", Zone::Hand);
    let ring = put(&mut state, P0, "Sol Ring", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::U], 0);
    assert!(!castable(&mut state, delver), "blue plus one");
    assert!(castable(&mut state, ring), "artifacts are untaxed");
}

#[test]
fn torpor_orb_stops_creature_entry_triggers() {
    let mut state = islands();
    put(&mut state, P1, "Torpor Orb", Zone::Battlefield);
    let inspector = put(&mut state, P0, "Thraben Inspector", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::W], 0);
    cast(&mut state, inspector, &[]);
    settled(&mut state);
    assert_eq!(zone(&state, inspector), Zone::Battlefield);
    assert!(controls(&state, P0, "Clue Token").is_empty(), "no trigger");
    // Noncreature permanents still trigger.
    let bauble = put(&mut state, P0, "Mishra's Bauble", Zone::Hand);
    cast(&mut state, bauble, &[]);
    settled(&mut state);
    assert_eq!(zone(&state, bauble), Zone::Battlefield);
}

#[test]
fn karn_argent_defender_stops_artifact_and_creature_entry_triggers() {
    let mut state = islands();
    put(&mut state, P1, "Karn, Argent Defender", Zone::Battlefield);
    let inspector = put(&mut state, P0, "Thraben Inspector", Zone::Hand);
    let strix = put(&mut state, P0, "Baleful Strix", Zone::Hand);
    pool(
        &mut state,
        P0,
        &[ManaColor::W, ManaColor::U, ManaColor::B],
        0,
    );
    cast(&mut state, inspector, &[]);
    settled(&mut state);
    cast(&mut state, strix, &[]);
    settled(&mut state);
    assert!(controls(&state, P0, "Clue Token").is_empty());
    assert!(state.players[0].hand.is_empty(), "Strix drew nothing");
    assert_eq!(
        power_toughness(&state, controls(&state, P1, "Karn, Argent Defender")[0]),
        (1, 3)
    );
}

#[test]
fn crucible_of_worlds_plays_lands_from_the_graveyard() {
    let mut state = islands();
    put(&mut state, P0, "Crucible of Worlds", Zone::Battlefield);
    let land = put(&mut state, P0, "Bayou", Zone::Graveyard);
    next(&mut state);
    act(&mut state, Action::PlayLand(land));
    assert_eq!(zone(&state, land), Zone::Battlefield);

    let mut state = islands();
    let land = put(&mut state, P0, "Bayou", Zone::Graveyard);
    next(&mut state);
    assert!(engine::step(&mut state, Action::PlayLand(land)).is_err());
}

#[test]
fn stonecoil_serpent_enters_with_x_counters_and_has_protection_from_multicolored() {
    let mut state = islands();
    let serpent = put(&mut state, P0, "Stonecoil Serpent", Zone::Hand);
    pool(&mut state, P0, &[], 3);
    cast(&mut state, serpent, &[]);
    settle_with(&mut state, |_, decision| match decision {
        // X: the largest payable value.
        Decision::ChooseEffectOption { option_count, .. } => {
            Action::ChooseEffectOption(option_count - 1)
        }
        other => first_answer(other),
    });
    assert_eq!(zone(&state, serpent), Zone::Battlefield);
    assert_eq!(power_toughness(&state, serpent), (3, 3));
    // Multicolored sources can't target it; a monocolored one can.
    let ring = put(&mut state, P0, "Sol Ring", Zone::Battlefield);
    let decay = put(&mut state, P1, "Abrupt Decay", Zone::Hand);
    let bolt = put(&mut state, P1, "Lightning Bolt", Zone::Hand);
    opponents_main_phase(&mut state);
    pool(
        &mut state,
        P1,
        &[ManaColor::B, ManaColor::G, ManaColor::R],
        0,
    );
    let mut probe = state.clone();
    act(&mut probe, Action::CastSpell(decay));
    match next(&mut probe) {
        Decision::ChooseTargets { legal_targets, .. } => {
            assert!(legal_targets.contains(&Target::Object(ring)));
            assert!(!legal_targets.contains(&Target::Object(serpent)));
        }
        other => panic!("{other:?}"),
    }
    act(&mut state, Action::CastSpell(bolt));
    match next(&mut state) {
        Decision::ChooseTargets { legal_targets, .. } => {
            assert!(legal_targets.contains(&Target::Object(serpent)));
        }
        other => panic!("{other:?}"),
    }
}

// ---- Planeswalkers ----------------------------------------------------------------

#[test]
fn dack_fayden_loots_steals_artifacts_and_its_emblem_steals_targets() {
    let mut state = islands();
    let dack = put(&mut state, P0, "Dack Fayden", Zone::Hand);
    let ring = put(&mut state, P1, "Sol Ring", Zone::Battlefield);
    pool(&mut state, P0, &[ManaColor::U, ManaColor::R], 1);
    cast(&mut state, dack, &[]);
    settled(&mut state);
    assert_eq!(loyalty(&state, dack), Some(3));
    activate(&mut state, dack, 1, &[Target::Object(ring)]);
    settled(&mut state);
    assert_eq!(state.objects.get(ring).controller, P0);
    assert_eq!(loyalty(&state, dack), Some(1));

    to_main(&mut state, P0);
    let before = state.players[0].hand.len();
    activate(&mut state, dack, 0, &[Target::Player(P0)]);
    settle_first(&mut state);
    assert_eq!(state.players[0].hand.len(), before, "draw two, discard two");
    assert_eq!(loyalty(&state, dack), Some(2));

    // The -6 emblem.
    let mut state = islands();
    let dack = put(&mut state, P0, "Dack Fayden", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::U, ManaColor::R], 1);
    cast(&mut state, dack, &[]);
    settled(&mut state);
    mtg_kernel::planeswalker_v1::change_loyalty(&mut state, dack, 3);
    activate(&mut state, dack, 2, &[]);
    settled(&mut state);
    let angler = put(&mut state, P1, "Gurmag Angler", Zone::Battlefield);
    let bolt = put(&mut state, P0, "Lightning Bolt", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::R], 0);
    cast(&mut state, bolt, &[Target::Object(angler)]);
    // The emblem's trigger resolves first; the 5/5 survives the Bolt.
    settled(&mut state);
    assert_eq!(zone(&state, angler), Zone::Battlefield);
    assert_eq!(state.objects.get(angler).controller, P0);
}

#[test]
fn wrenn_and_six_returns_lands_pings_and_makes_an_emblem() {
    let mut state = islands();
    let wrenn = put(&mut state, P0, "Wrenn and Six", Zone::Hand);
    let land = put(&mut state, P0, "Bayou", Zone::Graveyard);
    pool(&mut state, P0, &[ManaColor::R, ManaColor::G], 0);
    cast(&mut state, wrenn, &[]);
    settled(&mut state);
    activate(&mut state, wrenn, 0, &[Target::Object(land)]);
    settled(&mut state);
    assert!(hand_contains(&state, P0, land));
    assert_eq!(loyalty(&state, wrenn), Some(4));

    to_main(&mut state, P0);
    let delver = put(&mut state, P1, "Delver of Secrets", Zone::Battlefield);
    activate(&mut state, wrenn, 1, &[Target::Object(delver)]);
    settled(&mut state);
    assert_eq!(zone(&state, delver), Zone::Graveyard);
    assert_eq!(loyalty(&state, wrenn), Some(3));
}

#[test]
fn wrenn_and_six_emblem_gives_graveyard_instants_and_sorceries_retrace() {
    let mut state = islands();
    let wrenn = put(&mut state, P0, "Wrenn and Six", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::R, ManaColor::G], 0);
    cast(&mut state, wrenn, &[]);
    settled(&mut state);
    mtg_kernel::planeswalker_v1::change_loyalty(&mut state, wrenn, 4);
    activate(&mut state, wrenn, 2, &[]);
    settled(&mut state);
    assert_eq!(zone(&state, wrenn), Zone::Graveyard, "no loyalty left");

    let bolt = put(&mut state, P0, "Lightning Bolt", Zone::Graveyard);
    pool(&mut state, P0, &[ManaColor::R], 0);
    assert!(!castable(&mut state, bolt), "no land card to discard");
    let delver = put(&mut state, P0, "Delver of Secrets", Zone::Hand);
    assert!(!castable(&mut state, bolt), "a nonland card can't pay");
    let island = put(&mut state, P0, "Island", Zone::Hand);
    let bayou = put(&mut state, P0, "Bayou", Zone::Hand);
    cast(&mut state, bolt, &[Target::Player(P1)]);
    match next(&mut state) {
        Decision::ChooseCostTargets { candidates, .. } => {
            assert!(candidates.contains(&island) && candidates.contains(&bayou));
            assert!(!candidates.contains(&delver));
        }
        other => panic!("{other:?}"),
    }
    act(&mut state, Action::ChooseCostTarget(bayou));
    settled(&mut state);
    assert_eq!(zone(&state, bayou), Zone::Graveyard, "discarded");
    assert!(hand_contains(&state, P0, island) && hand_contains(&state, P0, delver));
    assert_eq!(state.players[1].life, 17);
    assert_eq!(
        zone(&state, bolt),
        Zone::Graveyard,
        "a retraced card returns"
    );
    pool(&mut state, P0, &[ManaColor::R], 0);
    assert!(castable(&mut state, bolt), "and may be cast again");
}

#[test]
fn minsc_and_boo_make_boo_grow_it_and_fling_it() {
    let mut state = game(&["Island"; 10]);
    let minsc = put(&mut state, P0, "Minsc & Boo, Timeless Heroes", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::R, ManaColor::G], 2);
    cast(&mut state, minsc, &[]);
    settle_picking(&mut state, 1, None);
    let boo = controls(&state, P0, "Boo Token");
    assert_eq!(boo.len(), 1);
    let boo = boo[0];
    assert!(keyword(&state, boo, Keywords::TRAMPLE) && keyword(&state, boo, Keywords::HASTE));
    activate(&mut state, minsc, 0, &[Target::Object(boo)]);
    settled(&mut state);
    assert_eq!(power_toughness(&state, boo), (4, 4));
    assert_eq!(loyalty(&state, minsc), Some(4));

    // -2: sacrifice Boo (a Hamster): 4 damage to P1 and draw four.
    to_main(&mut state, P0);
    let hand = state.players[0].hand.len();
    activate(&mut state, minsc, 1, &[]);
    settle_with(&mut state, |_, decision| match decision {
        Decision::ChooseEffectOption { .. } => Action::ChooseEffectOption(0),
        Decision::ChooseEffectTargets { legal_targets, .. } => {
            Action::ChooseEffectTarget(legal_targets[0])
        }
        Decision::ChooseTargets { .. } => Action::ChooseTarget(Target::Player(P1)),
        other => first_answer(other),
    });
    assert_eq!(state.players[1].life, 16);
    assert_eq!(state.players[0].hand.len(), hand + 4);
}

#[test]
fn departed_minsc_damage_keeps_the_soul_scar_and_hallow_choices_after_restore() {
    let mut state = islands();
    let mage = put(&mut state, P0, "Soul-Scar Mage", Zone::Battlefield);
    let victim = put(&mut state, P1, "Wall of Blossoms", Zone::Battlefield);
    let minsc = put(&mut state, P0, "Minsc & Boo, Timeless Heroes", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::R, ManaColor::G], 2);
    cast(&mut state, minsc, &[]);
    let hallow = put(&mut state, P0, "Hallow", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::W], 0);
    cast(&mut state, hallow, &[Target::Object(minsc)]);
    settle_picking(&mut state, 1, None);
    let [boo] = controls(&state, P0, "Boo Token").try_into().unwrap();
    assert_eq!(power_toughness(&state, boo), (1, 1));
    let damage_source_generation = state.objects.get(minsc).zone_change_count;

    activate(&mut state, minsc, 1, &[]);
    let sacrifice = settle(&mut state);
    assert!(
        matches!(
            &sacrifice,
            Some(Decision::ChooseEffectTargets { player: P0, legal_targets, .. })
                if legal_targets.len() == 2
                    && legal_targets.contains(&Target::Object(boo))
                    && legal_targets.contains(&Target::Object(mage))
        ),
        "unexpected Minsc sacrifice choice: {sacrifice:?}"
    );
    act(&mut state, Action::ChooseEffectTarget(Target::Object(boo)));
    choose_target(&mut state, Target::Object(victim));
    let bounce = put(&mut state, P0, "Echoing Truth", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::U], 1);
    cast(&mut state, bounce, &[Target::Object(minsc)]);
    pass_until(&mut state, |state| zone(state, minsc) == Zone::Hand);
    assert_eq!(state.stack.last().unwrap().source, minsc);

    let hand_before_draw = state.players[P0.index()].hand.len();
    let library_before_draw = state.players[P0.index()].library.len();
    let choice = settle(&mut state);
    assert!(matches!(
        &choice,
        Some(Decision::ChooseEffectOption { player: P1, source, option_count: 2 })
            if *source == minsc
    ));
    let pending = state
        .engine
        .linked_aura_operation_v1
        .pending_hallow_v1
        .as_ref()
        .unwrap();
    assert_eq!(pending.choice.source.object, minsc);
    assert_eq!(
        pending.choice.source.zone_change_count,
        damage_source_generation
    );
    assert_eq!(pending.choice.source_zone, Zone::Battlefield);

    let snapshot = serde_json::to_vec(&state).unwrap();
    let mut outcomes = [(0, 0); 2];
    for (option, outcome) in outcomes.iter_mut().enumerate() {
        let mut live = state.clone();
        let mut restored: GameState = serde_json::from_slice(&snapshot).unwrap();
        assert_eq!(settle(&mut restored), choice);
        for branch in [&mut live, &mut restored] {
            let actor = &branch.players[P0.index()];
            assert_eq!(actor.hand.len(), hand_before_draw);
            assert_eq!(actor.library.len(), library_before_draw);
            act(branch, Action::ChooseEffectOption(option as u16));
            settled(branch);
            let actor = &branch.players[P0.index()];
            assert_eq!(actor.hand.len(), hand_before_draw + 1);
            assert_eq!(actor.library.len() + 1, library_before_draw);
            assert_eq!(zone(branch, minsc), Zone::Hand);
            let creature = branch.objects.get(victim);
            assert_eq!((creature.zone, creature.damage), (Zone::Battlefield, 0));
        }
        assert_eq!(restored.state_hash(), live.state_hash());
        *outcome = (
            live.players[P0.index()].life,
            live.objects.get(victim).counters.minus1_minus1,
        );
    }
    outcomes.sort_unstable();
    assert_eq!(outcomes, [(20, 1), (21, 0)]);
}

#[test]
fn minsc_hamster_draw_resumes_after_damage_and_fizzles_with_its_target_both_seats() {
    use mtg_kernel::event::{self, CommittedEvent, ProposedEvent};

    for actor in [P0, P1] {
        let opponent = actor.opponent();
        let mut state = game(&["Island"; 12]);
        state.active_player = actor;
        state.priority_player = actor;
        let jace = put(&mut state, actor, "Jace, Wielder of Mysteries", Zone::Hand);
        pool(&mut state, actor, &[ManaColor::U; 3], 1);
        cast(&mut state, jace, &[]);
        settled(&mut state);
        assert_eq!(zone(&state, jace), Zone::Battlefield);
        assert_eq!(mtg_kernel::planeswalker_v1::loyalty(&state, jace), Some(4));
        let minsc = put(
            &mut state,
            actor,
            "Minsc & Boo, Timeless Heroes",
            Zone::Hand,
        );
        pool(&mut state, actor, &[ManaColor::R, ManaColor::G], 2);
        cast(&mut state, minsc, &[]);
        settle_picking(&mut state, 1, None);
        let [boo] = controls(&state, actor, "Boo Token").try_into().unwrap();
        activate(&mut state, minsc, 0, &[Target::Object(boo)]);
        settled(&mut state);
        pass_until(&mut state, |state| {
            state.active_player == opponent && state.step == Step::Main1
        });
        let painter = put(&mut state, opponent, "Painter's Servant", Zone::Hand);
        pool(&mut state, opponent, &[], 2);
        cast(&mut state, painter, &[]);
        settle_picking(&mut state, 1, None);
        assert_eq!(
            state.objects.get(painter).v4.chosen_color,
            Some(ManaColor::U)
        );
        to_main(&mut state, actor);
        assert_eq!(power_toughness(&state, boo), (4, 4));
        let other_target = put(&mut state, opponent, "Wall of Blossoms", Zone::Battlefield);
        let phantom = put(&mut state, opponent, "Phantom Nishoba", Zone::Hand);
        event::propose_and_commit(
            &mut state,
            ProposedEvent::zone_change(phantom, Zone::Battlefield),
        );
        assert_eq!(state.objects.get(phantom).counters.plus1_plus1, 7);
        let bounce = put(&mut state, actor, "Echoing Truth", Zone::Hand);
        activate(&mut state, minsc, 1, &[]);
        assert!(
            matches!(settle(&mut state), Some(Decision::ChooseEffectTargets {
            player, legal_targets, .. }) if player == actor
                && legal_targets.as_slice() == [Target::Object(boo)])
        );
        act(&mut state, Action::ChooseEffectTarget(Target::Object(boo)));
        assert!(matches!(next(&mut state), Decision::ChooseTargets {
            player, legal_targets, .. } if player == actor
                && legal_targets.contains(&Target::Object(other_target))
                && legal_targets.contains(&Target::Player(opponent))));
        assert_eq!(loyalty(&state, minsc), Some(2));

        // Removing the only announced target makes the entire trigger fizzle.
        let mut fizzled: GameState =
            serde_json::from_slice(&serde_json::to_vec(&state).unwrap()).unwrap();
        let library_before = fizzled.players[actor.index()].library.clone();
        act(
            &mut fizzled,
            Action::ChooseTarget(Target::Object(other_target)),
        );
        pool(&mut fizzled, actor, &[ManaColor::U], 1);
        cast(&mut fizzled, bounce, &[Target::Object(other_target)]);
        settled(&mut fizzled);
        assert_eq!(zone(&fizzled, other_target), Zone::Hand);
        assert_eq!(fizzled.players[actor.index()].library, library_before);
        assert!(!fizzled.engine.event_history.iter().any(
            |event| matches!(event, CommittedEvent::Damage { source, .. } if *source == minsc)
        ));

        // Legal target, actual Phantom prevention: draw still uses Hamster power.
        let mut prevented = state.clone();
        let hand = prevented.players[actor.index()].hand.len();
        act(
            &mut prevented,
            Action::ChooseTarget(Target::Object(phantom)),
        );
        settled(&mut prevented);
        assert_eq!(prevented.objects.get(phantom).counters.plus1_plus1, 6);
        assert_eq!(prevented.objects.get(phantom).damage, 0);
        assert_eq!(prevented.players[actor.index()].hand.len(), hand + 4);
        assert!(!prevented.engine.event_history.iter().any(
            |event| matches!(event, CommittedEvent::Damage { source, .. } if *source == minsc)
        ));

        act(&mut state, Action::ChooseTarget(Target::Player(opponent)));
        pool(&mut state, actor, &[ManaColor::U], 1);
        cast(&mut state, bounce, &[Target::Object(minsc)]);
        pass_until(&mut state, |state| zone(state, minsc) == Zone::Hand);
        assert_eq!(state.players[opponent.index()].life, 20);
        assert_eq!(state.stack.last().unwrap().source, minsc);

        // Painter made the departed Minsc blue. Removing Painter before the
        // opponent's Veil resolves cannot turn the old source red/green again.
        let mut veiled = state.clone();
        let painter_bounce = put(&mut veiled, actor, "Echoing Truth", Zone::Hand);
        let veil = put(&mut veiled, opponent, "Veil of Summer", Zone::Hand);
        pool(&mut veiled, actor, &[ManaColor::U], 1);
        cast(&mut veiled, painter_bounce, &[Target::Object(painter)]);
        pass_until(&mut veiled, |state| zone(state, painter) == Zone::Hand);
        assert_eq!(
            engine::object_color_mask(&veiled, minsc)
                & mtg_kernel::card_def::mana_color_mask(ManaColor::U),
            0
        );
        pool(&mut veiled, opponent, &[ManaColor::G], 0);
        act(&mut veiled, Action::Pass);
        cast(&mut veiled, veil, &[]);
        let own_library = veiled.players[actor.index()].library.clone();
        settled(&mut veiled);
        assert_eq!(veiled.players[opponent.index()].life, 20);
        assert_eq!(veiled.players[actor.index()].library, own_library);
        assert!(!veiled.engine.event_history.iter().any(
            |event| matches!(event, CommittedEvent::Damage { source, .. } if *source == minsc)
        ));

        let damage_count = |state: &GameState| {
            state
                .engine
                .event_history
                .iter()
                .filter(|event| {
                    matches!(event,
                CommittedEvent::Damage { source, target: Target::Player(player), amount: 4 }
                    if *source == minsc && *player == opponent)
                })
                .count()
        };
        put(&mut state, opponent, "Hullbreacher", Zone::Battlefield);
        let thug = put(&mut state, actor, "Golgari Thug", Zone::Graveyard);
        let library = state.players[actor.index()].library.clone();
        let before_draws = serde_json::to_vec(&state).unwrap();
        let prompt = settle(&mut state).expect("Minsc & Boo's first replacement choice");
        assert!(matches!(&prompt, Decision::ChooseEffectTargets {
            player, source, legal_targets, can_finish: true, .. }
            if *player == actor && *source == minsc && legal_targets.as_slice() == [Target::Object(thug)]));
        assert_eq!(state.players[opponent.index()].life, 16);
        assert_eq!(damage_count(&state), 1);
        let snapshot = serde_json::to_vec(&state).unwrap();
        let mut restored: GameState = serde_json::from_slice(&snapshot).unwrap();
        assert_eq!(next(&mut restored), prompt);
        act(
            &mut restored,
            Action::ChooseEffectTarget(Target::Object(thug)),
        );
        settled(&mut restored);
        assert_eq!(zone(&restored, thug), Zone::Hand);
        assert_eq!(restored.players[actor.index()].library, library[4..]);
        assert_eq!(controls(&restored, opponent, "Treasure Token").len(), 3);
        assert_eq!(damage_count(&restored), 1);

        let mut declined: GameState = serde_json::from_slice(&snapshot).unwrap();
        settle_with(&mut declined, |_, decision| {
            assert!(matches!(decision, Decision::ChooseEffectTargets {
                player, source, can_finish: true, .. } if player == actor && source == minsc));
            Action::FinishEffectSelection
        });
        assert_eq!(declined.players[actor.index()].library, library);
        assert_eq!(controls(&declined, opponent, "Treasure Token").len(), 4);
        assert_eq!(damage_count(&declined), 1);

        let mut forged = serde_json::to_value(&state).unwrap();
        let at = forged["engine"]["event_history"]
            .as_array_mut()
            .unwrap()
            .iter_mut()
            .find_map(|event| {
                event
                    .get_mut("EternalOwnedDrawV1")?
                    .get_mut("journal")?
                    .get_mut("MinscDamageCompleted")?
                    .get_mut("published_at")
            })
            .unwrap();
        *at = serde_json::json!(0);
        let forged: GameState = serde_json::from_value(forged).unwrap();
        assert!(mtg_kernel::effect::validate_pending_effect_choice(&forged).is_err());

        // Remove the draw start, but keep the independent, genuine damage
        // completion. The printed root cannot resume by dealing damage again.
        let mut rewind = serde_json::to_value(&state).unwrap();
        rewind
            .as_object_mut()
            .unwrap()
            .remove("eternal_owned_draw_progress_v1")
            .unwrap();
        let history = rewind["engine"]["event_history"].as_array_mut().unwrap();
        let removed = history
            .iter()
            .position(|event| {
                event["EternalOwnedDrawV1"]["journal"]
                    .get("Started")
                    .is_some()
            })
            .unwrap();
        history.remove(removed);
        let pending = &mut rewind["engine"]["pending_effect"];
        let root = pending["resolving_item"]["inline_effect"].clone();
        pending["frames"] = serde_json::json!([{"Program":{"op":root,"path":[]}}]);
        pending["choice"] = serde_json::Value::Null;
        pending["answered_choice_guard"] = serde_json::Value::Null;
        let rewind: GameState = serde_json::from_value(rewind).unwrap();
        assert!(mtg_kernel::effect::validate_pending_effect_choice(&rewind).is_err());
        assert_eq!(damage_count(&rewind), 1);

        let mut lethal: GameState = serde_json::from_slice(&before_draws).unwrap();
        lethal.players[opponent.index()].life = 4;
        assert!(
            matches!(settle(&mut lethal), Some(Decision::ChooseEffectTargets {
            player, source, legal_targets, .. }) if player == actor
                && source == minsc && legal_targets.as_slice() == [Target::Object(thug)])
        );
        assert_eq!(lethal.players[opponent.index()].life, 0);
        assert!(!lethal.players[opponent.index()].has_lost);
        act(
            &mut lethal,
            Action::ChooseEffectTarget(Target::Object(thug)),
        );
        assert!(
            matches!(next(&mut lethal), Decision::GameOver { winner: Some(player) } if player == actor)
        );
        assert_eq!(zone(&lethal, thug), Zone::Hand);
        assert_eq!(controls(&lethal, opponent, "Treasure Token").len(), 3);
        assert_eq!(damage_count(&lethal), 1);

        let mut terminal: GameState = serde_json::from_slice(&before_draws).unwrap();
        event::propose_and_commit_batch(
            &mut terminal,
            library
                .iter()
                .copied()
                .map(|card| ProposedEvent::zone_change(card, Zone::Exile))
                .collect(),
        );
        assert_eq!(zone(&terminal, jace), Zone::Battlefield);
        assert_eq!(
            mtg_kernel::planeswalker_v1::loyalty(&terminal, jace),
            Some(4)
        );
        assert!(
            matches!(settle(&mut terminal), Some(Decision::ChooseEffectTargets {
            player, source, legal_targets, can_finish: true, .. })
            if player == actor && source == minsc && legal_targets.as_slice() == [Target::Object(jace)])
        );
        act(
            &mut terminal,
            Action::ChooseEffectTarget(Target::Object(jace)),
        );
        assert!(
            matches!(next(&mut terminal), Decision::GameOver { winner: Some(player) } if player == actor)
        );
        assert_eq!(damage_count(&terminal), 1);
        assert!(controls(&terminal, opponent, "Treasure Token").is_empty());
    }
}

#[test]
fn avatar_of_burgeoning_echoes_empowers_jace_and_grants_its_ability() {
    let mut state = islands();
    let avatar = put(
        &mut state,
        P0,
        "Avatar of Burgeoning Echoes",
        Zone::Battlefield,
    );
    let land = put(&mut state, P0, "Island", Zone::Hand);
    next(&mut state);
    act(&mut state, Action::PlayLand(land));
    settled(&mut state);
    let jace = controls(&state, P0, "Jace Token");
    assert_eq!(jace.len(), 1);
    let jace = jace[0];
    assert_eq!(loyalty(&state, jace), Some(2));
    // A second landfall puts the counters on the same token.
    let land = put(&mut state, P0, "Island", Zone::Battlefield);
    event::propose_and_commit(&mut state, ProposedEvent::zone_change(land, Zone::Hand));
    state.players[0].lands_played_this_turn = 0;
    next(&mut state);
    act(&mut state, Action::PlayLand(land));
    settled(&mut state);
    assert_eq!(controls(&state, P0, "Jace Token").len(), 1);
    assert_eq!(loyalty(&state, jace), Some(4));
    // [-3]: Draw a card.
    let hand = state.players[0].hand.len();
    activate(&mut state, jace, 1, &[]);
    settled(&mut state);
    assert_eq!(state.players[0].hand.len(), hand + 1);
    assert_eq!(loyalty(&state, jace), Some(1));

    // The granted -10, one index past the token's two abilities.
    to_main(&mut state, P0);
    mtg_kernel::planeswalker_v1::change_loyalty(&mut state, jace, 9);
    activate(&mut state, jace, 2, &[Target::Object(avatar)]);
    settled(&mut state);
    let lands = state.players[0]
        .battlefield
        .iter()
        .filter(|&&object| engine::object_has_type(&state, object, CardType::Land))
        .count() as i32;
    assert_eq!(state.objects.get(avatar).counters.plus1_plus1, lands);
    assert_eq!(loyalty(&state, jace), None, "no loyalty left");
}

/// Puts `name` onto the battlefield under `player` with `face` up and gives
/// it `total` loyalty.
fn issue1826_planeswalker(
    state: &mut GameState,
    player: PlayerId,
    name: &str,
    face: u8,
    total: i32,
) -> ObjectId {
    let object = put(state, player, name, Zone::Exile);
    let entry = if face == 0 {
        ProposedEvent::zone_change(object, Zone::Battlefield)
    } else {
        ProposedEvent::transformed_battlefield_return(object, face, player)
    };
    event::propose_and_commit(state, entry);
    assert_eq!(state.objects.get(object).v4.face_index, face, "{name}");
    let starting = loyalty(state, object).unwrap_or_else(|| panic!("{name} has no loyalty"));
    let starting = i32::try_from(starting).unwrap();
    mtg_kernel::planeswalker_v1::change_loyalty(state, object, total - starting);
    object
}

/// Saves `state` as JSON and loads it. The first decision after loading runs
/// the saved-game checks, so the loaded game must ask what the live one asks.
fn issue1826_reloaded(state: &mut GameState) -> GameState {
    let mut restored: GameState =
        serde_json::from_slice(&serde_json::to_vec(state).unwrap()).unwrap();
    assert_eq!(next(&mut restored), next(state));
    assert_eq!(restored.state_hash(), state.state_hash());
    restored
}

/// `name` with `face` up uses the -10 it has from Avatar of Burgeoning
/// Echoes: once with 12 loyalty, so 2 are left, and once with 10, so it is
/// gone while the ability waits. Both seats, live and reloaded.
fn issue1826_uses_avatars_ability(name: &str, face: u8) {
    for actor in [P0, P1] {
        for (total, left, end) in [
            (12, Some(2), Zone::Battlefield),
            (10, None, Zone::Graveyard),
        ] {
            let context = format!("{name}, {actor:?}, {total} loyalty");
            let opponent = actor.opponent();
            let mut state = islands();
            state.active_player = actor;
            state.priority_player = actor;
            put(
                &mut state,
                actor,
                "Avatar of Burgeoning Echoes",
                Zone::Battlefield,
            );
            for player in [actor, actor, actor, opponent, opponent] {
                put(&mut state, player, "Island", Zone::Battlefield);
            }
            let creature = put(&mut state, actor, "Narcomoeba", Zone::Battlefield);
            let other = put(&mut state, opponent, "Narcomoeba", Zone::Battlefield);
            let planeswalker = issue1826_planeswalker(&mut state, actor, name, face, total);
            // One index past the abilities printed on the card's faces.
            let granted = u8::try_from(def(name).activated_abilities.len()).unwrap();
            activate(
                &mut state,
                planeswalker,
                granted,
                &[Target::Object(creature)],
            );

            // The ability is paid and waits.
            assert!(
                matches!(
                    next(&mut state),
                    Decision::CastSpellOrPass { player, .. } if player == actor
                ),
                "{context}"
            );
            assert_eq!(state.stack.len(), 1, "{context}");
            assert_eq!(state.stack[0].source, planeswalker, "{context}");
            assert_eq!(state.stack[0].controller, actor, "{context}");
            assert_eq!(power_toughness(&state, creature), (1, 1), "{context}");

            let restored = issue1826_reloaded(&mut state);
            for mut game in [state, restored] {
                assert_eq!(loyalty(&game, planeswalker), left, "{context}");
                assert_eq!(zone(&game, planeswalker), end, "{context}");
                settled(&mut game);
                // One counter for each land its controller has.
                assert_eq!(
                    game.objects.get(creature).counters.plus1_plus1,
                    3,
                    "{context}"
                );
                assert_eq!(power_toughness(&game, creature), (4, 4), "{context}");
                assert_eq!(power_toughness(&game, other), (1, 1), "{context}");
                assert_eq!(loyalty(&game, planeswalker), left, "{context}");
                assert_eq!(zone(&game, planeswalker), end, "{context}");
                // It counts as the one loyalty ability of this turn.
                assert!(
                    priority(&mut game)
                        .1
                        .iter()
                        .all(|&(source, _)| source != planeswalker),
                    "{context}"
                );
            }
        }
    }
}

#[test]
fn issue1826_avatars_ability_resolves_for_jace_telepath_unbound() {
    issue1826_uses_avatars_ability("Jace, Vryn's Prodigy", 1);
}

#[test]
fn issue1826_avatars_ability_resolves_for_tamiyo_seasoned_scholar() {
    issue1826_uses_avatars_ability("Tamiyo, Inquisitive Student", 1);
}

#[test]
fn issue1826_avatars_ability_resolves_for_ajani_nacatl_avenger() {
    issue1826_uses_avatars_ability("Ajani, Nacatl Pariah", 1);
}

#[test]
fn issue1826_avatars_ability_still_resolves_for_a_planeswalker_on_the_front() {
    issue1826_uses_avatars_ability("Wrenn and Six", 0);
}

/// The three cards with a creature on the front don't have the ability until
/// they turn over.
#[test]
fn issue1826_a_creature_on_the_front_doesnt_get_avatars_ability() {
    for actor in [P0, P1] {
        for name in [
            "Jace, Vryn's Prodigy",
            "Tamiyo, Inquisitive Student",
            "Ajani, Nacatl Pariah",
        ] {
            let mut state = islands();
            state.active_player = actor;
            state.priority_player = actor;
            put(
                &mut state,
                actor,
                "Avatar of Burgeoning Echoes",
                Zone::Battlefield,
            );
            let card = put(&mut state, actor, name, Zone::Battlefield);
            let granted = u8::try_from(def(name).activated_abilities.len()).unwrap();
            let mut restored = issue1826_reloaded(&mut state);
            for game in [&mut state, &mut restored] {
                assert!(!activatable(game, card, granted), "{name}, {actor:?}");
            }
        }
    }
}

// ---- Uro and Golos ----------------------------------------------------------------

#[test]
fn uro_is_sacrificed_unless_it_escaped_and_ramps_on_entry() {
    let mut state = islands();
    let uro = put(&mut state, P0, "Uro, Titan of Nature's Wrath", Zone::Hand);
    let land = put(&mut state, P0, "Forest", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::G, ManaColor::U], 1);
    cast(&mut state, uro, &[]);
    settle_picking(&mut state, 0, Some(land));
    assert_eq!(zone(&state, uro), Zone::Graveyard, "sacrificed");
    assert_eq!(state.players[0].life, 23);
    assert_eq!(zone(&state, land), Zone::Battlefield);

    for _ in 0..5 {
        put(&mut state, P0, "Island", Zone::Graveyard);
    }
    pool(
        &mut state,
        P0,
        &[ManaColor::G, ManaColor::G, ManaColor::U, ManaColor::U],
        0,
    );
    cast(&mut state, uro, &[]);
    settle_first(&mut state);
    assert_eq!(zone(&state, uro), Zone::Battlefield, "escaped");
    assert_eq!(state.players[0].life, 26);
}

#[test]
fn golos_fetches_a_land_and_exiles_three_to_play_free() {
    let mut state = game(&["Bayou", "Lightning Bolt", "Island", "Island", "Island"]);
    let bayou = state.players[0].library[0];
    let golos = put(&mut state, P0, "Golos, Tireless Pilgrim", Zone::Hand);
    pool(&mut state, P0, &[], 5);
    cast(&mut state, golos, &[]);
    // Option 1: search.
    settle_picking(&mut state, 1, Some(bayou));
    assert_eq!(zone(&state, bayou), Zone::Battlefield);
    assert!(state.objects.get(bayou).tapped);

    pool(
        &mut state,
        P0,
        &[
            ManaColor::W,
            ManaColor::U,
            ManaColor::B,
            ManaColor::R,
            ManaColor::G,
        ],
        2,
    );
    let bolt = put(&mut state, P0, "Lightning Bolt", Zone::Library);
    activate(&mut state, golos, 0, &[]);
    settled(&mut state);
    assert_eq!(zone(&state, bolt), Zone::Exile);
    assert!(castable(&mut state, bolt), "free this turn");
    cast(&mut state, bolt, &[Target::Player(P1)]);
    settled(&mut state);
    assert_eq!(state.players[1].life, 17);
}

#[test]
fn faithless_looting_dredging_snacker_on_second_draw_does_not_trigger_snacker() {
    for actor in [P0, P1] {
        let mut state = game(&[
            "Mountain",
            "Sneaky Snacker",
            "Island",
            "Island",
            "Island",
            "Island",
        ]);
        state.active_player = actor;
        state.priority_player = actor;
        state.players[actor.index()].draws_this_turn = 2;
        let snacker = state.players[actor.index()].library[1];
        assert_eq!(name_of(&state, snacker), "Sneaky Snacker");
        let thug = put(&mut state, actor, "Golgari Thug", Zone::Graveyard);
        put(&mut state, actor, "Swamp", Zone::Hand);
        let looting = put(&mut state, actor, "Faithless Looting", Zone::Hand);
        pool(&mut state, actor, &[ManaColor::R], 0);
        cast(&mut state, looting, &[]);

        let mut draw_prompts = 0usize;
        settle_with(&mut state, |_, decision| match decision {
            Decision::ChooseEffectTargets {
                legal_targets,
                can_finish: true,
                selected_count: 0,
                ..
            } if legal_targets.contains(&Target::Object(thug)) => {
                draw_prompts += 1;
                if draw_prompts == 1 {
                    // Draw 1 (3rd card drawn this turn): decline dredge while Snacker is in library.
                    Action::FinishEffectSelection
                } else {
                    // Draw 2: dredge Golgari Thug, milling Snacker into the graveyard.
                    Action::ChooseEffectTarget(Target::Object(thug))
                }
            }
            Decision::ChooseEffectTargets {
                selected_count: 1, ..
            } => Action::FinishEffectSelection,
            other => first_answer(other),
        });
        assert_eq!(draw_prompts, 2);
        assert_eq!(
            zone(&state, snacker),
            Zone::Graveyard,
            "Snacker was still in library when the 3rd card was drawn (CR 603.2, 113.6)"
        );
        assert!(controls(&state, actor, "Sneaky Snacker").is_empty());
    }
}

#[test]
fn faithless_looting_with_snacker_already_in_graveyard_and_dredge_returns_snacker() {
    for actor in [P0, P1] {
        let mut state = game(&["Mountain", "Island", "Island", "Island", "Island"]);
        state.active_player = actor;
        state.priority_player = actor;
        state.players[actor.index()].draws_this_turn = 2;
        let snacker = put(&mut state, actor, "Sneaky Snacker", Zone::Graveyard);
        let thug = put(&mut state, actor, "Golgari Thug", Zone::Graveyard);
        put(&mut state, actor, "Swamp", Zone::Hand);
        let looting = put(&mut state, actor, "Faithless Looting", Zone::Hand);
        pool(&mut state, actor, &[ManaColor::R], 0);
        cast(&mut state, looting, &[]);

        let mut draw_prompts = 0usize;
        settle_with(&mut state, |_, decision| match decision {
            Decision::ChooseEffectTargets {
                legal_targets,
                can_finish: true,
                selected_count: 0,
                ..
            } if legal_targets.contains(&Target::Object(thug)) => {
                draw_prompts += 1;
                if draw_prompts == 1 {
                    Action::FinishEffectSelection
                } else {
                    Action::ChooseEffectTarget(Target::Object(thug))
                }
            }
            Decision::ChooseEffectTargets {
                selected_count: 1, ..
            } => Action::FinishEffectSelection,
            other => first_answer(other),
        });
        assert_eq!(draw_prompts, 2);
        assert_eq!(zone(&state, snacker), Zone::Battlefield);
        assert!(state.objects.get(snacker).tapped);
    }
}

#[test]
fn faithless_looting_dredging_snacker_on_first_draw_then_drawing_third_card_triggers_snacker() {
    for actor in [P0, P1] {
        let mut state = game(&[
            "Sneaky Snacker",
            "Island",
            "Island",
            "Island",
            "Mountain",
            "Island",
        ]);
        state.active_player = actor;
        state.priority_player = actor;
        state.players[actor.index()].draws_this_turn = 2;
        let snacker = state.players[actor.index()].library[0];
        assert_eq!(name_of(&state, snacker), "Sneaky Snacker");
        let thug = put(&mut state, actor, "Golgari Thug", Zone::Graveyard);
        put(&mut state, actor, "Swamp", Zone::Hand);
        let looting = put(&mut state, actor, "Faithless Looting", Zone::Hand);
        pool(&mut state, actor, &[ManaColor::R], 0);
        cast(&mut state, looting, &[]);

        let mut draw_prompts = 0usize;
        settle_with(&mut state, |_, decision| match decision {
            Decision::ChooseEffectTargets {
                legal_targets,
                can_finish: true,
                selected_count: 0,
                ..
            } if legal_targets.contains(&Target::Object(thug)) => {
                draw_prompts += 1;
                // Draw 1: dredge Golgari Thug, milling Snacker into the graveyard; Draw 2 draws the 3rd card.
                Action::ChooseEffectTarget(Target::Object(thug))
            }
            Decision::ChooseEffectTargets {
                selected_count: 1, ..
            } => Action::FinishEffectSelection,
            other => first_answer(other),
        });
        assert_eq!(draw_prompts, 1);
        assert_eq!(zone(&state, snacker), Zone::Battlefield);
        assert!(state.objects.get(snacker).tapped);
    }
}

#[test]
fn faithless_looting_dredge_orders_mixed_controller_triggers_apnap_both_seats() {
    for actor in [P0, P1] {
        let opp = actor.opponent();
        let mut state = game(&[
            "Island",
            "Creeping Chill",
            "Island",
            "Island",
            "Island",
            "Island",
        ]);
        state.active_player = actor;
        state.priority_player = actor;
        state.players[actor.index()].life = 1;
        state.players[opp.index()].life = 3;
        put(&mut state, opp, "Scrawling Crawler", Zone::Battlefield);
        let chill = state.players[actor.index()].library[1];
        assert_eq!(name_of(&state, chill), "Creeping Chill");
        let thug = put(&mut state, actor, "Golgari Thug", Zone::Graveyard);
        put(&mut state, actor, "Swamp", Zone::Hand);
        let looting = put(&mut state, actor, "Faithless Looting", Zone::Hand);
        pool(&mut state, actor, &[ManaColor::R], 0);
        cast(&mut state, looting, &[]);

        let mut draw_prompts = 0usize;
        for _ in 0..200 {
            let decision = next(&mut state);
            match decision {
                Decision::CastSpellOrPass { .. }
                    if state.stack.len() == 2
                        && state
                            .stack
                            .iter()
                            .all(|item| item.kind == StackItemKind::TriggeredAbility) =>
                {
                    break;
                }
                Decision::CastSpellOrPass { .. } => act(&mut state, Action::Pass),
                Decision::OrderTriggers { pending, .. } => {
                    act(
                        &mut state,
                        Action::OrderTriggers((0..pending.len()).collect()),
                    );
                }
                Decision::ChooseEffectTargets {
                    legal_targets,
                    can_finish: true,
                    selected_count: 0,
                    ..
                } if zone(&state, thug) == Zone::Graveyard
                    && legal_targets.contains(&Target::Object(thug)) =>
                {
                    draw_prompts += 1;
                    let action = if draw_prompts == 1 {
                        // Draw 1: draw Island, triggering opponent's Scrawling Crawler.
                        Action::FinishEffectSelection
                    } else {
                        // Draw 2: dredge Golgari Thug, milling Creeping Chill.
                        Action::ChooseEffectTarget(Target::Object(thug))
                    };
                    act(&mut state, action);
                }
                Decision::ChooseEffectTargets {
                    selected_count: 1, ..
                } => act(&mut state, Action::FinishEffectSelection),
                other => act(&mut state, first_answer(other)),
            }
        }
        assert_eq!(draw_prompts, 2);
        assert_eq!(state.stack.len(), 2);
        assert_eq!(state.stack[0].controller, actor);
        assert_eq!(state.stack[0].source, chill);
        assert_eq!(state.stack[1].controller, opp);

        // Opponent's Scrawling Crawler resolves first and ends the game at 0 life
        // before active player's Creeping Chill can drain.
        assert!(matches!(
            settle(&mut state),
            Some(Decision::GameOver { winner: Some(winner) }) if winner == opp
        ));
        assert_eq!(state.players[actor.index()].life, 0);
        assert_eq!(state.players[opp.index()].life, 3);
        assert_eq!(zone(&state, chill), Zone::Graveyard);
    }
}

#[test]
fn brainstorm_by_nonactive_player_dredge_orders_mixed_controller_triggers_apnap_both_seats() {
    for actor in [P0, P1] {
        let opp = actor.opponent();
        let mut state = game(&[
            "Island",
            "Creeping Chill",
            "Island",
            "Island",
            "Island",
            "Island",
            "Island",
            "Island",
            "Island",
            "Island",
        ]);
        state.active_player = actor;
        state.priority_player = actor;
        state.players[actor.index()].life = 3;
        state.players[opp.index()].life = 1;
        put(&mut state, actor, "Scrawling Crawler", Zone::Battlefield);
        let chill = state.players[opp.index()].library[1];
        assert_eq!(name_of(&state, chill), "Creeping Chill");
        let thug = put(&mut state, opp, "Golgari Thug", Zone::Graveyard);
        let brainstorm = put(&mut state, opp, "Brainstorm", Zone::Hand);
        pool(&mut state, opp, &[ManaColor::U], 0);
        assert!(matches!(
            next(&mut state),
            Decision::CastSpellOrPass { player, .. } if player == actor
        ));
        act(&mut state, Action::Pass);
        assert!(castable(&mut state, brainstorm));
        act(&mut state, Action::CastSpell(brainstorm));

        let mut draw_prompts = 0usize;
        for _ in 0..200 {
            let decision = next(&mut state);
            match decision {
                Decision::CastSpellOrPass { .. }
                    if draw_prompts == 2
                        && state.stack.len() == 3
                        && state
                            .stack
                            .iter()
                            .all(|item| item.kind == StackItemKind::TriggeredAbility) =>
                {
                    break;
                }
                Decision::CastSpellOrPass { .. } => act(&mut state, Action::Pass),
                Decision::OrderTriggers { pending, .. } => {
                    act(
                        &mut state,
                        Action::OrderTriggers((0..pending.len()).collect()),
                    );
                }
                Decision::ChooseEffectTargets {
                    legal_targets,
                    can_finish: true,
                    selected_count: 0,
                    ..
                } if zone(&state, thug) == Zone::Graveyard
                    && legal_targets.contains(&Target::Object(thug)) =>
                {
                    draw_prompts += 1;
                    let action = if draw_prompts == 2 {
                        // Draw 2: dredge Golgari Thug, milling non-active player's Creeping Chill;
                        // Thug is then in hand so Draw 3 draws automatically.
                        Action::ChooseEffectTarget(Target::Object(thug))
                    } else {
                        // Draw 1: draw Island, triggering active player's Scrawling Crawler.
                        Action::FinishEffectSelection
                    };
                    act(&mut state, action);
                }
                Decision::ChooseEffectTargets {
                    can_finish: true,
                    selected_count: 1,
                    ..
                } if zone(&state, thug) == Zone::Graveyard => {
                    act(&mut state, Action::FinishEffectSelection);
                }
                other => act(&mut state, first_answer(other)),
            }
        }
        assert_eq!(draw_prompts, 2);
        assert_eq!(state.stack.len(), 3);
        assert_eq!(state.stack[0].controller, actor);
        assert_eq!(state.stack[1].controller, actor);
        assert_eq!(state.stack[2].controller, opp);
        assert_eq!(state.stack[2].source, chill);

        // Non-active player's Creeping Chill resolves first, drains active player to 0,
        // and ends the game before either Scrawling Crawler trigger resolves.
        let mut terminal = None;
        for _ in 0..20 {
            match settle(&mut state) {
                Some(Decision::ChooseEffectOption { .. }) => {
                    act(&mut state, Action::ChooseEffectOption(1));
                }
                Some(other @ Decision::GameOver { .. }) => {
                    terminal = Some(other);
                    break;
                }
                other => panic!("unexpected decision settling triggers: {other:?}"),
            }
        }
        assert!(matches!(
            terminal,
            Some(Decision::GameOver { winner: Some(winner) }) if winner == opp
        ));
        assert_eq!(state.players[actor.index()].life, 0);
        assert_eq!(state.players[opp.index()].life, 4);
        assert_eq!(zone(&state, chill), Zone::Exile);
    }
}

fn approach_mad_mages_last_room(state: &mut GameState, player: PlayerId) -> ObjectId {
    const ACERERAK: &str = "Acererak the Archlich";
    state.active_player = player;
    state.priority_player = player;
    let acererak = put(state, player, ACERERAK, Zone::Hand);
    for option in [Some(1), None, Some(0), None, Some(1), None] {
        pool(state, player, &[ManaColor::B], 2);
        cast(state, acererak, &[]);
        let mut room = option;
        while let Some(decision) = settle(state) {
            match decision {
                Decision::ChooseEffectOption { .. } => {
                    act(state, Action::ChooseEffectOption(room.take().unwrap()));
                }
                Decision::ChooseEffectTargets { legal_targets, .. } => {
                    act(state, Action::ChooseEffectTarget(legal_targets[0]));
                }
                other => panic!("unexpected approach to Mad Wizard's Lair: {other:?}"),
            }
        }
        assert!(room.is_none());
    }
    assert_eq!(state.players[player.index()].dungeon.dungeon_id, Some(3));
    assert_eq!(state.players[player.index()].dungeon.room_id, Some(8));
    acererak
}

#[test]
fn mad_wizards_lair_dredge_then_resolution_cast_orders_mixed_controller_triggers_apnap_both_seats()
{
    for active_seat in [P0, P1] {
        for venturer in [P0, P1] {
            let mut state = game(&["Island"; 24]);
            let acererak = approach_mad_mages_last_room(&mut state, venturer);
            let opp = venturer.opponent();
            state.active_player = active_seat;
            state.priority_player = active_seat;
            state.step = Step::Main1;
            state.players[venturer.index()].life = 1;
            state.players[opp.index()].life = 3;
            put(&mut state, active_seat, "Aluren", Zone::Battlefield);
            put(&mut state, opp, "Scrawling Crawler", Zone::Battlefield);
            let thug = put(&mut state, venturer, "Golgari Thug", Zone::Graveyard);
            let dark_ritual = put(&mut state, venturer, "Dark Ritual", Zone::Library);
            for _ in 0..3 {
                put(&mut state, venturer, "Island", Zone::Library);
            }
            let chill = put(&mut state, venturer, "Creeping Chill", Zone::Library);
            let first_island = put(&mut state, venturer, "Island", Zone::Library);
            assert_eq!(state.players[venturer.index()].library[0], first_island);
            assert_eq!(state.players[venturer.index()].library[1], chill);
            assert_eq!(state.players[venturer.index()].library[5], dark_ritual);

            if active_seat != venturer {
                assert!(matches!(
                    next(&mut state),
                    Decision::CastSpellOrPass { player, .. } if player == active_seat
                ));
                act(&mut state, Action::Pass);
            }
            assert!(castable(&mut state, acererak));
            act(&mut state, Action::CastSpell(acererak));

            let mut draw_prompts = 0usize;
            let mut dark_ritual_cast = false;
            for _ in 0..250 {
                let decision = next(&mut state);
                match decision {
                    Decision::CastSpellOrPass { .. }
                        if draw_prompts == 2
                            && dark_ritual_cast
                            && state.stack.len() == 4
                            && state.stack[0].source == dark_ritual
                            && state.stack[1..]
                                .iter()
                                .all(|item| item.kind == StackItemKind::TriggeredAbility) =>
                    {
                        break;
                    }
                    Decision::CastSpellOrPass { .. } => act(&mut state, Action::Pass),
                    Decision::OrderTriggers { pending, .. } => {
                        act(
                            &mut state,
                            Action::OrderTriggers((0..pending.len()).collect()),
                        );
                    }
                    Decision::ChooseEffectTargets {
                        legal_targets,
                        can_finish: true,
                        selected_count: 0,
                        ..
                    } if zone(&state, thug) == Zone::Graveyard
                        && legal_targets.contains(&Target::Object(thug)) =>
                    {
                        draw_prompts += 1;
                        let action = if draw_prompts == 1 {
                            Action::FinishEffectSelection
                        } else {
                            Action::ChooseEffectTarget(Target::Object(thug))
                        };
                        act(&mut state, action);
                    }
                    Decision::ChooseEffectTargets {
                        legal_targets,
                        selected_count: 0,
                        ..
                    } if !dark_ritual_cast
                        && legal_targets.contains(&Target::Object(dark_ritual)) =>
                    {
                        dark_ritual_cast = true;
                        act(
                            &mut state,
                            Action::ChooseEffectTarget(Target::Object(dark_ritual)),
                        );
                    }
                    Decision::ChooseEffectTargets {
                        can_finish: true,
                        selected_count: 1,
                        ..
                    } => act(&mut state, Action::FinishEffectSelection),
                    other => act(&mut state, first_answer(other)),
                }
            }
            assert_eq!(draw_prompts, 2);
            assert!(dark_ritual_cast);
            assert_eq!(zone(&state, dark_ritual), Zone::Stack);
            assert_eq!(state.stack.len(), 4);
            assert_eq!(state.stack[0].kind, StackItemKind::Spell);
            assert_eq!(state.stack[0].source, dark_ritual);
            if venturer == active_seat {
                assert_eq!(state.stack[1].controller, active_seat);
                assert_eq!(state.stack[1].source, chill);
                assert_eq!(state.stack[2].controller, opp);
                assert_eq!(state.stack[3].controller, opp);
            } else {
                assert_eq!(state.stack[1].controller, active_seat);
                assert_eq!(state.stack[2].controller, active_seat);
                assert_eq!(state.stack[3].controller, venturer);
                assert_eq!(state.stack[3].source, chill);
            }

            let mut terminal = None;
            for _ in 0..20 {
                match settle(&mut state) {
                    Some(Decision::ChooseEffectOption { .. }) => {
                        act(&mut state, Action::ChooseEffectOption(1));
                    }
                    Some(other @ Decision::GameOver { .. }) => {
                        terminal = Some(other);
                        break;
                    }
                    other => panic!("unexpected decision settling triggers: {other:?}"),
                }
            }
            if venturer == active_seat {
                assert!(matches!(
                    terminal,
                    Some(Decision::GameOver { winner: Some(winner) }) if winner == opp
                ));
                assert_eq!(state.players[venturer.index()].life, 0);
            } else {
                assert!(matches!(
                    terminal,
                    Some(Decision::GameOver { winner: Some(winner) }) if winner == venturer
                ));
                assert_eq!(state.players[active_seat.index()].life, 0);
                assert_eq!(state.players[venturer.index()].life, 4);
                assert_eq!(zone(&state, chill), Zone::Exile);
            }
        }
    }
}

#[test]
fn discard_before_dredge_absorbs_pending_triggers_and_orders_apnap_both_seats() {
    for active_seat in [P0, P1] {
        let opp = active_seat.opponent();

        // Case 1: opponent's Tourach trigger captured during Pursue the Past's
        // discard before dredging Creeping Chill must follow active player's Chill.
        {
            let mut state = game(&["Island"; 16]);
            state.active_player = active_seat;
            state.priority_player = active_seat;
            state.step = Step::Main1;
            let tourach = put(&mut state, opp, "Tourach, Dread Cantor", Zone::Battlefield);
            let imp = put(&mut state, active_seat, "Stinkweed Imp", Zone::Graveyard);
            for _ in 0..3 {
                put(&mut state, active_seat, "Island", Zone::Library);
            }
            let chill = put(&mut state, active_seat, "Creeping Chill", Zone::Library);
            put(&mut state, active_seat, "Island", Zone::Library);
            let fodder = put(&mut state, active_seat, "Lightning Bolt", Zone::Hand);
            let pursue = put(&mut state, active_seat, "Pursue the Past", Zone::Hand);
            pool(&mut state, active_seat, &[ManaColor::R, ManaColor::W], 0);
            cast(&mut state, pursue, &[]);

            match settle(&mut state) {
                Some(Decision::ChooseEffectTargets { legal_targets, .. })
                    if legal_targets.contains(&Target::Object(fodder)) =>
                {
                    act(
                        &mut state,
                        Action::ChooseEffectTarget(Target::Object(fodder)),
                    );
                }
                other => panic!("expected optional discard choice, got {other:?}"),
            }
            match settle(&mut state) {
                Some(Decision::ChooseEffectTargets { legal_targets, .. })
                    if legal_targets.contains(&Target::Object(imp)) =>
                {
                    act(&mut state, Action::ChooseEffectTarget(Target::Object(imp)));
                }
                other => panic!("expected dredge choice, got {other:?}"),
            }
            assert!(matches!(next(&mut state), Decision::CastSpellOrPass { .. }));
            assert_eq!(state.stack.len(), 2);
            assert_eq!(state.stack[0].controller, active_seat);
            assert_eq!(state.stack[0].source, chill);
            assert_eq!(state.stack[1].controller, opp);
            assert_eq!(state.stack[1].source, tourach);
        }

        // Case 2: active Madness offer + active Ivora trigger before dredge +
        // active Creeping Chill during dredge + opponent Tourach order all four under APNAP.
        {
            let mut state = game(&["Island"; 16]);
            state.active_player = active_seat;
            state.priority_player = active_seat;
            state.step = Step::Main1;
            let ivora = put(
                &mut state,
                active_seat,
                "Ivora, Insatiable Heir",
                Zone::Battlefield,
            );
            let tourach = put(&mut state, opp, "Tourach, Dread Cantor", Zone::Battlefield);
            let imp = put(&mut state, active_seat, "Stinkweed Imp", Zone::Graveyard);
            for _ in 0..3 {
                put(&mut state, active_seat, "Island", Zone::Library);
            }
            let chill = put(&mut state, active_seat, "Creeping Chill", Zone::Library);
            put(&mut state, active_seat, "Island", Zone::Library);
            let temper = put(&mut state, active_seat, "Fiery Temper", Zone::Hand);
            let pursue = put(&mut state, active_seat, "Pursue the Past", Zone::Hand);
            pool(&mut state, active_seat, &[ManaColor::R, ManaColor::W], 0);
            cast(&mut state, pursue, &[]);

            match settle(&mut state) {
                Some(Decision::ChooseEffectTargets { legal_targets, .. })
                    if legal_targets.contains(&Target::Object(temper)) =>
                {
                    act(
                        &mut state,
                        Action::ChooseEffectTarget(Target::Object(temper)),
                    );
                }
                other => panic!("expected Madness discard choice, got {other:?}"),
            }
            match settle(&mut state) {
                Some(Decision::ChooseEffectTargets { legal_targets, .. })
                    if legal_targets.contains(&Target::Object(imp)) =>
                {
                    act(&mut state, Action::ChooseEffectTarget(Target::Object(imp)));
                }
                other => panic!("expected dredge choice, got {other:?}"),
            }
            match next(&mut state) {
                Decision::OrderTriggers { player, pending } => {
                    assert_eq!(player, active_seat);
                    assert_eq!(pending.len(), 3);
                    let chill_idx = pending
                        .iter()
                        .position(|trigger| trigger.source == chill)
                        .unwrap();
                    let temper_idx = pending
                        .iter()
                        .position(|trigger| trigger.source == temper && trigger.is_madness_offer)
                        .unwrap();
                    let ivora_idx = pending
                        .iter()
                        .position(|trigger| trigger.source == ivora)
                        .unwrap();
                    act(
                        &mut state,
                        Action::OrderTriggers(vec![chill_idx, temper_idx, ivora_idx]),
                    );
                }
                other => panic!("expected active-player OrderTriggers, got {other:?}"),
            }
            assert!(matches!(next(&mut state), Decision::CastSpellOrPass { .. }));
            assert_eq!(state.stack.len(), 4);
            assert_eq!(state.stack[0].controller, active_seat);
            assert_eq!(state.stack[0].source, chill);
            assert_eq!(state.stack[1].controller, active_seat);
            assert_eq!(state.stack[1].source, temper);
            assert_eq!(state.stack[1].kind, StackItemKind::MadnessOffer);
            assert_eq!(state.stack[2].controller, active_seat);
            assert_eq!(state.stack[2].source, ivora);
            assert_eq!(state.stack[3].controller, opp);
            assert_eq!(state.stack[3].source, tourach);
        }

        // Case 3: non-active player resolves Seasoned Pyromancer via Aluren,
        // auto-discards Fiery Temper (Madness in pending_triggers) while active_seat
        // controls Tourach, then dredges Creeping Chill; Madness must still join APNAP
        // with Chill ahead of Tourach instead of remaining ahead in pending_triggers.
        {
            let mut state = game(&["Island"; 16]);
            state.active_player = active_seat;
            state.priority_player = active_seat;
            state.step = Step::Main1;
            put(&mut state, active_seat, "Aluren", Zone::Battlefield);
            let tourach = put(
                &mut state,
                active_seat,
                "Tourach, Dread Cantor",
                Zone::Battlefield,
            );
            let imp = put(&mut state, opp, "Stinkweed Imp", Zone::Graveyard);
            for _ in 0..3 {
                put(&mut state, opp, "Island", Zone::Library);
            }
            let chill = put(&mut state, opp, "Creeping Chill", Zone::Library);
            put(&mut state, opp, "Island", Zone::Library);
            let temper = put(&mut state, opp, "Fiery Temper", Zone::Hand);
            let pyromancer = put(&mut state, opp, "Seasoned Pyromancer", Zone::Hand);

            assert!(matches!(
                next(&mut state),
                Decision::CastSpellOrPass { player, .. } if player == active_seat
            ));
            act(&mut state, Action::Pass);
            assert!(castable(&mut state, pyromancer));
            act(&mut state, Action::CastSpell(pyromancer));

            match settle(&mut state) {
                Some(Decision::ChooseEffectTargets { legal_targets, .. })
                    if legal_targets.contains(&Target::Object(imp)) =>
                {
                    act(&mut state, Action::ChooseEffectTarget(Target::Object(imp)));
                }
                other => {
                    panic!("expected opp dredge choice after Pyromancer discard, got {other:?}")
                }
            }
            match next(&mut state) {
                Decision::OrderTriggers { player, pending } => {
                    assert_eq!(player, opp);
                    assert_eq!(pending.len(), 2);
                    let chill_idx = pending
                        .iter()
                        .position(|trigger| trigger.source == chill)
                        .unwrap();
                    let temper_idx = pending
                        .iter()
                        .position(|trigger| trigger.source == temper && trigger.is_madness_offer)
                        .unwrap();
                    act(
                        &mut state,
                        Action::OrderTriggers(vec![chill_idx, temper_idx]),
                    );
                }
                other => panic!("expected opp OrderTriggers, got {other:?}"),
            }
            assert!(matches!(next(&mut state), Decision::CastSpellOrPass { .. }));
            assert_eq!(state.stack.len(), 3);
            assert_eq!(state.stack[0].controller, active_seat);
            assert_eq!(state.stack[0].source, tourach);
            assert_eq!(state.stack[1].controller, opp);
            assert_eq!(state.stack[1].source, chill);
            assert_eq!(state.stack[2].controller, opp);
            assert_eq!(state.stack[2].source, temper);
            assert_eq!(state.stack[2].kind, StackItemKind::MadnessOffer);
        }
    }
}

#[test]
fn miracle_reveal_mid_resolution_with_dredge_and_resolution_cast_preserves_deferred_checkpoint_and_apnap_both_seats(
) {
    // Part A: multi-draw resolution drawing Terminus first and dredging second
    // keeps SBA deferred across both accept and decline Miracle responses and
    // orders Miracle, Creeping Chill, and Scrawling Crawler under APNAP.
    for active_seat in [P0, P1] {
        for caster in [P0, P1] {
            let opp = caster.opponent();
            let mut state = game(&["Island"; 16]);
            state.active_player = active_seat;
            state.priority_player = active_seat;
            state.step = Step::Main1;
            let crawler = put(&mut state, opp, "Scrawling Crawler", Zone::Battlefield);
            let sba_canary = put(&mut state, opp, "Llanowar Elves", Zone::Battlefield);
            let imp = put(&mut state, caster, "Stinkweed Imp", Zone::Graveyard);
            for _ in 0..3 {
                put(&mut state, caster, "Island", Zone::Library);
            }
            let chill = put(&mut state, caster, "Creeping Chill", Zone::Library);
            put(&mut state, caster, "Island", Zone::Library);
            let terminus = put(&mut state, caster, "Terminus", Zone::Library);
            let brainstorm = put(&mut state, caster, "Brainstorm", Zone::Hand);
            pool(&mut state, caster, &[ManaColor::U], 0);
            if active_seat != caster {
                assert!(matches!(
                    next(&mut state),
                    Decision::CastSpellOrPass { player, .. } if player == active_seat
                ));
                act(&mut state, Action::Pass);
            }
            cast(&mut state, brainstorm, &[]);

            // Draw 1: decline dredge to draw Terminus as first card of turn,
            // marking lethal damage on sba_canary mid-resolution.
            match settle(&mut state) {
                Some(Decision::ChooseEffectTargets {
                    player,
                    legal_targets,
                    can_finish: true,
                    ..
                }) if player == caster && legal_targets.contains(&Target::Object(imp)) => {
                    state.objects.get_mut(sba_canary).damage = 1;
                    act(&mut state, Action::FinishEffectSelection);
                }
                other => panic!("expected first Brainstorm dredge prompt, got {other:?}"),
            }
            assert_eq!(zone(&state, sba_canary), Zone::Battlefield);

            let draw_second = |state: &mut GameState| {
                match next(state) {
                    Decision::ChooseEffectTargets {
                        player,
                        legal_targets,
                        ..
                    } if player == caster && legal_targets.contains(&Target::Object(imp)) => {
                        act(state, Action::ChooseEffectTarget(Target::Object(imp)));
                    }
                    other => panic!("expected second Brainstorm dredge prompt, got {other:?}"),
                }
                assert_eq!(zone(state, sba_canary), Zone::Battlefield);
            };

            // While Brainstorm is still resolving, Miracle reveal is offered.
            let offer_decision = next(&mut state);
            assert!(matches!(
                offer_decision,
                Decision::ChooseEffectOption {
                    player,
                    source,
                    option_count: 2,
                } if player == caster && source == terminus
            ));

            // Branch 1: decline reveal; SBA and dredge deferral remain preserved until Brainstorm finishes.
            {
                let mut declined = state.clone();
                act(&mut declined, Action::ChooseEffectOption(0));
                assert_eq!(zone(&declined, sba_canary), Zone::Battlefield);
                draw_second(&mut declined);
                for _ in 0..8 {
                    match next(&mut declined) {
                        Decision::ChooseEffectTargets {
                            legal_targets,
                            can_finish: false,
                            ..
                        } => {
                            let pick = legal_targets
                                .into_iter()
                                .find(|target| *target != Target::Object(terminus))
                                .unwrap();
                            act(&mut declined, Action::ChooseEffectTarget(pick));
                        }
                        Decision::OrderTriggers { pending, .. } => {
                            act(
                                &mut declined,
                                Action::OrderTriggers((0..pending.len()).collect()),
                            );
                        }
                        Decision::CastSpellOrPass { .. } => break,
                        other => panic!("unexpected decline branch decision: {other:?}"),
                    }
                    if declined.engine.pending_effect.is_some() {
                        assert_eq!(zone(&declined, sba_canary), Zone::Battlefield);
                    }
                }
                assert!(matches!(
                    next(&mut declined),
                    Decision::CastSpellOrPass { .. }
                ));
                assert_eq!(zone(&declined, sba_canary), Zone::Graveyard);
                assert_eq!(declined.stack.len(), 3);
                if caster == active_seat {
                    assert_eq!(declined.stack[0].controller, active_seat);
                    assert_eq!(declined.stack[0].source, chill);
                    assert_eq!(declined.stack[1].controller, opp);
                    assert_eq!(declined.stack[1].source, crawler);
                    assert_eq!(declined.stack[2].controller, opp);
                    assert_eq!(declined.stack[2].source, crawler);
                } else {
                    assert_eq!(declined.stack[0].controller, active_seat);
                    assert_eq!(declined.stack[0].source, crawler);
                    assert_eq!(declined.stack[1].controller, active_seat);
                    assert_eq!(declined.stack[1].source, crawler);
                    assert_eq!(declined.stack[2].controller, caster);
                    assert_eq!(declined.stack[2].source, chill);
                }
            }

            // Branch 2: accept reveal; SBA must not run early and Miracle joins APNAP with Chill & Crawler.
            act(&mut state, Action::ChooseEffectOption(1));
            assert_eq!(zone(&state, sba_canary), Zone::Battlefield);
            assert_eq!(state.stack.len(), 1);
            assert_eq!(state.stack[0].source, brainstorm);
            assert!(state.engine.pending_effect.is_some());
            draw_second(&mut state);

            let mut caster_ordered_both = false;
            for _ in 0..16 {
                match next(&mut state) {
                    Decision::ChooseEffectTargets {
                        legal_targets,
                        can_finish: false,
                        ..
                    } => {
                        assert_eq!(zone(&state, sba_canary), Zone::Battlefield);
                        let pick = legal_targets
                            .into_iter()
                            .find(|target| *target != Target::Object(terminus))
                            .unwrap();
                        act(&mut state, Action::ChooseEffectTarget(pick));
                    }
                    Decision::OrderTriggers { player, pending } => {
                        if player == caster {
                            caster_ordered_both = true;
                            assert_eq!(pending.len(), 2);
                            assert!(pending.iter().any(|trigger| trigger.source == terminus));
                            assert!(pending.iter().any(|trigger| trigger.source == chill));
                        }
                        act(
                            &mut state,
                            Action::OrderTriggers((0..pending.len()).collect()),
                        );
                    }
                    Decision::CastSpellOrPass { .. } => break,
                    other => panic!("unexpected accept branch decision: {other:?}"),
                }
            }
            assert!(caster_ordered_both);
            assert_eq!(zone(&state, sba_canary), Zone::Graveyard);
            assert_eq!(state.stack.len(), 4);
            if caster == active_seat {
                assert!(state.stack[0..2]
                    .iter()
                    .all(|item| item.controller == active_seat));
                assert!(state.stack[2..4]
                    .iter()
                    .all(|item| item.controller == opp && item.source == crawler));
            } else {
                assert!(state.stack[0..2]
                    .iter()
                    .all(|item| item.controller == active_seat && item.source == crawler));
                assert!(state.stack[2..4]
                    .iter()
                    .all(|item| item.controller == caster));
            }
        }
    }

    // Part B: Mad Wizard's Lair drawing Terminus first, dredging second, and
    // casting Dark Ritual from hand preserves Miracle inside the deferred
    // checkpoint alongside Creeping Chill and Scrawling Crawler.
    for active_seat in [P0, P1] {
        let mut state = game(&["Island"; 24]);
        let venturer = active_seat.opponent();
        let acererak = approach_mad_mages_last_room(&mut state, venturer);
        state.active_player = active_seat;
        state.priority_player = active_seat;
        state.step = Step::Main1;
        state.players[venturer.index()].draws_this_turn = 0;

        put(&mut state, active_seat, "Aluren", Zone::Battlefield);
        let crawler = put(
            &mut state,
            active_seat,
            "Scrawling Crawler",
            Zone::Battlefield,
        );
        let sba_canary = put(&mut state, active_seat, "Llanowar Elves", Zone::Battlefield);
        let imp = put(&mut state, venturer, "Stinkweed Imp", Zone::Graveyard);
        let dark_ritual = put(&mut state, venturer, "Dark Ritual", Zone::Library);
        for _ in 0..3 {
            put(&mut state, venturer, "Island", Zone::Library);
        }
        let chill = put(&mut state, venturer, "Creeping Chill", Zone::Library);
        put(&mut state, venturer, "Island", Zone::Library);
        let terminus = put(&mut state, venturer, "Terminus", Zone::Library);

        assert!(matches!(
            next(&mut state),
            Decision::CastSpellOrPass { player, .. } if player == active_seat
        ));
        act(&mut state, Action::Pass);
        assert!(castable(&mut state, acererak));
        act(&mut state, Action::CastSpell(acererak));

        let mut draw_prompts = 0usize;
        let mut miracle_accepted = false;
        let mut dark_ritual_cast = false;
        for _ in 0..250 {
            let decision = next(&mut state);
            match decision {
                Decision::CastSpellOrPass { .. }
                    if draw_prompts == 2
                        && miracle_accepted
                        && dark_ritual_cast
                        && state.stack.len() == 5
                        && state.stack[0].source == dark_ritual =>
                {
                    break;
                }
                Decision::CastSpellOrPass { .. } => act(&mut state, Action::Pass),
                Decision::OrderTriggers { pending, .. } => {
                    act(
                        &mut state,
                        Action::OrderTriggers((0..pending.len()).collect()),
                    );
                }
                Decision::ChooseEffectOption {
                    player,
                    source,
                    option_count: 2,
                } if player == venturer && source == terminus && !miracle_accepted => {
                    assert_eq!(zone(&state, sba_canary), Zone::Battlefield);
                    miracle_accepted = true;
                    act(&mut state, Action::ChooseEffectOption(1));
                    assert_eq!(zone(&state, sba_canary), Zone::Battlefield);
                }
                Decision::ChooseEffectTargets {
                    legal_targets,
                    can_finish: true,
                    selected_count: 0,
                    ..
                } if zone(&state, imp) == Zone::Graveyard
                    && legal_targets.contains(&Target::Object(imp)) =>
                {
                    draw_prompts += 1;
                    if draw_prompts == 1 {
                        state.objects.get_mut(sba_canary).damage = 1;
                    }
                    let action = if draw_prompts == 1 {
                        Action::FinishEffectSelection
                    } else {
                        Action::ChooseEffectTarget(Target::Object(imp))
                    };
                    act(&mut state, action);
                }
                Decision::ChooseEffectTargets {
                    legal_targets,
                    selected_count: 0,
                    ..
                } if !dark_ritual_cast && legal_targets.contains(&Target::Object(dark_ritual)) => {
                    dark_ritual_cast = true;
                    act(
                        &mut state,
                        Action::ChooseEffectTarget(Target::Object(dark_ritual)),
                    );
                }
                Decision::ChooseEffectTargets {
                    can_finish: true,
                    selected_count: 1,
                    ..
                } => act(&mut state, Action::FinishEffectSelection),
                other => act(&mut state, first_answer(other)),
            }
        }
        assert_eq!(draw_prompts, 2);
        assert!(miracle_accepted);
        assert!(dark_ritual_cast);
        assert_eq!(zone(&state, sba_canary), Zone::Graveyard);
        assert_eq!(state.stack.len(), 5);
        assert_eq!(state.stack[0].kind, StackItemKind::Spell);
        assert_eq!(state.stack[0].source, dark_ritual);
        assert_eq!(state.stack[1].controller, active_seat);
        assert_eq!(state.stack[1].source, crawler);
        assert_eq!(state.stack[2].controller, active_seat);
        assert_eq!(state.stack[2].source, crawler);
        assert!(state.stack[3..5]
            .iter()
            .all(|item| item.controller == venturer));
        assert!(state.stack[3..5].iter().any(|item| item.source == chill));
        assert!(state.stack[3..5].iter().any(|item| item.source == terminus));
    }
}

#[test]
fn pursue_the_past_discard_against_ivora_crosses_second_dredge_decision_and_public_capture_both_seats(
) {
    use mtg_kernel::{rl::observe_v2, surface_v2::HarnessSurfaceV2};

    for active_seat in [PlayerId::P0, PlayerId::P1] {
        let opp = active_seat.opponent();
        let mut state = game(&["Island"; 16]);
        state.active_player = active_seat;
        state.priority_player = active_seat;
        state.step = Step::Main1;
        let ivora = put(
            &mut state,
            active_seat,
            "Ivora, Insatiable Heir",
            Zone::Battlefield,
        );
        let imp = put(&mut state, active_seat, "Stinkweed Imp", Zone::Graveyard);
        let thug = put(&mut state, active_seat, "Golgari Thug", Zone::Graveyard);
        let chill = put(&mut state, active_seat, "Creeping Chill", Zone::Library);
        put(&mut state, active_seat, "Island", Zone::Library);
        let fodder = put(&mut state, active_seat, "Island", Zone::Hand);
        let pursue = put(&mut state, active_seat, "Pursue the Past", Zone::Hand);
        pool(&mut state, active_seat, &[ManaColor::R, ManaColor::W], 0);
        cast(&mut state, pursue, &[]);

        match settle(&mut state) {
            Some(Decision::ChooseEffectTargets { legal_targets, .. })
                if legal_targets.contains(&Target::Object(fodder)) =>
            {
                act(
                    &mut state,
                    Action::ChooseEffectTarget(Target::Object(fodder)),
                );
            }
            other => panic!("expected discard choice, got {other:?}"),
        }
        match settle(&mut state) {
            Some(Decision::ChooseEffectTargets { legal_targets, .. })
                if legal_targets.contains(&Target::Object(imp)) =>
            {
                act(&mut state, Action::ChooseEffectTarget(Target::Object(imp)));
            }
            other => panic!("expected first dredge choice, got {other:?}"),
        }
        match settle(&mut state) {
            Some(Decision::ChooseEffectTargets {
                legal_targets,
                can_finish: true,
                ..
            }) if legal_targets.contains(&Target::Object(thug)) => {
                assert!(state.engine.pending_triggers.is_empty());
                let surface = HarnessSurfaceV2::default();
                for viewer in [active_seat, opp] {
                    let obs = observe_v2(&state, &surface, viewer, 0).unwrap();
                    let pending = &obs.projection.engine_context.pending_triggers;
                    assert_eq!(pending.len(), 1);
                    assert!(pending[0]
                        .source
                        .as_ref()
                        .is_some_and(|s| s.arena_id == ivora.0));
                }
                act(&mut state, Action::FinishEffectSelection);
            }
            other => panic!("expected second dredge choice, got {other:?}"),
        }
        match next(&mut state) {
            Decision::OrderTriggers { player, pending } => {
                assert_eq!(player, active_seat);
                assert_eq!(pending.len(), 2);
                let chill_idx = pending
                    .iter()
                    .position(|trigger| trigger.source == chill)
                    .unwrap();
                let ivora_idx = pending
                    .iter()
                    .position(|trigger| trigger.source == ivora)
                    .unwrap();
                act(
                    &mut state,
                    Action::OrderTriggers(vec![chill_idx, ivora_idx]),
                );
            }
            other => panic!("expected active-player OrderTriggers, got {other:?}"),
        }
        assert!(matches!(next(&mut state), Decision::CastSpellOrPass { .. }));
        assert_eq!(state.stack.len(), 2);
        assert_eq!(state.stack[0].controller, active_seat);
        assert_eq!(state.stack[0].source, chill);
        assert_eq!(state.stack[1].controller, active_seat);
        assert_eq!(state.stack[1].source, ivora);
    }
}

#[test]
fn decree_of_pain_with_drop_of_honey_and_dredge_queues_single_state_trigger_both_seats() {
    for seat in [PlayerId::P0, PlayerId::P1] {
        let mut state = game(&["Island"; 16]);
        state.active_player = seat;
        state.priority_player = seat;
        state.step = Step::Main1;
        let honey = put(&mut state, seat, "Drop of Honey", Zone::Battlefield);
        let imp = put(&mut state, seat, "Stinkweed Imp", Zone::Battlefield);
        let decree = put(&mut state, seat, "Decree of Pain", Zone::Hand);
        pool(&mut state, seat, &[ManaColor::B, ManaColor::B], 6);
        cast(&mut state, decree, &[]);

        match settle(&mut state) {
            Some(Decision::ChooseEffectTargets { legal_targets, .. })
                if legal_targets.contains(&Target::Object(imp)) =>
            {
                act(&mut state, Action::ChooseEffectTarget(Target::Object(imp)));
            }
            other => panic!("expected dredge choice, got {other:?}"),
        }
        assert!(matches!(next(&mut state), Decision::CastSpellOrPass { .. }));
        assert_eq!(state.stack.len(), 1);
        assert_eq!(state.stack[0].source, honey);
        settled(&mut state);
        assert_eq!(zone(&state, honey), Zone::Graveyard);
    }
}

#[test]
fn paradoxical_outcome_returning_animate_dead_across_dredge_preserves_public_link_and_sacrifices_creature_both_seats(
) {
    for seat in [PlayerId::P0, PlayerId::P1] {
        let mut state = game(&["Island"; 16]);
        state.active_player = seat;
        state.priority_player = seat;
        state.step = Step::Main1;
        let guide = put(&mut state, seat, "Elvish Spirit Guide", Zone::Graveyard);
        let ring = put(&mut state, seat, "Sol Ring", Zone::Battlefield);
        let aura = put(&mut state, seat, "Animate Dead", Zone::Hand);
        pool(&mut state, seat, &[ManaColor::B], 1);
        cast(&mut state, aura, &[Target::Object(guide)]);
        settled(&mut state);
        assert_eq!(zone(&state, aura), Zone::Battlefield);
        assert_eq!(zone(&state, guide), Zone::Battlefield);
        let aura_bf_generation = state.objects.get(aura).zone_change_count;

        let imp = put(&mut state, seat, "Stinkweed Imp", Zone::Graveyard);
        let thug = put(&mut state, seat, "Golgari Thug", Zone::Graveyard);
        let outcome = put(&mut state, seat, "Paradoxical Outcome", Zone::Hand);
        pool(&mut state, seat, &[ManaColor::U], 3);
        cast(
            &mut state,
            outcome,
            &[Target::Object(aura), Target::Object(ring)],
        );
        if matches!(
            next(&mut state),
            Decision::ChooseTargets {
                can_finish: true,
                ..
            }
        ) {
            act(&mut state, Action::FinishEffectSelection);
        }

        match settle(&mut state) {
            Some(Decision::ChooseEffectTargets { legal_targets, .. })
                if legal_targets.contains(&Target::Object(imp)) =>
            {
                act(&mut state, Action::ChooseEffectTarget(Target::Object(imp)));
            }
            other => panic!("expected first dredge choice, got {other:?}"),
        }
        match settle(&mut state) {
            Some(Decision::ChooseEffectTargets {
                legal_targets,
                can_finish: true,
                ..
            }) if legal_targets.contains(&Target::Object(thug)) => {
                assert_eq!(zone(&state, aura), Zone::Hand);
                assert_eq!(zone(&state, guide), Zone::Battlefield);
                let dynamic = mtg_kernel::eternal_actor_public_v1::capture_v1(&state).unwrap();
                assert_eq!(dynamic.animate_dead_attached.len(), 1);
                assert_eq!(
                    dynamic.animate_dead_attached[0].source.zone_change_count,
                    aura_bf_generation
                );
                act(&mut state, Action::FinishEffectSelection);
            }
            other => panic!("expected second dredge choice, got {other:?}"),
        }
        settled(&mut state);
        assert_eq!(zone(&state, guide), Zone::Graveyard);
    }
}
