//! Vintage Cube wave C8b: native rules and public-session tests for the
//! Wave C8B Vintage Cube cards.
#![cfg(feature = "eternal-fixtures")]
#![allow(dead_code, unused_imports)]

use crate::eternal_catalog_v1::{play_observed, Policy};
use mtg_kernel::card_def::{
    card_id_by_name, mana_color_mask, CardCapability, CardDef, CardType, Keywords, Subtype,
    Supertype, TargetSpec, CARD_DEFS,
};
use mtg_kernel::engine::{self, Action, Decision, OptionalCostChoice};
use mtg_kernel::eternal_cards_v1::EternalStateV1;
use mtg_kernel::eternal_cube_c8b_v1::C8bStateV1;
use mtg_kernel::event::{self, ProposedEvent};
use mtg_kernel::ids::{ObjectId, PlayerId};
use mtg_kernel::limited_session_v1::{CustomCardCountV1, CustomDeckV1};
use mtg_kernel::mana::ManaColor;
use mtg_kernel::planeswalker_v1::loyalty;
use mtg_kernel::state::{GameObject, GameState, ObjectStateV4, Step, Target, Zone};
use serde_json::Value;
use std::hash::{Hash, Hasher};

const P0: PlayerId = PlayerId::P0;
const P1: PlayerId = PlayerId::P1;

const C8B_CARDS: [&str; 6] = [
    "Phantasmal Image",
    "Superior Spider-Man",
    "Vaultborn Tyrant",
    "Saheeli, Sublime Artificer",
    "Springheart Nantuko",
    "Detective's Phoenix",
];

fn def(name: &str) -> &'static CardDef {
    &CARD_DEFS[id(name) as usize]
}

fn id(name: &str) -> u16 {
    card_id_by_name(name).unwrap_or_else(|| panic!("{name}"))
}

/// A first main phase with P0 active and holding priority. Each library
/// holds `library` in order, top first.
fn game(library: &[&str]) -> GameState {
    let ids: Vec<u16> = library.iter().map(|name| id(name)).collect();
    let mut state = GameState::new_from_libraries(
        &ids,
        &ids,
        |id| CARD_DEFS[id as usize].object_name.into(),
        0x4355_4245_0000 + 0x3862,
    );
    state.active_player = P0;
    state.priority_player = P0;
    state.step = Step::Main1;
    state
}

fn plains() -> GameState {
    game(&["Plains"; 20])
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

fn token(state: &mut GameState, player: PlayerId, name: &str) -> ObjectId {
    let object = put(state, player, name, Zone::Battlefield);
    state.objects.get_mut(object).v4.is_token = true;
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

fn named(state: &GameState, player: PlayerId, name: &str) -> Vec<ObjectId> {
    [P0, P1]
        .into_iter()
        .flat_map(|seat| state.players[seat.index()].battlefield.iter().copied())
        .filter(|&object| {
            let live = state.objects.get(object);
            live.controller == player && CARD_DEFS[live.card_def as usize].name == name
        })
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
/// finishing a selection that may finish, declining a Boolean or cost.
fn first_answer(decision: Decision) -> Action {
    match decision {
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

/// Settles, choosing `object` whenever a selection or target offers it.
fn settle_choosing(state: &mut GameState, object: ObjectId) {
    settle_with(state, |_, decision| match decision {
        Decision::ChooseTargets { legal_targets, .. }
            if legal_targets.contains(&Target::Object(object)) =>
        {
            Action::ChooseTarget(Target::Object(object))
        }
        Decision::ChooseEffectTargets { legal_targets, .. }
            if legal_targets.contains(&Target::Object(object)) =>
        {
            Action::ChooseEffectTarget(Target::Object(object))
        }
        Decision::ChooseCostTargets { candidates, .. } if candidates.contains(&object) => {
            Action::ChooseCostTarget(object)
        }
        other => first_answer(other),
    });
}

/// Settles, answering effect options with `option` and otherwise with the
/// first legal answer.
fn settle_option(state: &mut GameState, option: u16) {
    settle_with(state, |_, decision| match decision {
        Decision::ChooseEffectOption { .. } => Action::ChooseEffectOption(option),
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

/// Casts the modal `spell` choosing `mode` (chosen silently when it is the
/// only legal one), then its targets.
fn cast_mode(state: &mut GameState, spell: ObjectId, mode: u8, targets: &[Target]) {
    assert!(castable(state, spell));
    act(state, Action::CastSpell(spell));
    if let Decision::ChooseSpellMode { legal_modes, .. } = next(state) {
        assert!(legal_modes.contains(&mode), "{mode} not in {legal_modes:?}");
        act(state, Action::ChooseSpellMode(mode));
    }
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

/// The targets `spell` may choose first.
fn cast_targets(state: &GameState, spell: ObjectId) -> Vec<Target> {
    let mut probe = state.clone();
    assert!(castable(&mut probe, spell));
    act(&mut probe, Action::CastSpell(spell));
    match next(&mut probe) {
        Decision::ChooseTargets { legal_targets, .. } => legal_targets,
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

/// Plays on with first answers until `stop` holds.
fn pass_until(state: &mut GameState, stop: impl Fn(&GameState) -> bool) {
    run_until(state, stop, |_, _| None);
}

/// P0 attacks with `attackers` in this turn's combat, then the game plays
/// on to P0's second main phase with an empty stack. `answer` answers other
/// choices.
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

/// P0 attacks with `attacker`; the creatures P1 may block it with.
fn legal_blockers(state: &mut GameState, attacker: ObjectId) -> Vec<ObjectId> {
    pass_until(state, |state| state.step == Step::DeclareAttackers);
    act(state, Action::DeclareAttackers(vec![attacker]));
    for _ in 0..50 {
        match next(state) {
            Decision::DeclareBlockers { legal_blockers, .. } => {
                return legal_blockers
                    .into_iter()
                    .find(|(candidate, _)| *candidate == attacker)
                    .map(|(_, blockers)| blockers)
                    .unwrap_or_default();
            }
            Decision::CastSpellOrPass { .. } => act(state, Action::Pass),
            Decision::OrderTriggers { pending, .. } => {
                act(state, Action::OrderTriggers((0..pending.len()).collect()))
            }
            other => panic!("expected blockers, got {other:?}"),
        }
    }
    panic!("no declare blockers decision");
}

fn hand_contains(state: &GameState, player: PlayerId, object: ObjectId) -> bool {
    state.players[player.index()].hand.contains(&object)
}

fn mana(state: &GameState, player: PlayerId, color: ManaColor) -> u8 {
    state.players[player.index()].mana_pool[color.pool_index()]
}

/// Plays `land` from P0's hand and settles its triggers with first answers.
fn play_land(state: &mut GameState, land: ObjectId) {
    next(state);
    act(state, Action::PlayLand(land));
    settle_first(state);
}

/// P1 casts a Lightning Bolt at `target` and passes, leaving it on the
/// stack with P0 holding priority.
fn opponent_bolts(state: &mut GameState, target: Target) -> ObjectId {
    state.priority_player = P1;
    let bolt = put(state, P1, "Lightning Bolt", Zone::Hand);
    pool(state, P1, &[ManaColor::R], 0);
    cast(state, bolt, &[target]);
    assert!(matches!(
        next(state),
        Decision::CastSpellOrPass { player: P1, .. }
    ));
    act(state, Action::Pass);
    bolt
}

fn life(state: &GameState, player: PlayerId) -> i32 {
    state.players[player.index()].life
}

/// A custom deck for a public session.
fn deck(rows: &[(&str, u32)]) -> CustomDeckV1 {
    CustomDeckV1 {
        cards: rows
            .iter()
            .map(|&(name, count)| CustomCardCountV1 {
                name: name.to_owned(),
                count,
            })
            .collect(),
        companion: None,
    }
}

fn has_subtype(state: &GameState, object: ObjectId, subtype: Subtype) -> bool {
    engine::effective_subtype_ids(state, object).contains(&subtype.stable_id())
}

fn has_type(state: &GameState, object: ObjectId, card_type: CardType) -> bool {
    engine::object_has_type(state, object, card_type)
}

fn to_next_main(state: &mut GameState, player: PlayerId) {
    pass_until(state, |s| s.active_player != player);
    pass_until(state, |s| {
        s.active_player == player
            && s.step == Step::Main1
            && s.stack.is_empty()
            && s.engine.pending_triggers.is_empty()
    });
}

// ---- Characteristics -----------------------------------------------------------

#[test]
fn c8b_cards_are_full() {
    for name in C8B_CARDS {
        let card = def(name);
        assert_eq!(card.capability, CardCapability::Full, "{name}");
        assert!(card.is_executable(), "{name}");
    }
    let insect = def("Green Insect Token");
    assert_eq!(insect.capability, CardCapability::Full);
    assert!(insect.is_token);
    assert_eq!((insect.power, insect.toughness), (Some(1), Some(1)));
    assert_eq!(insect.colors, &[ManaColor::G]);
    assert_eq!(insect.types, &[CardType::Creature]);
    assert_eq!(insect.subtypes, &[Subtype::Insect]);

    let image = def("Phantasmal Image");
    assert_eq!((image.power, image.toughness), (Some(0), Some(0)));
    assert_eq!(image.subtypes, &[Subtype::Illusion]);

    let spidey = def("Superior Spider-Man");
    assert_eq!((spidey.power, spidey.toughness), (Some(4), Some(4)));
    assert!(spidey.supertypes.contains(&Supertype::Legendary));
    assert_eq!(
        spidey.subtypes,
        &[Subtype::Spider, Subtype::Human, Subtype::Hero]
    );

    let tyrant = def("Vaultborn Tyrant");
    assert_eq!((tyrant.power, tyrant.toughness), (Some(6), Some(6)));
    assert!(tyrant.keywords.has(Keywords::TRAMPLE));
    assert_eq!(tyrant.subtypes, &[Subtype::Dinosaur]);

    let saheeli = def("Saheeli, Sublime Artificer");
    assert_eq!(saheeli.starting_loyalty, Some(5));
    assert!(saheeli.supertypes.contains(&Supertype::Legendary));
    assert!(saheeli.types.contains(&CardType::Planeswalker));
    assert_eq!(saheeli.subtypes, &[Subtype::Saheeli]);

    let nantuko = def("Springheart Nantuko");
    assert_eq!((nantuko.power, nantuko.toughness), (Some(1), Some(1)));
    assert!(nantuko.bestow.is_some());
    assert!(nantuko.types.contains(&CardType::Enchantment));
    assert!(nantuko.types.contains(&CardType::Creature));

    let phoenix = def("Detective's Phoenix");
    assert_eq!((phoenix.power, phoenix.toughness), (Some(2), Some(2)));
    assert!(phoenix.bestow.is_some());
    assert!(phoenix.keywords.has(Keywords::FLYING));
    assert!(phoenix.keywords.has(Keywords::HASTE));
}

// ---- Phantasmal Image ----------------------------------------------------------

#[test]
fn phantasmal_image_blocking_enduring_innocence_restores_both_death_triggers() {
    use mtg_kernel::state::{AbilitySourceContractV4, StackItemKind};

    // #945, drafted game 2632. The defending Image blocked its original.
    let mut state = plains();
    let innocence = put(&mut state, P0, "Enduring Innocence", Zone::Battlefield);
    let crypt = put(&mut state, P0, "Tormod's Crypt", Zone::Battlefield);
    let mother = put(&mut state, P0, "Mother of Runes", Zone::Hand);
    let image = put(&mut state, P1, "Phantasmal Image", Zone::Hand);
    pass_until(&mut state, |s| {
        s.active_player == P1 && s.step == Step::Main1
    });
    pool(&mut state, P1, &[ManaColor::U], 1);
    cast(&mut state, image, &[]);
    settle_option(&mut state, 1);
    let copied = AbilitySourceContractV4::capture(&state, image);
    assert_eq!(copied.card_def, id("Enduring Innocence"));
    assert_eq!(copied.zone, Zone::Battlefield);
    assert!(has_subtype(&state, image, Subtype::Illusion));

    pass_until(&mut state, |s| {
        s.active_player == P0 && s.step == Step::Main1
    });
    pool(&mut state, P0, &[ManaColor::W], 0);
    cast(&mut state, mother, &[]);
    settled(&mut state);
    assert!(legal_blockers(&mut state, innocence).contains(&image));
    act(
        &mut state,
        Action::DeclareBlockers(vec![(image, innocence)]),
    );
    pass_until(&mut state, |s| {
        s.step == Step::CombatDamage && !s.stack.is_empty()
    });

    // Both die. The nonactive player's trigger is above the original's,
    // and still belongs to the copy's battlefield incarnation.
    assert_eq!(zone(&state, innocence), Zone::Graveyard);
    assert_eq!(zone(&state, image), Zone::Graveyard);
    assert_eq!(state.objects.get(image).card_def, id("Phantasmal Image"));
    assert_eq!(state.stack.len(), 2);
    let original = &state.stack[0];
    let copy = &state.stack[1];
    assert_eq!(original.kind, StackItemKind::TriggeredAbility);
    assert_eq!((original.source, original.controller), (innocence, P0));
    assert_eq!(copy.kind, StackItemKind::TriggeredAbility);
    assert_eq!((copy.source, copy.controller), (image, P1));
    assert_eq!(copy.v4.ability_source_contract, Some(copied));

    let snapshot = serde_json::to_vec(&state).unwrap();
    let mut restored: GameState = serde_json::from_slice(&snapshot).unwrap();
    for branch in [&mut state, &mut restored] {
        // Mother of Runes is the sole creature left. Decline the new copy.
        assert!(matches!(
            settle(branch),
            Some(Decision::ChooseEffectOption { player: P1, source, option_count: 2 })
                if source == image
        ));
        act(branch, Action::ChooseEffectOption(0));
        settled(branch);
        for card in [image, innocence] {
            assert_eq!(zone(branch, card), Zone::Battlefield);
            assert!(has_type(branch, card, CardType::Enchantment));
            assert!(!has_type(branch, card, CardType::Creature));
        }
        let returned = branch.objects.get(image);
        assert_eq!(returned.card_def, id("Phantasmal Image"));
        assert_eq!(returned.controller, P1);
        assert_eq!(returned.zone_change_count, copied.zone_change_count + 2);
    }
    assert_eq!(
        serde_json::to_vec(&state).unwrap(),
        serde_json::to_vec(&restored).unwrap()
    );

    // Removing only P1's card in response leaves P0's return unaffected.
    let mut exiled: GameState = serde_json::from_slice(&snapshot).unwrap();
    activate(&mut exiled, crypt, 0, &[Target::Player(P1)]);
    settled(&mut exiled);
    assert_eq!(zone(&exiled, crypt), Zone::Graveyard);
    assert_eq!(zone(&exiled, image), Zone::Exile);
    assert_eq!(zone(&exiled, innocence), Zone::Battlefield);
    assert!(!has_type(&exiled, innocence, CardType::Creature));
}

#[test]
fn phantasmal_image_copies_creature_adds_illusion_triggers_etb_and_sacrifices_when_targeted() {
    let mut state = plains();
    let strix = put(&mut state, P1, "Baleful Strix", Zone::Battlefield);
    let image = put(&mut state, P0, "Phantasmal Image", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::U], 1);
    cast(&mut state, image, &[]);
    let mut saw_choice = false;
    settle_with(&mut state, |_, decision| match decision {
        Decision::ChooseEffectOption {
            source,
            option_count,
            ..
        } if source == image => {
            saw_choice = true;
            // Option 0 declines; option 1 copies Baleful Strix.
            assert_eq!(option_count, 2);
            Action::ChooseEffectOption(1)
        }
        other => first_answer(other),
    });
    assert!(saw_choice);
    assert_eq!(zone(&state, strix), Zone::Battlefield);
    assert_eq!(zone(&state, image), Zone::Battlefield);
    assert_eq!(engine::effective_name(&state, image), "Baleful Strix");
    assert_eq!(power_toughness(&state, image), (1, 1));
    assert!(keyword(&state, image, Keywords::FLYING));
    assert!(keyword(&state, image, Keywords::DEATHTOUCH));
    assert!(has_type(&state, image, CardType::Artifact));
    assert!(has_type(&state, image, CardType::Creature));
    assert!(has_subtype(&state, image, Subtype::Bird));
    assert!(has_subtype(&state, image, Subtype::Illusion));
    assert_eq!(
        state.players[0].hand.len(),
        1,
        "copied Baleful Strix ETB draw triggered"
    );

    // Becoming the target of a spell sacrifices Phantasmal Image before the
    // spell resolves, and it arrives in the graveyard as Phantasmal Image.
    let bolt = opponent_bolts(&mut state, Target::Object(image));
    assert_eq!(
        state.stack.len(),
        2,
        "sacrifice trigger sits above Lightning Bolt on the stack"
    );
    settled(&mut state);
    assert_eq!(zone(&state, image), Zone::Graveyard);
    assert_eq!(zone(&state, bolt), Zone::Graveyard);
    assert_eq!(state.objects.get(image).card_def, id("Phantasmal Image"));
    assert_eq!(state.objects.get(image).name, "Phantasmal Image");

    // Becoming the target of an ability (even your own) also sacrifices it.
    let mut state = plains();
    let elves = put(&mut state, P0, "Llanowar Elves", Zone::Battlefield);
    let mother = put(&mut state, P0, "Mother of Runes", Zone::Battlefield);
    let image = put(&mut state, P0, "Phantasmal Image", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::U], 1);
    cast(&mut state, image, &[]);
    // Candidates are P0's battlefield in order: [elves, mother] -> option 1 copies elves.
    settle_option(&mut state, 1);
    assert_eq!(zone(&state, image), Zone::Battlefield);
    assert_eq!(engine::effective_name(&state, image), "Llanowar Elves");
    assert!(has_subtype(&state, image, Subtype::Elf));
    assert!(has_subtype(&state, image, Subtype::Illusion));
    assert_eq!(zone(&state, elves), Zone::Battlefield);

    activate(&mut state, mother, 0, &[Target::Object(image)]);
    settled(&mut state);
    assert_eq!(
        zone(&state, image),
        Zone::Graveyard,
        "targeting with an activated ability triggers the Illusion sacrifice"
    );
}

#[test]
fn phantasmal_image_decline_empty_board_reanimate_and_dress_down() {
    // Empty battlefield: no copy choice is offered; 0/0 dies immediately to SBA.
    let mut state = plains();
    let image = put(&mut state, P0, "Phantasmal Image", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::U], 1);
    cast(&mut state, image, &[]);
    settled(&mut state);
    assert_eq!(zone(&state, image), Zone::Graveyard);

    // Declining the copy choice (option 0) enters as 0/0 and dies to SBA.
    let mut state = plains();
    let _elves = put(&mut state, P1, "Llanowar Elves", Zone::Battlefield);
    let image = put(&mut state, P0, "Phantasmal Image", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::U], 1);
    cast(&mut state, image, &[]);
    settle_option(&mut state, 0);
    assert_eq!(zone(&state, image), Zone::Graveyard);

    // Non-cast entry via Reanimate still offers the as-enters copy choice and
    // fires the copied creature's ETB trigger.
    let mut state = plains();
    let _strix = put(&mut state, P1, "Baleful Strix", Zone::Battlefield);
    let image = put(&mut state, P0, "Phantasmal Image", Zone::Graveyard);
    let reanimate = put(&mut state, P0, "Reanimate", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::B], 0);
    cast(&mut state, reanimate, &[Target::Object(image)]);
    settle_option(&mut state, 1);
    assert_eq!(zone(&state, image), Zone::Battlefield);
    assert_eq!(engine::effective_name(&state, image), "Baleful Strix");
    assert!(has_subtype(&state, image, Subtype::Illusion));
    assert_eq!(state.players[0].hand.len(), 1);

    // Dress Down removes the granted Illusion sacrifice trigger while active.
    let mut state = plains();
    let _wall = put(&mut state, P1, "Wall of Blossoms", Zone::Battlefield);
    let image = put(&mut state, P0, "Phantasmal Image", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::U], 1);
    cast(&mut state, image, &[]);
    settle_option(&mut state, 1);
    assert_eq!(power_toughness(&state, image), (0, 4));
    let dress = put(&mut state, P0, "Dress Down", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::U], 1);
    cast(&mut state, dress, &[]);
    settled(&mut state);
    opponent_bolts(&mut state, Target::Object(image));
    settled(&mut state);
    assert_eq!(
        zone(&state, image),
        Zone::Battlefield,
        "Dress Down suppresses Phantasmal Image's sacrifice trigger"
    );
    assert_eq!(state.objects.get(image).damage, 3);

    // Dress Down already on the battlefield suppresses the as-enters copy
    // replacement (CR 614.12), so Phantasmal Image enters as 0/0 and dies.
    let image2 = put(&mut state, P0, "Phantasmal Image", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::U], 1);
    cast(&mut state, image2, &[]);
    settled(&mut state);
    assert_eq!(
        zone(&state, image2),
        Zone::Graveyard,
        "Dress Down suppresses as-enters copy replacement"
    );
}

// ---- Superior Spider-Man -------------------------------------------------------

#[test]
fn superior_spider_man_mind_swap_overrides_name_cda_pt_subtypes_exiles_and_layer7b() {
    // Copying Nethergoyf in opponent's graveyard overrides its */*+1 CDA to 4/4
    // (CR 707.9d), sets name to Superior Spider-Man, adds Spider/Human/Hero to
    // Lhurgoyf, drops Legendary (Nethergoyf is nonlegendary), keeps Black color,
    // and exiles Nethergoyf via the reflexive trigger.
    let mut state = plains();
    let goyf = put(&mut state, P1, "Nethergoyf", Zone::Graveyard);
    // Give P0 3 distinct card types in graveyard so a real Nethergoyf would be 3/4.
    put(&mut state, P0, "Plains", Zone::Graveyard);
    put(&mut state, P0, "Lightning Bolt", Zone::Graveyard);
    put(&mut state, P0, "Sol Ring", Zone::Graveyard);
    let spidey = put(&mut state, P0, "Superior Spider-Man", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::U, ManaColor::B], 2);
    cast(&mut state, spidey, &[]);
    settle_option(&mut state, 1);

    assert_eq!(zone(&state, spidey), Zone::Battlefield);
    assert_eq!(
        zone(&state, goyf),
        Zone::Exile,
        "reflexive trigger exiled copied graveyard card"
    );
    assert_eq!(
        engine::effective_name(&state, spidey),
        "Superior Spider-Man"
    );
    assert_eq!(
        power_toughness(&state, spidey),
        (4, 4),
        "4/4 copy override replaces Nethergoyf's */*+1 CDA"
    );
    assert!(has_subtype(&state, spidey, Subtype::Lhurgoyf));
    assert!(has_subtype(&state, spidey, Subtype::Spider));
    assert!(has_subtype(&state, spidey, Subtype::Human));
    assert!(has_subtype(&state, spidey, Subtype::Hero));
    assert!(
        !engine::effective_supertypes(&state, spidey).contains(&Supertype::Legendary),
        "not Legendary when copying a nonlegendary creature card"
    );
    assert_eq!(
        engine::object_color_mask(&state, spidey),
        mana_color_mask(ManaColor::B),
        "retains copied card's colors"
    );

    // Layer 7b base P/T setters (Oko's +1 Elk) still override Superior Spider-Man's
    // Layer 1 copy-modified 4/4.
    let oko = put(&mut state, P0, "Oko, Thief of Crowns", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::G, ManaColor::U], 1);
    cast(&mut state, oko, &[]);
    settled(&mut state);
    activate(&mut state, oko, 1, &[Target::Object(spidey)]);
    settled(&mut state);
    assert_eq!(
        power_toughness(&state, spidey),
        (3, 3),
        "Oko Layer 7b 3/3 wins over Layer 1 4/4 copy override"
    );

    // Copying a creature with an ETB trigger (Baleful Strix in own graveyard)
    // fires the copied ETB AND exiles the graveyard card.
    let mut state = plains();
    let strix = put(&mut state, P0, "Baleful Strix", Zone::Graveyard);
    let spidey = put(&mut state, P0, "Superior Spider-Man", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::U, ManaColor::B], 2);
    cast(&mut state, spidey, &[]);
    settle_option(&mut state, 1);
    assert_eq!(zone(&state, spidey), Zone::Battlefield);
    assert_eq!(zone(&state, strix), Zone::Exile);
    assert_eq!(power_toughness(&state, spidey), (4, 4));
    assert!(keyword(&state, spidey, Keywords::FLYING));
    assert!(keyword(&state, spidey, Keywords::DEATHTOUCH));
    assert!(has_type(&state, spidey, CardType::Artifact));
    assert!(has_subtype(&state, spidey, Subtype::Bird));
    assert!(has_subtype(&state, spidey, Subtype::Spider));
    assert_eq!(
        state.players[0].hand.len(),
        1,
        "copied Baleful Strix ETB drew a card"
    );
}

#[test]
fn superior_spider_man_legend_rule_decline_reanimate_and_exile_fizzle() {
    // Copying a nonlegendary creature yields a nonlegendary "Superior Spider-Man",
    // which coexists with an uncopied Legendary "Superior Spider-Man".
    let mut state = plains();
    let elves = put(&mut state, P0, "Llanowar Elves", Zone::Graveyard);
    let spidey1 = put(&mut state, P0, "Superior Spider-Man", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::U, ManaColor::B], 2);
    cast(&mut state, spidey1, &[]);
    settle_option(&mut state, 1);
    assert_eq!(zone(&state, elves), Zone::Exile);
    assert!(!engine::effective_supertypes(&state, spidey1).contains(&Supertype::Legendary));

    let spidey2 = put(&mut state, P0, "Superior Spider-Man", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::U, ManaColor::B], 2);
    cast(&mut state, spidey2, &[]);
    settled(&mut state);
    assert_eq!(zone(&state, spidey1), Zone::Battlefield);
    assert_eq!(zone(&state, spidey2), Zone::Battlefield);

    // Copying a Legendary creature (Ragavan) produces a Legendary "Superior
    // Spider-Man" that triggers the Legend Rule with the Legendary spidey2.
    let ragavan = put(&mut state, P1, "Ragavan, Nimble Pilferer", Zone::Graveyard);
    let spidey3 = put(&mut state, P0, "Superior Spider-Man", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::U, ManaColor::B], 2);
    cast(&mut state, spidey3, &[]);
    let mut saw_legend_rule = false;
    settle_with(&mut state, |_, decision| match decision {
        Decision::ChooseEffectOption { source, .. } if source == spidey3 => {
            Action::ChooseEffectOption(1)
        }
        Decision::ChooseLegendPermanent { candidates, .. } => {
            saw_legend_rule = true;
            assert!(candidates.contains(&spidey2));
            assert!(candidates.contains(&spidey3));
            assert!(
                !candidates.contains(&spidey1),
                "nonlegendary Superior Spider-Man is exempt from the legend rule"
            );
            Action::ChooseLegendPermanent(spidey3)
        }
        other => first_answer(other),
    });
    assert!(saw_legend_rule);
    assert_eq!(zone(&state, spidey1), Zone::Battlefield);
    assert_eq!(zone(&state, spidey2), Zone::Graveyard);
    assert_eq!(zone(&state, spidey3), Zone::Battlefield);
    assert_eq!(zone(&state, ragavan), Zone::Exile);

    // Declining Mind Swap keeps Superior Spider-Man as 4/4 Legendary and leaves
    // the graveyard card in the graveyard.
    let mut state = plains();
    let elves = put(&mut state, P0, "Llanowar Elves", Zone::Graveyard);
    let spidey = put(&mut state, P0, "Superior Spider-Man", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::U, ManaColor::B], 2);
    cast(&mut state, spidey, &[]);
    settle_option(&mut state, 0);
    assert_eq!(zone(&state, spidey), Zone::Battlefield);
    assert_eq!(zone(&state, elves), Zone::Graveyard);
    assert!(engine::effective_supertypes(&state, spidey).contains(&Supertype::Legendary));

    // Non-cast entry via Reanimate offers Mind Swap cleanly, and if the copied
    // card leaves the graveyard before the reflexive exile trigger resolves, it
    // does nothing cleanly.
    let mut state = plains();
    let elves = put(&mut state, P1, "Llanowar Elves", Zone::Graveyard);
    let spidey = put(&mut state, P0, "Superior Spider-Man", Zone::Graveyard);
    let reanimate = put(&mut state, P0, "Reanimate", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::B], 0);
    cast(&mut state, reanimate, &[Target::Object(spidey)]);
    let mut chose = false;
    for _ in 0..50 {
        match next(&mut state) {
            Decision::ChooseEffectOption { source, .. } if source == spidey => {
                act(&mut state, Action::ChooseEffectOption(1));
                chose = true;
            }
            Decision::CastSpellOrPass { .. } if chose && !state.stack.is_empty() => break,
            Decision::CastSpellOrPass { .. } => act(&mut state, Action::Pass),
            other => panic!("unexpected {other:?}"),
        }
    }
    assert!(chose);
    // Remove Llanowar Elves from P1's graveyard before the reflexive trigger resolves.
    event::propose_and_commit(&mut state, ProposedEvent::zone_change(elves, Zone::Hand));
    settled(&mut state);
    assert_eq!(zone(&state, spidey), Zone::Battlefield);
    assert_eq!(zone(&state, elves), Zone::Hand);
}

// ---- Vaultborn Tyrant ----------------------------------------------------------

#[test]
fn vaultborn_tyrant_trample_etb_threshold_controller_and_dredge() {
    let mut state = plains();
    let tyrant = put(&mut state, P0, "Vaultborn Tyrant", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::G, ManaColor::G], 5);
    cast(&mut state, tyrant, &[]);
    settled(&mut state);
    assert_eq!(zone(&state, tyrant), Zone::Battlefield);
    assert!(keyword(&state, tyrant, Keywords::TRAMPLE));
    assert_eq!(life(&state, P0), 23, "own entry gained 3 life");
    assert_eq!(state.players[0].hand.len(), 1, "own entry drew 1 card");

    // Creature with power < 4 does not trigger Vaultborn Tyrant.
    let elves = put(&mut state, P0, "Llanowar Elves", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::G], 0);
    cast(&mut state, elves, &[]);
    settled(&mut state);
    assert_eq!(life(&state, P0), 23);
    assert_eq!(state.players[0].hand.len(), 1);

    // Another controlled creature with power 4 triggers Vaultborn Tyrant.
    let spidey = put(&mut state, P0, "Superior Spider-Man", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::U, ManaColor::B], 2);
    cast(&mut state, spidey, &[]);
    settled(&mut state);
    assert_eq!(life(&state, P0), 26);
    assert_eq!(state.players[0].hand.len(), 2);

    // Opponent's power >= 4 creature does NOT trigger P0's Vaultborn Tyrant.
    to_next_main(&mut state, P1);
    let opp_tyrant = put(&mut state, P1, "Vaultborn Tyrant", Zone::Hand);
    pool(&mut state, P1, &[ManaColor::G, ManaColor::G], 5);
    cast(&mut state, opp_tyrant, &[]);
    settled(&mut state);
    assert_eq!(life(&state, P0), 26);
    assert_eq!(life(&state, P1), 23);

    // Draw uses the resumable draw path, so Dredge (Stinkweed Imp) replaces it.
    let mut state = plains();
    let imp = put(&mut state, P0, "Stinkweed Imp", Zone::Graveyard);
    let tyrant = put(&mut state, P0, "Vaultborn Tyrant", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::G, ManaColor::G], 5);
    cast(&mut state, tyrant, &[]);
    let mut dredged = false;
    settle_with(&mut state, |_, decision| match decision {
        Decision::ChooseEffectTargets {
            legal_targets,
            can_finish: true,
            ..
        } if legal_targets.contains(&Target::Object(imp)) => {
            dredged = true;
            Action::ChooseEffectTarget(Target::Object(imp))
        }
        other => first_answer(other),
    });
    assert!(dredged, "Vaultborn Tyrant's draw is replaceable by Dredge");
    assert_eq!(life(&state, P0), 23);
    assert!(hand_contains(&state, P0, imp));
    assert_eq!(state.players[0].graveyard.len(), 5);
}

#[test]
fn vaultborn_tyrant_nontoken_dies_creates_artifact_token_copy_and_inherits_copy_mods() {
    let mut state = plains();
    let tyrant = put(&mut state, P0, "Vaultborn Tyrant", Zone::Battlefield);
    // Kill Vaultborn Tyrant with Wrath of God.
    let wrath = put(&mut state, P0, "Wrath of God", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::W, ManaColor::W], 2);
    cast(&mut state, wrath, &[]);
    settled(&mut state);
    assert_eq!(zone(&state, tyrant), Zone::Graveyard);
    let copies = named(&state, P0, "Vaultborn Tyrant");
    assert_eq!(copies.len(), 1, "nontoken dies trigger created one copy");
    let copy = copies[0];
    assert!(state.objects.get(copy).v4.is_token);
    assert!(has_type(&state, copy, CardType::Artifact));
    assert!(has_type(&state, copy, CardType::Creature));
    assert!(has_subtype(&state, copy, Subtype::Dinosaur));
    assert!(keyword(&state, copy, Keywords::TRAMPLE));
    assert_eq!(power_toughness(&state, copy), (6, 6));
    assert_eq!(
        life(&state, P0),
        23,
        "artifact token copy triggered its own ETB for +3 life"
    );
    assert_eq!(
        state.players[0].hand.len(),
        1,
        "artifact token copy triggered its own ETB to draw 1"
    );

    // When the token copy dies, "if it's not a token" prevents another copy.
    let wrath2 = put(&mut state, P0, "Wrath of God", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::W, ManaColor::W], 2);
    cast(&mut state, wrath2, &[]);
    settled(&mut state);
    assert!(
        named(&state, P0, "Vaultborn Tyrant").is_empty(),
        "token copy must not create a second token copy on death"
    );

    // Nontoken Phantasmal Image copying Vaultborn Tyrant dies to Wrath of God:
    // the created token copy inherits Artifact, Illusion, and the Illusion
    // sacrifice trigger, while Phantasmal Image arrives in graveyard as itself.
    let mut state = plains();
    let original = put(&mut state, P1, "Vaultborn Tyrant", Zone::Battlefield);
    let image = put(&mut state, P0, "Phantasmal Image", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::U], 1);
    cast(&mut state, image, &[]);
    settle_option(&mut state, 1);
    assert_eq!(zone(&state, original), Zone::Battlefield);
    assert_eq!(life(&state, P0), 23);

    let wrath = put(&mut state, P0, "Wrath of God", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::W, ManaColor::W], 2);
    cast(&mut state, wrath, &[]);
    settled(&mut state);
    assert_eq!(zone(&state, image), Zone::Graveyard);
    assert_eq!(state.objects.get(image).card_def, id("Phantasmal Image"));
    let p0_copies = named(&state, P0, "Vaultborn Tyrant");
    assert_eq!(p0_copies.len(), 1);
    let token_copy = p0_copies[0];
    assert!(state.objects.get(token_copy).v4.is_token);
    assert!(has_type(&state, token_copy, CardType::Artifact));
    assert!(has_subtype(&state, token_copy, Subtype::Illusion));
    assert!(has_subtype(&state, token_copy, Subtype::Dinosaur));
    // Targeting the Illusion token copy sacrifices it!
    opponent_bolts(&mut state, Target::Object(token_copy));
    settled(&mut state);
    assert!(named(&state, P0, "Vaultborn Tyrant").is_empty());
}

// ---- Saheeli, Sublime Artificer ------------------------------------------------

#[test]
fn saheeli_hybrid_cast_loyalty_and_noncreature_servo_trigger() {
    // Castable with {1}{U}{R}, {1}{U}{U}, or {1}{R}{R}; enters with 5 loyalty.
    for colors in [
        [ManaColor::U, ManaColor::R],
        [ManaColor::U, ManaColor::U],
        [ManaColor::R, ManaColor::R],
    ] {
        let mut state = plains();
        let saheeli = put(&mut state, P0, "Saheeli, Sublime Artificer", Zone::Hand);
        pool(&mut state, P0, &colors, 1);
        cast(&mut state, saheeli, &[]);
        settled(&mut state);
        assert_eq!(zone(&state, saheeli), Zone::Battlefield);
        assert_eq!(loyalty(&state, saheeli), Some(5));
    }

    let mut state = plains();
    let saheeli = put(&mut state, P0, "Saheeli, Sublime Artificer", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::U, ManaColor::R], 1);
    cast(&mut state, saheeli, &[]);
    settled(&mut state);

    // Noncreature spell (Sol Ring) creates a 1/1 colorless Servo artifact creature token.
    let ring = put(&mut state, P0, "Sol Ring", Zone::Hand);
    pool(&mut state, P0, &[], 1);
    cast(&mut state, ring, &[]);
    settled(&mut state);
    let servos = named(&state, P0, "Servo Token");
    assert_eq!(servos.len(), 1);
    assert_eq!(power_toughness(&state, servos[0]), (1, 1));
    assert!(has_type(&state, servos[0], CardType::Artifact));
    assert!(has_type(&state, servos[0], CardType::Creature));
    assert!(has_subtype(&state, servos[0], Subtype::Servo));
    assert_eq!(engine::object_color_mask(&state, servos[0]), 0);

    // Creature spell (Llanowar Elves) does NOT trigger Saheeli.
    let elves = put(&mut state, P0, "Llanowar Elves", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::G], 0);
    cast(&mut state, elves, &[]);
    settled(&mut state);
    assert_eq!(named(&state, P0, "Servo Token").len(), 1);

    // Bestow spell (Springheart Nantuko mode 1) is a noncreature Enchantment
    // spell on the stack, so it triggers Saheeli!
    let nantuko = put(&mut state, P0, "Springheart Nantuko", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::G], 1);
    cast_mode(&mut state, nantuko, 1, &[Target::Object(elves)]);
    settled(&mut state);
    assert_eq!(named(&state, P0, "Servo Token").len(), 2);
}

#[test]
fn saheeli_minus_two_copies_until_end_of_turn_rechecks_targets_and_reverts_at_cleanup() {
    let mut state = plains();
    let saheeli = put(&mut state, P0, "Saheeli, Sublime Artificer", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::U, ManaColor::R], 1);
    cast(&mut state, saheeli, &[]);
    settled(&mut state);

    // With only one artifact and no other artifact/creature, -2 is not activatable.
    let ring = put(&mut state, P0, "Sol Ring", Zone::Battlefield);
    let _opp_ring = put(&mut state, P1, "Sol Ring", Zone::Battlefield);
    assert!(
        !activatable(&mut state, saheeli, 0),
        "needs another controlled artifact or creature as second target"
    );

    // Add a controlled creature (Vaultborn Tyrant): now -2 is legal, with slot 0
    // restricted to controlled artifacts and slot 1 excluding slot 0.
    let tyrant = put(&mut state, P0, "Vaultborn Tyrant", Zone::Battlefield);
    assert!(activatable(&mut state, saheeli, 0));
    act(&mut state, Action::ActivateAbility(saheeli, 0));
    match next(&mut state) {
        Decision::ChooseTargets { legal_targets, .. } => {
            assert_eq!(legal_targets, vec![Target::Object(ring)]);
            act(&mut state, Action::ChooseTarget(Target::Object(ring)));
        }
        other => panic!("expected first target prompt, got {other:?}"),
    }
    match next(&mut state) {
        Decision::ChooseTargets { legal_targets, .. } => {
            assert_eq!(legal_targets, vec![Target::Object(tyrant)]);
            act(&mut state, Action::ChooseTarget(Target::Object(tyrant)));
        }
        other => panic!("expected second target prompt, got {other:?}"),
    }
    settled(&mut state);
    assert_eq!(loyalty(&state, saheeli), Some(3));
    assert_eq!(engine::effective_name(&state, ring), "Vaultborn Tyrant");
    assert_eq!(power_toughness(&state, ring), (6, 6));
    assert!(keyword(&state, ring, Keywords::TRAMPLE));
    assert!(has_type(&state, ring, CardType::Artifact));
    assert!(has_type(&state, ring, CardType::Creature));
    assert!(has_subtype(&state, ring, Subtype::Dinosaur));

    // At cleanup (advancing to P1's main phase), Sol Ring reverts cleanly.
    to_next_main(&mut state, P1);
    assert_eq!(engine::effective_name(&state, ring), "Sol Ring");
    assert!(has_type(&state, ring, CardType::Artifact));
    assert!(!has_type(&state, ring, CardType::Creature));

    // If either target becomes illegal before resolution, no copy happens.
    to_next_main(&mut state, P0);
    let elves = put(&mut state, P0, "Llanowar Elves", Zone::Battlefield);
    activate(
        &mut state,
        saheeli,
        0,
        &[Target::Object(ring), Target::Object(elves)],
    );
    next(&mut state);
    opponent_bolts(&mut state, Target::Object(elves));
    settled(&mut state);
    assert_eq!(zone(&state, elves), Zone::Graveyard);
    assert_eq!(
        engine::effective_name(&state, ring),
        "Sol Ring",
        "illegal second target prevents copying"
    );
    assert!(!has_type(&state, ring, CardType::Creature));
}

// ---- Springheart Nantuko -------------------------------------------------------

#[test]
fn springheart_nantuko_normal_cast_and_unattached_landfall_creates_insect_without_prompt() {
    let mut state = plains();
    let nantuko = put(&mut state, P0, "Springheart Nantuko", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::G], 1);
    cast_mode(&mut state, nantuko, 0, &[]);
    settled(&mut state);
    assert_eq!(zone(&state, nantuko), Zone::Battlefield);
    assert_eq!(power_toughness(&state, nantuko), (1, 1));
    assert!(has_type(&state, nantuko, CardType::Enchantment));
    assert!(has_type(&state, nantuko, CardType::Creature));
    assert!(has_subtype(&state, nantuko, Subtype::Insect));
    assert!(has_subtype(&state, nantuko, Subtype::Monk));

    // Even with {1}{G} floating, unattached Landfall must NOT prompt and must
    // directly create a 1/1 Green Insect Token.
    pool(&mut state, P0, &[ManaColor::G], 1);
    let forest = put(&mut state, P0, "Forest", Zone::Hand);
    next(&mut state);
    act(&mut state, Action::PlayLand(forest));
    settled(&mut state);
    let insects = named(&state, P0, "Green Insect Token");
    assert_eq!(insects.len(), 1);
    assert_eq!(power_toughness(&state, insects[0]), (1, 1));
    assert_eq!(
        engine::object_color_mask(&state, insects[0]),
        mana_color_mask(ManaColor::G)
    );
    assert_eq!(mana(&state, P0, ManaColor::G), 1, "mana untouched");
    assert_eq!(mana(&state, P0, ManaColor::C), 1, "mana untouched");
}

#[test]
fn springheart_nantuko_bestow_landfall_copy_decline_opponent_host_detach_and_fizzle() {
    let mut state = plains();
    let strix = put(&mut state, P0, "Baleful Strix", Zone::Battlefield);
    let nantuko = put(&mut state, P0, "Springheart Nantuko", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::G], 1);
    cast_mode(&mut state, nantuko, 1, &[Target::Object(strix)]);
    settled(&mut state);

    assert_eq!(zone(&state, nantuko), Zone::Battlefield);
    assert!(has_type(&state, nantuko, CardType::Enchantment));
    assert!(!has_type(&state, nantuko, CardType::Creature));
    assert!(has_subtype(&state, nantuko, Subtype::Aura));
    assert_eq!(
        power_toughness(&state, strix),
        (2, 2),
        "enchanted creature gets +1/+1"
    );

    // Landfall with {1}{G}: choosing option 0 pays {1}{G} and creates a token
    // copy of Baleful Strix (triggering its ETB draw) and NO Insect token.
    pool(&mut state, P0, &[ManaColor::G], 1);
    let forest1 = put(&mut state, P0, "Forest", Zone::Hand);
    next(&mut state);
    act(&mut state, Action::PlayLand(forest1));
    let mut saw_pay_prompt = false;
    settle_with(&mut state, |_, decision| match decision {
        Decision::ChooseEffectOption { option_count, .. } => {
            saw_pay_prompt = true;
            assert_eq!(option_count, 2);
            Action::ChooseEffectOption(0)
        }
        other => first_answer(other),
    });
    assert!(saw_pay_prompt);
    assert_eq!(mana(&state, P0, ManaColor::G), 0);
    assert_eq!(mana(&state, P0, ManaColor::C), 0);
    assert_eq!(named(&state, P0, "Baleful Strix").len(), 2);
    assert!(named(&state, P0, "Green Insect Token").is_empty());
    assert_eq!(state.players[0].hand.len(), 1, "token Strix drew a card");

    // Next turn: declining option 1 keeps {1}{G} and creates a Green Insect Token.
    to_next_main(&mut state, P0);
    pool(&mut state, P0, &[ManaColor::G], 1);
    let forest2 = put(&mut state, P0, "Forest", Zone::Hand);
    next(&mut state);
    act(&mut state, Action::PlayLand(forest2));
    settle_option(&mut state, 1);
    assert_eq!(mana(&state, P0, ManaColor::G), 1);
    assert_eq!(named(&state, P0, "Baleful Strix").len(), 2);
    assert_eq!(named(&state, P0, "Green Insect Token").len(), 1);

    // When enchanted Baleful Strix dies, Springheart Nantuko unattaches and
    // becomes a 1/1 Enchantment Creature - Insect Monk (survives SBA).
    let bolt = put(&mut state, P0, "Lightning Bolt", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::R], 0);
    cast(&mut state, bolt, &[Target::Object(strix)]);
    settled(&mut state);
    assert_eq!(zone(&state, strix), Zone::Graveyard);
    assert_eq!(zone(&state, nantuko), Zone::Battlefield);
    assert!(has_type(&state, nantuko, CardType::Creature));
    assert!(has_subtype(&state, nantuko, Subtype::Insect));
    assert!(!has_subtype(&state, nantuko, Subtype::Aura));

    // Bestowed onto an opponent's creature: Landfall does NOT prompt {1}{G}
    // ("attached to a creature you control") and directly makes an Insect.
    let mut state = plains();
    let opp_elves = put(&mut state, P1, "Llanowar Elves", Zone::Battlefield);
    let nantuko = put(&mut state, P0, "Springheart Nantuko", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::G], 1);
    cast_mode(&mut state, nantuko, 1, &[Target::Object(opp_elves)]);
    settled(&mut state);
    assert_eq!(power_toughness(&state, opp_elves), (2, 2));
    pool(&mut state, P0, &[ManaColor::G], 1);
    let forest = put(&mut state, P0, "Forest", Zone::Hand);
    next(&mut state);
    act(&mut state, Action::PlayLand(forest));
    settled(&mut state);
    assert_eq!(named(&state, P0, "Green Insect Token").len(), 1);
    assert_eq!(mana(&state, P0, ManaColor::G), 1, "no payment offered");

    // CR 702.103f: if Bestow target leaves while on stack, resolves as creature.
    let mut state = plains();
    let elves = put(&mut state, P0, "Llanowar Elves", Zone::Battlefield);
    let nantuko = put(&mut state, P0, "Springheart Nantuko", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::G], 1);
    cast_mode(&mut state, nantuko, 1, &[Target::Object(elves)]);
    next(&mut state);
    opponent_bolts(&mut state, Target::Object(elves));
    settled(&mut state);
    assert_eq!(zone(&state, elves), Zone::Graveyard);
    assert_eq!(zone(&state, nantuko), Zone::Battlefield);
    assert!(has_type(&state, nantuko, CardType::Creature));
    assert_eq!(power_toughness(&state, nantuko), (1, 1));
}

#[test]
fn springheart_nantuko_bestow_from_graveyard_via_lurrus_consumes_permission_and_restores() {
    let mut state = plains();
    let _lurrus = put(&mut state, P0, "Lurrus of the Dream-Den", Zone::Battlefield);
    let elves = put(&mut state, P0, "Llanowar Elves", Zone::Battlefield);
    let nantuko = put(&mut state, P0, "Springheart Nantuko", Zone::Graveyard);
    let mystic = put(&mut state, P0, "Elvish Mystic", Zone::Graveyard);
    pool(&mut state, P0, &[ManaColor::G, ManaColor::G], 1);

    assert!(castable(&mut state, nantuko));
    assert!(castable(&mut state, mystic));
    cast_mode(&mut state, nantuko, 1, &[Target::Object(elves)]);

    // Finalized Bestow-from-graveyard spell sits on the stack without halting.
    assert!(matches!(next(&mut state), Decision::CastSpellOrPass { .. }));
    assert_eq!(state.stack.len(), 1);
    assert_eq!(state.stack[0].source, nantuko);
    assert_eq!(
        state.stack[0].v4.cast_method,
        Some(mtg_kernel::state::CastMethodV4::Bestow)
    );

    // Snapshot restore validation while the Bestow-from-graveyard spell is on the stack.
    let snapshot = serde_json::to_string(&state).expect("serialize stack snapshot");
    let mut restored: GameState =
        serde_json::from_str(&snapshot).expect("deserialize stack snapshot");
    settled(&mut restored);
    assert_eq!(zone(&restored, nantuko), Zone::Battlefield);
    assert!(has_type(&restored, nantuko, CardType::Enchantment));
    assert!(!has_type(&restored, nantuko, CardType::Creature));
    assert!(has_subtype(&restored, nantuko, Subtype::Aura));
    assert_eq!(power_toughness(&restored, elves), (2, 2));

    // Resolve on the live state and verify Lurrus's once-per-turn permission is consumed.
    settled(&mut state);
    assert_eq!(zone(&state, nantuko), Zone::Battlefield);
    assert!(has_type(&state, nantuko, CardType::Enchantment));
    assert!(!has_type(&state, nantuko, CardType::Creature));
    assert!(has_subtype(&state, nantuko, Subtype::Aura));
    assert_eq!(power_toughness(&state, elves), (2, 2));
    assert_eq!(mana(&state, P0, ManaColor::G), 1);
    assert!(
        !castable(&mut state, mystic),
        "Bestow cast via Lurrus must consume Lurrus's once-per-turn graveyard permission"
    );

    // Next turn Lurrus's permission refreshes.
    to_next_main(&mut state, P0);
    pool(&mut state, P0, &[ManaColor::G], 0);
    assert!(castable(&mut state, mystic));
}

#[test]
fn springheart_nantuko_bestow_from_graveyard_via_serra_paragon_consumes_permission_and_grants_dies()
{
    let mut state = plains();
    let _paragon = put(&mut state, P0, "Serra Paragon", Zone::Battlefield);
    let elves = put(&mut state, P0, "Llanowar Elves", Zone::Battlefield);
    let nantuko = put(&mut state, P0, "Springheart Nantuko", Zone::Graveyard);
    let mystic = put(&mut state, P0, "Elvish Mystic", Zone::Graveyard);
    pool(&mut state, P0, &[ManaColor::G, ManaColor::G], 1);

    assert!(castable(&mut state, nantuko));
    assert!(castable(&mut state, mystic));
    cast_mode(&mut state, nantuko, 1, &[Target::Object(elves)]);

    // Finalized Bestow-from-graveyard spell sits on the stack without halting.
    assert!(matches!(next(&mut state), Decision::CastSpellOrPass { .. }));
    assert_eq!(state.stack.len(), 1);
    assert_eq!(state.stack[0].source, nantuko);
    assert_eq!(
        state.stack[0].v4.cast_method,
        Some(mtg_kernel::state::CastMethodV4::Bestow)
    );

    // Snapshot restore validation while the Bestow-from-graveyard spell is on the stack.
    let snapshot = serde_json::to_string(&state).expect("serialize stack snapshot");
    let mut restored: GameState =
        serde_json::from_str(&snapshot).expect("deserialize stack snapshot");
    settled(&mut restored);
    assert_eq!(zone(&restored, nantuko), Zone::Battlefield);
    assert!(has_type(&restored, nantuko, CardType::Enchantment));
    assert!(!has_type(&restored, nantuko, CardType::Creature));
    assert!(has_subtype(&restored, nantuko, Subtype::Aura));
    assert_eq!(power_toughness(&restored, elves), (2, 2));

    // Resolve and verify Serra Paragon's once-per-turn permission is consumed.
    settled(&mut state);
    assert_eq!(zone(&state, nantuko), Zone::Battlefield);
    assert!(has_type(&state, nantuko, CardType::Enchantment));
    assert!(!has_type(&state, nantuko, CardType::Creature));
    assert!(has_subtype(&state, nantuko, Subtype::Aura));
    assert_eq!(power_toughness(&state, elves), (2, 2));
    assert_eq!(mana(&state, P0, ManaColor::G), 1);
    assert!(
        !castable(&mut state, mystic),
        "Bestow cast via Serra Paragon must consume Serra Paragon's once-per-turn permission"
    );

    // Serra Paragon's granted dies trigger transferred to the Bestow Aura:
    // destroying Nantuko exiles it and gains 2 life.
    let life_before = life(&state, P0);
    let destroy = put(&mut state, P0, "Disenchant", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::W], 1);
    cast(&mut state, destroy, &[Target::Object(nantuko)]);
    settled(&mut state);
    assert_eq!(
        zone(&state, nantuko),
        Zone::Exile,
        "Bestow Aura cast via Serra Paragon exiles itself on death"
    );
    assert_eq!(life(&state, P0), life_before + 2);

    // Detective's Phoenix cast from graveyard via its OWN Bestow ability does
    // NOT consume Serra Paragon's once-per-turn permission.
    let mut state = plains();
    let _paragon = put(&mut state, P0, "Serra Paragon", Zone::Battlefield);
    let elves = put(&mut state, P0, "Llanowar Elves", Zone::Battlefield);
    let phoenix = put(&mut state, P0, "Detective's Phoenix", Zone::Graveyard);
    let _tyrant = put(&mut state, P0, "Vaultborn Tyrant", Zone::Graveyard);
    let mystic = put(&mut state, P0, "Elvish Mystic", Zone::Graveyard);
    pool(&mut state, P0, &[ManaColor::R, ManaColor::G], 0);
    assert!(castable(&mut state, phoenix));
    cast_mode(&mut state, phoenix, 1, &[Target::Object(elves)]);
    settle_first(&mut state);
    assert_eq!(zone(&state, phoenix), Zone::Battlefield);
    assert!(
        castable(&mut state, mystic),
        "Detective's Phoenix's own graveyard Bestow must not consume Serra Paragon"
    );
}

#[test]
fn springheart_nantuko_library_bestow_future_sight_allowed_and_citadel_normal_only() {
    // Future Sight: pays ordinary mana cost, so Bestow from library top is legal
    // and survives snapshot restore on the stack.
    let mut state = plains();
    let _future_sight = put(&mut state, P0, "Future Sight", Zone::Battlefield);
    let elves = put(&mut state, P0, "Llanowar Elves", Zone::Battlefield);
    let nantuko = put(&mut state, P0, "Springheart Nantuko", Zone::Library);
    pool(&mut state, P0, &[ManaColor::G], 1);

    assert!(castable(&mut state, nantuko));
    cast_mode(&mut state, nantuko, 1, &[Target::Object(elves)]);
    assert!(matches!(next(&mut state), Decision::CastSpellOrPass { .. }));
    assert_eq!(state.stack.len(), 1);
    assert_eq!(
        state.stack[0].v4.cast_method,
        Some(mtg_kernel::state::CastMethodV4::Bestow)
    );
    let snapshot = serde_json::to_string(&state).expect("serialize library bestow snapshot");
    let mut restored: GameState =
        serde_json::from_str(&snapshot).expect("deserialize library bestow snapshot");
    settled(&mut restored);
    assert_eq!(zone(&restored, nantuko), Zone::Battlefield);
    assert!(has_subtype(&restored, nantuko, Subtype::Aura));
    assert_eq!(power_toughness(&restored, elves), (2, 2));

    settled(&mut state);
    assert_eq!(zone(&state, nantuko), Zone::Battlefield);
    assert!(has_subtype(&state, nantuko, Subtype::Aura));
    assert_eq!(power_toughness(&state, elves), (2, 2));

    // Bolas's Citadel: life payment is an alternative cost (CR 118.9a), so Bestow
    // is NOT offered; casting from library top casts directly as a creature paying 2 life.
    let mut state = plains();
    let _citadel = put(&mut state, P0, "Bolas's Citadel", Zone::Battlefield);
    let _elves = put(&mut state, P0, "Llanowar Elves", Zone::Battlefield);
    let nantuko = put(&mut state, P0, "Springheart Nantuko", Zone::Library);
    pool(&mut state, P0, &[ManaColor::G], 1);
    let life_before = life(&state, P0);

    assert!(castable(&mut state, nantuko));
    act(&mut state, Action::CastSpell(nantuko));
    // Must finalize directly as a creature without offering ChooseSpellMode for Bestow.
    assert!(matches!(next(&mut state), Decision::CastSpellOrPass { .. }));
    assert_eq!(state.stack.len(), 1);
    assert_eq!(
        state.stack[0].v4.cast_method,
        Some(mtg_kernel::state::CastMethodV4::Normal)
    );
    settled(&mut state);
    assert_eq!(zone(&state, nantuko), Zone::Battlefield);
    assert!(has_type(&state, nantuko, CardType::Creature));
    assert_eq!(life(&state, P0), life_before - 2);
    assert_eq!(mana(&state, P0, ManaColor::G), 1);
}

#[test]
fn springheart_nantuko_library_bestow_with_future_sight_and_citadel_overlap() {
    use mtg_kernel::state::{CastMethodV4, SpellCastRouteV4};

    // Both Future Sight and Bolas's Citadel active, Springheart Nantuko on top
    // of library, enough life for Citadel and enough mana for Bestow:
    // both forms [0, 1] must be offered; choosing Bestow pays its mana cost via
    // Future Sight, pays zero Citadel life (CR 118.9a), survives stack snapshot
    // restore (even if Future Sight leaves while on stack), and resolves onto
    // the target creature.
    let mut state = plains();
    let future_sight = put(&mut state, P0, "Future Sight", Zone::Battlefield);
    let _citadel = put(&mut state, P0, "Bolas's Citadel", Zone::Battlefield);
    let elves = put(&mut state, P0, "Llanowar Elves", Zone::Battlefield);
    let nantuko = put(&mut state, P0, "Springheart Nantuko", Zone::Library);
    let generation = state.objects.get(nantuko).zone_change_count;
    pool(&mut state, P0, &[ManaColor::G], 1);
    let life_before = life(&state, P0);

    assert!(castable(&mut state, nantuko));
    act(&mut state, Action::CastSpell(nantuko));
    let prompt = next(&mut state);
    assert!(
        matches!(&prompt, Decision::ChooseSpellMode { legal_modes, .. } if legal_modes == &[0, 1]),
        "expected both Citadel normal (0) and Future Sight Bestow (1), got {prompt:?}"
    );

    // Snapshot restore at ChooseSpellMode preserves both choices.
    let mut restored_prompt: GameState =
        serde_json::from_slice(&serde_json::to_vec(&state).expect("serialize mode prompt"))
            .expect("deserialize mode prompt");
    assert_eq!(prompt, next(&mut restored_prompt));

    // Choosing mode 0 on a clone uses Bolas's Citadel (2 life, 0 mana, creature).
    let mut normal_branch = restored_prompt.clone();
    act(&mut normal_branch, Action::ChooseSpellMode(0));
    settled(&mut normal_branch);
    assert_eq!(zone(&normal_branch, nantuko), Zone::Battlefield);
    assert!(has_type(&normal_branch, nantuko, CardType::Creature));
    assert_eq!(life(&normal_branch, P0), life_before - 2);
    assert_eq!(mana(&normal_branch, P0, ManaColor::G), 1);
    assert_eq!(mana(&normal_branch, P0, ManaColor::C), 1);

    // Choosing mode 1 (Bestow) clears Citadel, pays {1}{G} mana and zero life.
    act(&mut state, Action::ChooseSpellMode(1));
    choose_target(&mut state, Target::Object(elves));
    assert!(matches!(next(&mut state), Decision::CastSpellOrPass { .. }));
    assert_eq!(state.stack.len(), 1);
    let item = &state.stack[0];
    assert_eq!(item.source, nantuko);
    assert_eq!(item.v4.cast_method, Some(CastMethodV4::Bestow));
    let origin = item
        .v4
        .source_contract
        .expect("finalized source contract")
        .spell_cast_origin
        .expect("spell cast origin");
    assert_eq!(origin.origin_zone, Zone::Library);
    assert_eq!(origin.origin_zone_change_count, generation);
    assert_eq!(origin.finalized_method, Some(CastMethodV4::Bestow));
    assert_eq!(
        origin.route,
        SpellCastRouteV4::LibraryPermissionV1 {
            holder: P0,
            permission_zone_change_count: generation,
        }
    );
    assert_eq!(state.players[P0.index()].mana_pool, [0; 6]);
    assert_eq!(
        life(&state, P0),
        life_before,
        "Bestow via Future Sight must pay zero Citadel life"
    );

    // Stack snapshot restore succeeds while Future Sight is still on battlefield.
    let snapshot = serde_json::to_string(&state).expect("serialize overlap bestow snapshot");
    let mut restored: GameState =
        serde_json::from_str(&snapshot).expect("deserialize overlap bestow snapshot");
    settled(&mut restored);
    assert_eq!(zone(&restored, nantuko), Zone::Battlefield);
    assert!(has_type(&restored, nantuko, CardType::Enchantment));
    assert!(!has_type(&restored, nantuko, CardType::Creature));
    assert!(has_subtype(&restored, nantuko, Subtype::Aura));
    assert_eq!(power_toughness(&restored, elves), (2, 2));
    assert_eq!(life(&restored, P0), life_before);

    // Stack snapshot restore also succeeds if Future Sight leaves the battlefield
    // while the finalized Bestow spell is on the stack.
    let mut after_fs_leaves = state.clone();
    event::propose_and_commit(
        &mut after_fs_leaves,
        ProposedEvent::zone_change(future_sight, Zone::Graveyard),
    );
    let mut restored_after_fs: GameState = serde_json::from_slice(
        &serde_json::to_vec(&after_fs_leaves).expect("serialize post-FS snapshot"),
    )
    .expect("deserialize post-FS snapshot");
    settled(&mut restored_after_fs);
    assert_eq!(zone(&restored_after_fs, nantuko), Zone::Battlefield);
    assert!(has_subtype(&restored_after_fs, nantuko, Subtype::Aura));
    assert_eq!(power_toughness(&restored_after_fs, elves), (2, 2));
    assert_eq!(life(&restored_after_fs, P0), life_before);

    // Resolve live state.
    settled(&mut state);
    assert_eq!(zone(&state, nantuko), Zone::Battlefield);
    assert!(has_type(&state, nantuko, CardType::Enchantment));
    assert!(!has_type(&state, nantuko, CardType::Creature));
    assert!(has_subtype(&state, nantuko, Subtype::Aura));
    assert_eq!(power_toughness(&state, elves), (2, 2));
    assert_eq!(life(&state, P0), life_before);

    // Citadel-only tamper guard: forging Bestow on a Citadel-only library cast
    // (even after flipping pay_life to false) must halt validation.
    let mut citadel_only = plains();
    let _citadel = put(&mut citadel_only, P0, "Bolas's Citadel", Zone::Battlefield);
    let _elves = put(&mut citadel_only, P0, "Llanowar Elves", Zone::Battlefield);
    let nantuko = put(&mut citadel_only, P0, "Springheart Nantuko", Zone::Library);
    pool(&mut citadel_only, P0, &[ManaColor::G], 1);
    act(&mut citadel_only, Action::CastSpell(nantuko));
    assert!(matches!(
        next(&mut citadel_only),
        Decision::CastSpellOrPass { .. }
    ));
    let mut forged = serde_json::to_value(&citadel_only).expect("serialize citadel cast");
    forged["eternal_v1"]["e5a"]["library_casts"][0]["pay_life"] = Value::Bool(false);
    let mut forged: GameState = serde_json::from_value(forged).expect("deserialize forged cast");
    forged.stack[0].v4.cast_method = Some(CastMethodV4::Bestow);
    let contract = forged.stack[0]
        .v4
        .source_contract
        .as_mut()
        .expect("forged source contract");
    contract.cast_method = CastMethodV4::Bestow;
    contract
        .spell_cast_origin
        .as_mut()
        .expect("forged origin")
        .finalized_method = Some(CastMethodV4::Bestow);
    forged
        .objects
        .get_mut(nantuko)
        .v4
        .spell_cast_origin
        .as_mut()
        .expect("forged object origin")
        .finalized_method = Some(CastMethodV4::Bestow);
    assert!(matches!(
        engine::advance_until_decision(&mut forged),
        Decision::Halted { .. }
    ));

    // X-cost Bestow (Nyxborn Hydra) with Future Sight + Bolas's Citadel overlap:
    // choosing Bestow clears Citadel's X=0 lock so X=2 can be chosen and paid.
    let mut hydra_state = plains();
    let _fs = put(&mut hydra_state, P0, "Future Sight", Zone::Battlefield);
    let _cit = put(&mut hydra_state, P0, "Bolas's Citadel", Zone::Battlefield);
    let host = put(&mut hydra_state, P0, "Llanowar Elves", Zone::Battlefield);
    let hydra = put(&mut hydra_state, P0, "Nyxborn Hydra", Zone::Library);
    pool(&mut hydra_state, P0, &[ManaColor::G, ManaColor::G], 2);
    let hydra_life_before = life(&hydra_state, P0);

    assert!(castable(&mut hydra_state, hydra));
    act(&mut hydra_state, Action::CastSpell(hydra));
    assert!(matches!(
        next(&mut hydra_state),
        Decision::ChooseSpellMode { ref legal_modes, .. } if legal_modes == &[0, 1]
    ));
    act(&mut hydra_state, Action::ChooseSpellMode(1));
    choose_target(&mut hydra_state, Target::Object(host));
    assert!(matches!(
        next(&mut hydra_state),
        Decision::ChooseEffectOption { option_count, .. } if option_count > 2
    ));
    act(&mut hydra_state, Action::ChooseEffectOption(2));
    assert!(matches!(
        next(&mut hydra_state),
        Decision::CastSpellOrPass { .. }
    ));
    assert_eq!(hydra_state.stack.len(), 1);
    assert_eq!(
        hydra_state.stack[0].v4.cast_method,
        Some(CastMethodV4::Bestow)
    );
    assert_eq!(hydra_state.stack[0].v4.x_value, 2);
    assert_eq!(hydra_state.players[P0.index()].mana_pool, [0; 6]);
    assert_eq!(life(&hydra_state, P0), hydra_life_before);
    let mut restored_hydra: GameState = serde_json::from_slice(
        &serde_json::to_vec(&hydra_state).expect("serialize hydra bestow snapshot"),
    )
    .expect("deserialize hydra bestow snapshot");
    settled(&mut restored_hydra);
    assert_eq!(zone(&restored_hydra, hydra), Zone::Battlefield);
    assert!(has_subtype(&restored_hydra, hydra, Subtype::Aura));
    assert_eq!(power_toughness(&restored_hydra, host), (3, 3));
    assert_eq!(life(&restored_hydra, P0), hydra_life_before);
}

// ---- Detective's Phoenix -------------------------------------------------------

#[test]
fn detectives_phoenix_hand_normal_and_bestow_with_collect_evidence() {
    // From hand with empty graveyard: Bestow is NOT viable (CE 6 unpayable), so
    // {2}{R} casts it directly as a 2/2 Flying Haste Enchantment Creature.
    let mut state = plains();
    let _elves = put(&mut state, P0, "Llanowar Elves", Zone::Battlefield);
    let phoenix = put(&mut state, P0, "Detective's Phoenix", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::R], 0);
    assert!(
        !castable(&mut state, phoenix),
        "Bestow requires Collect evidence 6"
    );
    pool(&mut state, P0, &[], 2);
    cast(&mut state, phoenix, &[]);
    settled(&mut state);
    assert_eq!(zone(&state, phoenix), Zone::Battlefield);
    assert_eq!(power_toughness(&state, phoenix), (2, 2));
    assert!(keyword(&state, phoenix, Keywords::FLYING));
    assert!(keyword(&state, phoenix, Keywords::HASTE));
    assert!(has_type(&state, phoenix, CardType::Creature));

    // From hand with graveyard MV >= 6 (Mulldrifter MV 5 + Lightning Bolt MV 1):
    // Bestow for {R} exiles both cards and grants +2/+2, Flying, and Haste.
    let mut state = plains();
    let elves = put(&mut state, P0, "Llanowar Elves", Zone::Battlefield);
    let drifter = put(&mut state, P0, "Mulldrifter", Zone::Graveyard);
    let bolt = put(&mut state, P0, "Lightning Bolt", Zone::Graveyard);
    let phoenix = put(&mut state, P0, "Detective's Phoenix", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::R], 0);
    assert!(castable(&mut state, phoenix));
    cast_mode(&mut state, phoenix, 1, &[Target::Object(elves)]);
    settle_first(&mut state);
    assert_eq!(zone(&state, drifter), Zone::Exile);
    assert_eq!(zone(&state, bolt), Zone::Exile);
    assert_eq!(zone(&state, phoenix), Zone::Battlefield);
    assert!(has_type(&state, phoenix, CardType::Enchantment));
    assert!(!has_type(&state, phoenix, CardType::Creature));
    assert!(has_subtype(&state, phoenix, Subtype::Aura));
    assert_eq!(power_toughness(&state, elves), (3, 3));
    assert!(keyword(&state, elves, Keywords::FLYING));
    assert!(keyword(&state, elves, Keywords::HASTE));
}

#[test]
fn detectives_phoenix_graveyard_bestow_excludes_self_fizzle_and_unattaches_from_noncreature() {
    // Phoenix (MV 3) + one Barrowgoyf (MV 3) in graveyard = 6 total including
    // Phoenix, but only 3 excluding Phoenix -> NOT castable from graveyard even
    // with {2}{R} available (normal cast from graveyard is also forbidden).
    let mut state = plains();
    let elves = put(&mut state, P0, "Llanowar Elves", Zone::Battlefield);
    let phoenix = put(&mut state, P0, "Detective's Phoenix", Zone::Graveyard);
    let goyf1 = put(&mut state, P0, "Barrowgoyf", Zone::Graveyard);
    pool(&mut state, P0, &[ManaColor::R], 2);
    assert!(
        !castable(&mut state, phoenix),
        "Phoenix cannot exile itself for Collect evidence 6 or be cast normally from graveyard"
    );

    // Add a second Barrowgoyf (other cards total 3 + 3 = 6): now castable from
    // graveyard ONLY via Bestow for {R} (no ChooseSpellMode choice offered!).
    let goyf2 = put(&mut state, P0, "Barrowgoyf", Zone::Graveyard);
    assert!(castable(&mut state, phoenix));
    act(&mut state, Action::CastSpell(phoenix));
    // Must go directly to Bestow targeting (never ChooseSpellMode).
    choose_target(&mut state, Target::Object(elves));
    settle_first(&mut state);
    assert_eq!(zone(&state, goyf1), Zone::Exile);
    assert_eq!(zone(&state, goyf2), Zone::Exile);
    assert_eq!(zone(&state, phoenix), Zone::Battlefield);
    assert_eq!(power_toughness(&state, elves), (3, 3));
    assert!(keyword(&state, elves, Keywords::FLYING));
    assert!(keyword(&state, elves, Keywords::HASTE));
    assert_eq!(
        mana(&state, P0, ManaColor::C),
        2,
        "paid Bestow {{R}}, not normal {{2}}{{R}}"
    );

    // When enchanted creature dies, Detective's Phoenix becomes a 2/2 Flying
    // Haste creature on the battlefield.
    let kill = put(&mut state, P0, "Lightning Bolt", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::R], 0);
    cast(&mut state, kill, &[Target::Object(elves)]);
    settled(&mut state);
    assert_eq!(zone(&state, elves), Zone::Graveyard);
    assert_eq!(zone(&state, phoenix), Zone::Battlefield);
    assert!(has_type(&state, phoenix, CardType::Creature));
    assert_eq!(power_toughness(&state, phoenix), (2, 2));
    assert!(keyword(&state, phoenix, Keywords::FLYING));
    assert!(keyword(&state, phoenix, Keywords::HASTE));

    // CR 702.103f: Bestow from graveyard with target removed on stack resolves
    // as a 2/2 Flying Haste creature.
    let mut state = plains();
    let elves = put(&mut state, P0, "Llanowar Elves", Zone::Battlefield);
    let phoenix = put(&mut state, P0, "Detective's Phoenix", Zone::Graveyard);
    let tyrant = put(&mut state, P0, "Vaultborn Tyrant", Zone::Graveyard);
    pool(&mut state, P0, &[ManaColor::R], 0);
    assert!(castable(&mut state, phoenix));
    act(&mut state, Action::CastSpell(phoenix));
    choose_target(&mut state, Target::Object(elves));
    // Auto-selects the single remaining candidate (Vaultborn Tyrant, MV 7 >= 6),
    // then finishes Collect Evidence so Phoenix lands on the stack.
    let mut on_stack = false;
    for _ in 0..20 {
        match next(&mut state) {
            Decision::ChooseEffectTargets {
                can_finish: true, ..
            } => act(&mut state, Action::FinishEffectSelection),
            Decision::CastSpellOrPass { .. } if !state.stack.is_empty() => {
                on_stack = true;
                break;
            }
            other => panic!("unexpected {other:?}"),
        }
    }
    assert!(on_stack);
    assert_eq!(zone(&state, tyrant), Zone::Exile);
    opponent_bolts(&mut state, Target::Object(elves));
    settled(&mut state);
    assert_eq!(zone(&state, elves), Zone::Graveyard);
    assert_eq!(zone(&state, phoenix), Zone::Battlefield);
    assert!(has_type(&state, phoenix, CardType::Creature));
    assert_eq!(power_toughness(&state, phoenix), (2, 2));

    // CR 702.103e: Bestowed onto an animated Ghitu Encampment (2/1 -> 4/3 Flying
    // Haste); at cleanup the land stops being a creature and Phoenix detaches
    // back into a 2/2 creature instead of going to the graveyard.
    let mut state = plains();
    let camp = put(&mut state, P0, "Ghitu Encampment", Zone::Battlefield);
    let phoenix = put(&mut state, P0, "Detective's Phoenix", Zone::Graveyard);
    let _tyrant = put(&mut state, P0, "Vaultborn Tyrant", Zone::Graveyard);
    pool(&mut state, P0, &[ManaColor::R, ManaColor::R], 1);
    activate(&mut state, camp, 0, &[]);
    settled(&mut state);
    assert!(has_type(&state, camp, CardType::Creature));
    assert!(castable(&mut state, phoenix));
    act(&mut state, Action::CastSpell(phoenix));
    choose_target(&mut state, Target::Object(camp));
    settle_first(&mut state);
    assert_eq!(power_toughness(&state, camp), (4, 3));
    assert!(keyword(&state, camp, Keywords::FLYING));
    assert!(keyword(&state, camp, Keywords::HASTE));

    to_next_main(&mut state, P1);
    assert!(!has_type(&state, camp, CardType::Creature));
    assert_eq!(
        zone(&state, phoenix),
        Zone::Battlefield,
        "Bestow Aura detaches as a creature rather than dying to Aura SBA"
    );
    assert!(has_type(&state, phoenix, CardType::Creature));
    assert!(has_subtype(&state, phoenix, Subtype::Phoenix));
    assert!(!has_subtype(&state, phoenix, Subtype::Aura));
    assert_eq!(power_toughness(&state, phoenix), (2, 2));
}

#[test]
fn empty_c8b_state_hashes_zero_bytes_and_skips_serde() {
    let empty = EternalStateV1::default();
    assert_eq!(empty.c8b, C8bStateV1::default());
    let json = serde_json::to_string(&empty).expect("serialize empty EternalStateV1");
    assert!(
        !json.contains("c8b"),
        "empty C8bStateV1 must skip serde: {json}"
    );
    let mut h_empty = std::collections::hash_map::DefaultHasher::new();
    C8bStateV1::default().hash(&mut h_empty);
    let h_zero = std::collections::hash_map::DefaultHasher::new();
    assert_eq!(
        h_empty.finish(),
        h_zero.finish(),
        "empty C8bStateV1 must hash zero bytes"
    );
}

#[test]
fn oko_layer_four_overrides_vaultborn_and_saheeli_added_artifact_and_insect_token_name() {
    // 1. CR 111.4: Green Insect Token's visible object name is "Insect Token".
    assert_eq!(
        CARD_DEFS[id("Green Insect Token") as usize].object_name,
        "Insect Token"
    );

    // 2. Oko +1 (Layer 4 type-setter) overrides Vaultborn Tyrant artifact token
    //    copy's Layer 1 added Artifact type: becomes a green 3/3 Elk Creature only.
    let mut state = plains();
    let tyrant = put(&mut state, P0, "Vaultborn Tyrant", Zone::Battlefield);
    let oko = put(&mut state, P0, "Oko, Thief of Crowns", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::G, ManaColor::U], 1);
    cast(&mut state, oko, &[]);
    settled(&mut state);
    event::propose_and_commit(
        &mut state,
        ProposedEvent::zone_change(tyrant, Zone::Graveyard),
    );
    settled(&mut state);
    let token_copy = *named(&state, P0, "Vaultborn Tyrant")
        .first()
        .expect("artifact token copy created");
    assert!(has_type(&state, token_copy, CardType::Artifact));
    assert!(has_type(&state, token_copy, CardType::Creature));
    activate(&mut state, oko, 1, &[Target::Object(token_copy)]);
    settled(&mut state);
    assert_eq!(power_toughness(&state, token_copy), (3, 3));
    assert!(has_type(&state, token_copy, CardType::Creature));
    assert!(
        !has_type(&state, token_copy, CardType::Artifact),
        "Oko Layer 4 Elk override must remove Layer 1 copy-added Artifact type"
    );

    // 3. Oko +1 overrides Saheeli -2's Layer 1 added Artifact type as well.
    let mut state = plains();
    let saheeli = put(&mut state, P0, "Saheeli, Sublime Artificer", Zone::Hand);
    let oko = put(&mut state, P0, "Oko, Thief of Crowns", Zone::Hand);
    let ring = put(&mut state, P0, "Sol Ring", Zone::Battlefield);
    let bears = put(&mut state, P0, "Llanowar Elves", Zone::Battlefield);
    pool(&mut state, P0, &[ManaColor::U, ManaColor::R], 1);
    cast(&mut state, saheeli, &[]);
    settled(&mut state);
    pool(&mut state, P0, &[ManaColor::G, ManaColor::U], 1);
    cast(&mut state, oko, &[]);
    settled(&mut state);
    activate(
        &mut state,
        saheeli,
        0,
        &[Target::Object(ring), Target::Object(bears)],
    );
    settled(&mut state);
    assert!(has_type(&state, ring, CardType::Artifact));
    assert!(has_type(&state, ring, CardType::Creature));
    activate(&mut state, oko, 1, &[Target::Object(ring)]);
    settled(&mut state);
    assert_eq!(power_toughness(&state, ring), (3, 3));
    assert!(has_type(&state, ring, CardType::Creature));
    assert!(
        !has_type(&state, ring, CardType::Artifact),
        "Oko Layer 4 Elk override must remove Saheeli -2's added Artifact type"
    );
}

#[test]
fn stacked_phantasmal_image_and_absorbing_man_copies_propagate_and_unwind_cleanly() {
    // 1. Phantasmal Image enters copying P1's Absorbing Man; next Main 1 it
    //    copies Sol Ring (stacked C8b permanent copy + C8c absorbing copy).
    let mut state = plains();
    let _opp_ab = put(&mut state, P1, "Absorbing Man", Zone::Battlefield);
    let ring = put(&mut state, P0, "Sol Ring", Zone::Battlefield);
    let img = put(&mut state, P0, "Phantasmal Image", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::U], 1);
    cast(&mut state, img, &[]);
    settle_option(&mut state, 1);
    assert_eq!(
        CARD_DEFS[state.objects.get(img).card_def as usize].name,
        "Absorbing Man"
    );

    let turn_start = state.turn;
    run_until(
        &mut state,
        |s| {
            s.active_player == P0
                && s.step == Step::Main1
                && s.turn > turn_start
                && s.stack.is_empty()
                && s.engine.pending_triggers.is_empty()
        },
        |_, decision| match decision {
            Decision::ChooseTargets { legal_targets, .. }
                if legal_targets.contains(&Target::Object(ring)) =>
            {
                Some(Action::ChooseTarget(Target::Object(ring)))
            }
            _ => None,
        },
    );
    assert_eq!(engine::effective_name(&state, img), "Absorbing Man");
    assert_eq!(power_toughness(&state, img), (4, 4));
    assert!(has_type(&state, img, CardType::Artifact));
    assert!(has_type(&state, img, CardType::Creature));
    assert!(engine::effective_keywords(&state, img, Keywords::VIGILANCE).has(Keywords::VIGILANCE));

    // 2. A second Phantasmal Image (cast on P1's Main 1) copying P0's active
    //    Absorbing Man copy inherits CR 707.9 exceptions (name "Absorbing Man",
    //    4/4, Legendary, Creature, Artifact, Human, Villain, Illusion, Vigilance).
    let mut clone_state = plains();
    let _p0_ab = put(&mut clone_state, P0, "Absorbing Man", Zone::Battlefield);
    let p0_ring = put(&mut clone_state, P0, "Sol Ring", Zone::Battlefield);
    let ts = clone_state.turn;
    run_until(
        &mut clone_state,
        |s| {
            s.active_player == P0
                && s.step == Step::Main1
                && s.turn > ts
                && s.stack.is_empty()
                && s.engine.pending_triggers.is_empty()
        },
        |_, decision| match decision {
            Decision::ChooseTargets { legal_targets, .. }
                if legal_targets.contains(&Target::Object(p0_ring)) =>
            {
                Some(Action::ChooseTarget(Target::Object(p0_ring)))
            }
            _ => None,
        },
    );
    to_next_main(&mut clone_state, P1);
    let p1_copy = put(&mut clone_state, P1, "Phantasmal Image", Zone::Hand);
    pool(&mut clone_state, P1, &[ManaColor::U], 1);
    cast(&mut clone_state, p1_copy, &[]);
    settle_option(&mut clone_state, 1);
    assert_eq!(zone(&clone_state, p1_copy), Zone::Battlefield);
    assert_eq!(
        engine::effective_name(&clone_state, p1_copy),
        "Absorbing Man"
    );
    assert_eq!(power_toughness(&clone_state, p1_copy), (4, 4));
    assert!(has_type(&clone_state, p1_copy, CardType::Artifact));
    assert!(has_type(&clone_state, p1_copy, CardType::Creature));
    assert!(engine::effective_supertypes(&clone_state, p1_copy).contains(&Supertype::Legendary));
    assert!(has_subtype(&clone_state, p1_copy, Subtype::Human));
    assert!(has_subtype(&clone_state, p1_copy, Subtype::Villain));
    assert!(has_subtype(&clone_state, p1_copy, Subtype::Illusion));
    assert!(
        engine::effective_keywords(&clone_state, p1_copy, Keywords::VIGILANCE)
            .has(Keywords::VIGILANCE)
    );
    assert!(keyword(&clone_state, p1_copy, Keywords::VIGILANCE));

    // 3. Departure unwinding: killing P0's stacked `img` (Phantasmal Image ->
    //    Absorbing Man -> Sol Ring) restores it to Phantasmal Image in graveyard!
    event::propose_and_commit(&mut state, ProposedEvent::zone_change(img, Zone::Graveyard));
    assert_eq!(zone(&state, img), Zone::Graveyard);
    assert_eq!(
        CARD_DEFS[state.objects.get(img).card_def as usize].name,
        "Phantasmal Image",
        "stacked C8b+C8c copy must unwind to physical Phantasmal Image on departure"
    );

    // 4. Absorbing Man copying a Vaultborn Tyrant artifact token copy inherits
    //    its Layer 1 added Artifact type.
    let mut state = plains();
    let ab = put(&mut state, P0, "Absorbing Man", Zone::Battlefield);
    let tyrant = put(&mut state, P0, "Vaultborn Tyrant", Zone::Battlefield);
    event::propose_and_commit(
        &mut state,
        ProposedEvent::zone_change(tyrant, Zone::Graveyard),
    );
    settled(&mut state);
    let art_tok = *named(&state, P0, "Vaultborn Tyrant")
        .first()
        .expect("Vaultborn artifact token");
    assert!(has_type(&state, art_tok, CardType::Artifact));
    let ts = state.turn;
    run_until(
        &mut state,
        |s| {
            s.active_player == P0
                && s.step == Step::Main1
                && s.turn > ts
                && s.stack.is_empty()
                && s.engine.pending_triggers.is_empty()
        },
        |_, decision| match decision {
            Decision::ChooseTargets { legal_targets, .. }
                if legal_targets.contains(&Target::Object(art_tok)) =>
            {
                Some(Action::ChooseTarget(Target::Object(art_tok)))
            }
            _ => None,
        },
    );
    assert!(
        has_type(&state, ab, CardType::Artifact),
        "Absorbing Man must inherit C8b added Artifact type from Vaultborn token copy"
    );
    assert!(has_type(&state, ab, CardType::Creature));
    assert_eq!(power_toughness(&state, ab), (4, 4));
    assert!(engine::effective_keywords(&state, ab, Keywords::VIGILANCE).has(Keywords::VIGILANCE));
}

// ---- Public Sessions -----------------------------------------------------------

#[derive(Default)]
struct C8bEvents {
    casts: [usize; C8B_CARDS.len()],
}

impl C8bEvents {
    fn observe(&mut self, _decision: &Value, action: &Value) {
        let semantic = &action["semantic"];
        if semantic["action_kind"].as_str() != Some("cast_spell") {
            return;
        }
        let Some(card) = semantic["source"]["card_db_id"]
            .as_u64()
            .and_then(|id| usize::try_from(id).ok())
            .and_then(|id| CARD_DEFS.get(id))
        else {
            return;
        };
        if let Some(index) = C8B_CARDS.iter().position(|name| *name == card.name) {
            self.casts[index] += 1;
        }
    }
}

#[test]
fn c8b_decks_finish_and_replay_through_public_sessions_both_seats() {
    let sultai_clones = deck(&[
        ("Underground Sea", 10),
        ("Tropical Island", 10),
        ("Sol Ring", 6),
        ("Mox Emerald", 4),
        ("Mox Sapphire", 4),
        ("Phantasmal Image", 6),
        ("Superior Spider-Man", 6),
        ("Vaultborn Tyrant", 6),
        ("Springheart Nantuko", 6),
        ("Llanowar Elves", 2),
    ]);
    let izzet_phoenix = deck(&[
        ("Volcanic Island", 18),
        ("Sol Ring", 6),
        ("Mox Ruby", 4),
        ("Mox Sapphire", 4),
        ("Saheeli, Sublime Artificer", 8),
        ("Detective's Phoenix", 8),
        ("Lightning Bolt", 6),
        ("Faithless Looting", 6),
    ]);
    let mut events = C8bEvents::default();
    // 2 seats x 3 seeds x 2 policies x (original + replay) = 24 games total.
    for pair in [
        [sultai_clones.clone(), izzet_phoenix.clone()],
        [izzet_phoenix, sultai_clones],
    ] {
        for seed in 0x4338_6200_u64..0x4338_6203 {
            for policy in [Policy::Ranked, Policy::Random(seed + 0x100)] {
                let played =
                    play_observed(pair.clone(), None, seed, policy, &mut |decision, action| {
                        events.observe(decision, action);
                    });
                let replay = play_observed(pair.clone(), None, seed, policy, &mut |_, _| {});
                assert_eq!(played.transcript_sha256, replay.transcript_sha256);
            }
        }
    }
    for (name, casts) in C8B_CARDS.into_iter().zip(events.casts) {
        assert!(casts > 0, "{name} was never cast in a public session");
    }
}

// ---- Saheeli's -2 on a linked-exile source --------------------------------------
//
// Becoming a copy is not a zone change and does not make a new object
// (707.4, 400.7), so "until this leaves the battlefield" lasts while a
// Portable Hole is a copy of something else (610.3). The census stop
// "linked-exile record no longer matches its physical objects" came from
// this position.

/// Every observation each seat gets of `state`: the policy observation under
/// the legacy text mode and under the public shroud contract (schema 5),
/// which agree apart from that contract's own fields, and the harness
/// observation. Returns each seat's policy projection, or the first refusal.
fn linked_exile_views(state: &GameState) -> Result<Vec<Value>, String> {
    use mtg_kernel::policy_surface_v5::PolicySurfaceV5;
    use mtg_kernel::rl::{enable_public_shroud_v1, observe_policy_v5, observe_v2, ObservationV5};
    use mtg_kernel::surface_v2::HarnessSurfaceV2;
    let surface = PolicySurfaceV5::new();
    let mut public_state = state.clone();
    enable_public_shroud_v1(&mut public_state);
    let strip = |observation: &ObservationV5| {
        let mut value = serde_json::to_value(observation).unwrap();
        value
            .as_object_mut()
            .unwrap()
            .remove("visible_projection_hash");
        value["projection"]
            .as_object_mut()
            .unwrap()
            .remove("public_shroud");
        value
    };
    let mut projections = Vec::new();
    for viewer in [P0, P1] {
        let legacy = observe_policy_v5(state, &surface, viewer, 0, 0, 0, 1)
            .map_err(|error| error.to_string())?;
        let public = observe_policy_v5(&public_state, &surface, viewer, 0, 0, 0, 1)
            .map_err(|error| error.to_string())?;
        let legacy = strip(&legacy);
        assert_eq!(legacy, strip(&public), "viewer {viewer:?}");
        let harness = observe_v2(state, &HarnessSurfaceV2::new(), viewer, 0)
            .map_err(|error| error.to_string())?;
        assert_eq!(
            harness.projection.object_relations, public.projection.surface.object_relations,
            "viewer {viewer:?}"
        );
        projections.push(legacy["projection"].clone());
    }
    Ok(projections)
}

fn assert_linked_exile_refused(state: &GameState) {
    use mtg_kernel::policy_surface_v5::PolicySurfaceV5;
    use mtg_kernel::rl::{enable_public_shroud_v1, observe_policy_v5, observe_v2, RlContractError};
    use mtg_kernel::surface_v2::HarnessSurfaceV2;

    let harness_surface = HarnessSurfaceV2::new();
    let policy_surface = PolicySurfaceV5::new();
    let mut public_state = state.clone();
    enable_public_shroud_v1(&mut public_state);
    let refusal =
        RlContractError("linked-exile record no longer matches its physical objects".into());
    for viewer in [P0, P1] {
        let harness = observe_v2(state, &harness_surface, viewer, 0).map(|_| ());
        let legacy = observe_policy_v5(state, &policy_surface, viewer, 0, 0, 0, 1).map(|_| ());
        let public =
            observe_policy_v5(&public_state, &policy_surface, viewer, 0, 0, 0, 1).map(|_| ());
        for (mode, result) in [
            ("harness", harness),
            ("legacy", legacy),
            ("schema 5", public),
        ] {
            assert_eq!(result, Err(refusal.clone()), "{mode}, viewer {viewer:?}");
        }
    }
}

/// Each seat's projection names one source for `exiled`: `source` exactly as
/// that projection's battlefield row shows it, with definition `card`.
fn assert_exiled_by_row(views: &[Value], exiled: ObjectId, source: ObjectId, card: &str) {
    for projection in views {
        let sources: Vec<&Value> = projection["object_relations"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|relation| {
                relation["relation_kind"] == "exiled_by"
                    && relation["object"]["arena_id"] == exiled.0
            })
            .map(|relation| &relation["exiled_by"])
            .collect();
        let rows: Vec<&Value> = projection["battlefield"]
            .as_array()
            .unwrap()
            .iter()
            .flat_map(|seat| seat.as_array().unwrap())
            .map(|card| &card["stable"])
            .filter(|stable| stable["arena_id"] == source.0)
            .collect();
        assert_eq!(sources, rows, "{projection}");
        assert_eq!(sources.len(), 1, "{projection}");
        assert_eq!(sources[0]["card_db_id"], id(card), "{projection}");
    }
}

/// P0 controls Saheeli (5 loyalty), `model` and a Portable Hole whose entry
/// exiled P1's Sol Ring; P1 also controls Llanowar Elves (mana value 1).
/// Returns (state, saheeli, model, hole, ring, elves).
fn hole_holding_ring(model: &str) -> (GameState, ObjectId, ObjectId, ObjectId, ObjectId, ObjectId) {
    let mut state = plains();
    let saheeli = put(&mut state, P0, "Saheeli, Sublime Artificer", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::U, ManaColor::R], 1);
    cast(&mut state, saheeli, &[]);
    settled(&mut state);
    let ring = put(&mut state, P1, "Sol Ring", Zone::Battlefield);
    let elves = put(&mut state, P1, "Llanowar Elves", Zone::Battlefield);
    let model = if model.ends_with("Token") {
        token(&mut state, P0, model)
    } else {
        put(&mut state, P0, model, Zone::Battlefield)
    };
    let hole = put(&mut state, P0, "Portable Hole", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::W], 0);
    cast(&mut state, hole, &[]);
    settle_choosing(&mut state, ring);
    assert_eq!(zone(&state, ring), Zone::Exile);
    let [link] = state.engine.linked_exile_records.as_slice() else {
        panic!("one Portable Hole link")
    };
    assert_eq!(link.source.source, hole);
    assert_eq!(link.source.card_def, id("Portable Hole"));
    assert_eq!(link.exiled, ring);
    let views = linked_exile_views(&state).expect("plain Hole observation");
    assert_exiled_by_row(&views, ring, hole, "Portable Hole");
    (state, saheeli, model, hole, ring, elves)
}

/// Saheeli's -2: `host` becomes a copy of `model` until end of turn.
fn saheeli_copies(state: &mut GameState, saheeli: ObjectId, host: ObjectId, model: ObjectId) {
    saheeli_copies_keeping(state, saheeli, host, model, host);
}

/// Saheeli's -2 as `saheeli_copies`. A legendary model (Umezawa's Jitte, as
/// in census game 61163) gives the legend rule choice, observed by both
/// seats before P0 keeps `keep`.
fn saheeli_copies_keeping(
    state: &mut GameState,
    saheeli: ObjectId,
    host: ObjectId,
    model: ObjectId,
    keep: ObjectId,
) {
    let generation = state.objects.get(host).zone_change_count;
    let legendary = CARD_DEFS[state.objects.get(model).card_def as usize]
        .supertypes
        .contains(&Supertype::Legendary);
    activate(
        state,
        saheeli,
        0,
        &[Target::Object(host), Target::Object(model)],
    );
    let mut legend_choices = 0;
    settle_with(state, |state, decision| match decision {
        Decision::ChooseLegendPermanent { candidates, .. } => {
            assert_eq!(candidates.len(), 2);
            assert!(candidates.contains(&host) && candidates.contains(&model));
            assert_eq!(
                state.objects.get(host).card_def,
                state.objects.get(model).card_def
            );
            if let Err(refusal) = linked_exile_views(state) {
                panic!("legend rule choice observation refused: {refusal}");
            }
            legend_choices += 1;
            Action::ChooseLegendPermanent(keep)
        }
        other => panic!("unexpected choice: {other:?}"),
    });
    assert_eq!(legend_choices, usize::from(legendary));
    if keep == host {
        assert_eq!(zone(state, host), Zone::Battlefield);
        assert_eq!(
            state.objects.get(host).card_def,
            state.objects.get(model).card_def
        );
        assert_eq!(state.objects.get(host).zone_change_count, generation);
    } else {
        assert_eq!(zone(state, host), Zone::Graveyard);
    }
}

/// P0 destroys `target` with Disenchant.
fn disenchant(state: &mut GameState, target: ObjectId) {
    let spell = put(state, P0, "Disenchant", Zone::Hand);
    pool(state, P0, &[ManaColor::W], 1);
    cast(state, spell, &[Target::Object(target)]);
    settled(state);
    assert_eq!(zone(state, target), Zone::Graveyard);
}

/// The census position, both models: the copied Hole keeps the Sol Ring
/// exiled, and every observation shows the Hole by its current identity.
#[test]
fn saheeli_copied_portable_hole_keeps_its_exile_and_stays_observable() {
    for model in ["Servo Token", "Umezawa's Jitte"] {
        let (mut state, saheeli, model_id, hole, ring, _) = hole_holding_ring(model);
        let link = state.engine.linked_exile_records[0];
        saheeli_copies(&mut state, saheeli, hole, model_id);
        assert_eq!(zone(&state, ring), Zone::Exile, "{model}");
        assert_eq!(state.engine.linked_exile_records, vec![link], "{model}");
        let views = linked_exile_views(&state)
            .unwrap_or_else(|refusal| panic!("{model}: observation refused: {refusal}"));
        assert_exiled_by_row(&views, ring, hole, model);
    }
}

/// Destroying the Hole while it is a copy returns the card (610.3), and so
/// does the legend rule putting the copied Hole into the graveyard.
#[test]
fn destroying_a_copied_portable_hole_returns_its_exiled_card() {
    for (model, keep_copy) in [
        ("Servo Token", true),
        ("Umezawa's Jitte", true),
        ("Umezawa's Jitte", false),
    ] {
        let (mut state, saheeli, model_id, hole, ring, _) = hole_holding_ring(model);
        let keep = if keep_copy { hole } else { model_id };
        saheeli_copies_keeping(&mut state, saheeli, hole, model_id, keep);
        if keep_copy {
            assert_eq!(zone(&state, ring), Zone::Exile, "{model}");
            disenchant(&mut state, hole);
        }
        assert_eq!(zone(&state, hole), Zone::Graveyard, "{model}");
        assert_eq!(state.objects.get(hole).card_def, id("Portable Hole"));
        assert_eq!(zone(&state, ring), Zone::Battlefield, "{model}");
        assert!(state.engine.linked_exile_records.is_empty(), "{model}");
        linked_exile_views(&state).expect("observation after the return");
    }
}

/// The copy ends at cleanup and nothing else changes; destroying the Hole
/// afterwards returns the card.
#[test]
fn portable_hole_copy_ends_at_cleanup_and_its_link_is_unchanged() {
    let (mut state, saheeli, servo, hole, ring, _) = hole_holding_ring("Servo Token");
    let link = state.engine.linked_exile_records[0];
    saheeli_copies(&mut state, saheeli, hole, servo);
    to_next_main(&mut state, P1);
    assert_eq!(state.objects.get(hole).card_def, id("Portable Hole"));
    assert_eq!(state.engine.linked_exile_records, vec![link]);
    assert_eq!(zone(&state, ring), Zone::Exile);
    let views = linked_exile_views(&state).expect("observation after the copy ends");
    assert_exiled_by_row(&views, ring, hole, "Portable Hole");
    to_next_main(&mut state, P0);
    disenchant(&mut state, hole);
    assert_eq!(zone(&state, ring), Zone::Battlefield);
    assert!(state.engine.linked_exile_records.is_empty());
}

/// Another artifact becoming a copy of the Hole does not enter, so nothing
/// new is exiled and the first Hole's link is untouched, also when that
/// copy leaves.
#[test]
fn artifact_copying_a_portable_hole_exiles_nothing_and_keeps_the_first_link() {
    let (mut state, saheeli, _, hole, ring, elves) = hole_holding_ring("Servo Token");
    let link = state.engine.linked_exile_records[0];
    let mox = put(&mut state, P0, "Mox Pearl", Zone::Battlefield);
    saheeli_copies(&mut state, saheeli, mox, hole);
    assert_eq!(engine::effective_name(&state, mox), "Portable Hole");
    assert_eq!(state.engine.linked_exile_records, vec![link]);
    assert_eq!(zone(&state, elves), Zone::Battlefield);
    let views = linked_exile_views(&state).expect("observation with two Holes");
    assert_exiled_by_row(&views, ring, hole, "Portable Hole");
    disenchant(&mut state, mox);
    assert_eq!(state.engine.linked_exile_records, vec![link]);
    assert_eq!(zone(&state, ring), Zone::Exile);
    assert_eq!(zone(&state, elves), Zone::Battlefield);
    disenchant(&mut state, hole);
    assert_eq!(zone(&state, ring), Zone::Battlefield);
    assert!(state.engine.linked_exile_records.is_empty());
}

/// The copied Hole is accepted only through its own copy history: a live
/// Hole that never was the recorded definition in this incarnation still
/// fails closed.
#[test]
fn copied_portable_hole_without_that_definition_in_its_history_is_refused() {
    let (mut state, saheeli, servo, hole, _, _) = hole_holding_ring("Servo Token");
    saheeli_copies(&mut state, saheeli, hole, servo);
    let mut forged = state.clone();
    forged.engine.linked_exile_records[0].source.card_def = id("Leyline Binding");
    let refusal = linked_exile_views(&forged).expect_err("forged source definition");
    assert!(
        refusal.contains("linked-exile record no longer matches its physical objects"),
        "{refusal}"
    );
}

#[test]
fn copied_portable_hole_in_a_later_incarnation_is_refused() {
    let (mut state, saheeli, servo, hole, _, _) = hole_holding_ring("Servo Token");
    saheeli_copies(&mut state, saheeli, hole, servo);
    // The old copy history and exile link still name the recorded incarnation.
    // A higher live count passes the lower-bound check and skips the live-link check.
    state.objects.get_mut(hole).zone_change_count += 1;

    assert_linked_exile_refused(&state);
}

#[test]
fn copied_portable_hole_off_the_battlefield_is_refused() {
    let (mut state, saheeli, servo, hole, ring, _) = hole_holding_ring("Servo Token");
    saheeli_copies(&mut state, saheeli, hole, servo);
    state.objects.get_mut(hole).zone = Zone::Graveyard;
    let owner = &mut state.players[P0.index()];
    owner.battlefield.retain(|&object| object != hole);
    owner.graveyard.push(hole);

    // A later Ring incarnation skips the live-link check even though the Hole
    // still has its recorded count. The historical record remains intact.
    let ring = state.objects.get_mut(ring);
    ring.zone_change_count += 1;
    ring.v4.exiled_by = None;

    assert_linked_exile_refused(&state);
}

/// P0 controls Saheeli (5 loyalty), a Servo token and a Tidehollow Sculler
/// whose entry exiled P1's Lightning Bolt. Returns (state, saheeli, servo,
/// sculler, bolt).
fn sculler_holding_bolt() -> (GameState, ObjectId, ObjectId, ObjectId, ObjectId) {
    let mut state = plains();
    let saheeli = put(&mut state, P0, "Saheeli, Sublime Artificer", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::U, ManaColor::R], 1);
    cast(&mut state, saheeli, &[]);
    settled(&mut state);
    let servo = token(&mut state, P0, "Servo Token");
    let bolt = put(&mut state, P1, "Lightning Bolt", Zone::Hand);
    let sculler = put(&mut state, P0, "Tidehollow Sculler", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::W, ManaColor::B], 0);
    cast(&mut state, sculler, &[]);
    settle_with(&mut state, |_, decision| match decision {
        Decision::ChooseTargets { .. } => Action::ChooseTarget(Target::Player(P1)),
        Decision::ChooseEffectTargets { .. } => Action::ChooseEffectTarget(Target::Object(bolt)),
        other => first_answer(other),
    });
    assert_eq!(zone(&state, bolt), Zone::Exile);
    assert_eq!(state.engine.linked_exile_records.len(), 1);
    (state, saheeli, servo, sculler, bolt)
}

/// Tidehollow Sculler is the other artifact linked-exile source in the cube:
/// Saheeli can make it a copy while it holds a card. The copy is observable;
/// once the copy ends, the Sculler's own leave trigger returns the card.
#[test]
fn saheeli_copied_tidehollow_sculler_keeps_its_exile_and_stays_observable() {
    let (mut state, saheeli, servo, sculler, bolt) = sculler_holding_bolt();
    let link = state.engine.linked_exile_records[0];
    saheeli_copies(&mut state, saheeli, sculler, servo);
    assert_eq!(state.engine.linked_exile_records, vec![link]);
    let views = linked_exile_views(&state).expect("copied Sculler observation");
    assert_exiled_by_row(&views, bolt, sculler, "Servo Token");
    to_next_main(&mut state, P1);
    assert_eq!(
        state.objects.get(sculler).card_def,
        id("Tidehollow Sculler")
    );
    assert_eq!(zone(&state, bolt), Zone::Exile);
    let views = linked_exile_views(&state).expect("Sculler observation after the copy");
    assert_exiled_by_row(&views, bolt, sculler, "Tidehollow Sculler");
    to_next_main(&mut state, P0);
    let kill = put(&mut state, P0, "Lightning Bolt", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::R], 0);
    cast(&mut state, kill, &[Target::Object(sculler)]);
    settled(&mut state);
    assert_eq!(zone(&state, sculler), Zone::Graveyard);
    assert!(hand_contains(&state, P1, bolt));
    assert!(state.engine.linked_exile_records.is_empty());
}

/// Unlike Portable Hole's duration, the Sculler's return is its own leave
/// trigger, which looks back in time (603.10a): a Sculler that leaves while
/// it is a Servo copy has no such ability, so the card stays exiled, and the
/// observation still shows which (historical) Sculler exiled it.
#[test]
fn tidehollow_sculler_leaving_as_a_copy_has_no_return_trigger() {
    let (mut state, saheeli, servo, sculler, bolt) = sculler_holding_bolt();
    let link = state.engine.linked_exile_records[0];
    saheeli_copies(&mut state, saheeli, sculler, servo);
    disenchant(&mut state, sculler);
    assert_eq!(
        state.objects.get(sculler).card_def,
        id("Tidehollow Sculler")
    );
    assert_eq!(zone(&state, bolt), Zone::Exile);
    assert!(state.stack.is_empty());
    assert_eq!(state.engine.linked_exile_records, vec![link]);
    for projection in linked_exile_views(&state).expect("departed copied Sculler observation") {
        let sources: Vec<&Value> = projection["object_relations"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|relation| {
                relation["relation_kind"] == "exiled_by" && relation["object"]["arena_id"] == bolt.0
            })
            .map(|relation| &relation["exiled_by"])
            .collect();
        assert_eq!(sources.len(), 1, "{projection}");
        assert_eq!(sources[0]["arena_id"], sculler.0);
        assert_eq!(sources[0]["card_db_id"], id("Tidehollow Sculler"));
        assert_eq!(sources[0]["zone"], "Battlefield");
        assert_eq!(
            sources[0]["zone_change_count"],
            link.source.zone_change_count
        );
    }
}

// ---- Assimilation Aegis and Saheeli's -2 on one creature (#1211) ---------------
//
// Each copy effect has its own duration (611.2): the Aegis's lasts while the
// Aegis stays attached, Saheeli's until end of turn. Copy effects apply in
// timestamp order (613.7, 707.2), so the creature shows the newer copy while
// both last and the other one as soon as either ends. It is its own card
// again when both have ended, or when it leaves the battlefield.
//
// When Saheeli targets a creature already equipped with the Aegis, the
// exiled card is itself an artifact creature. This keeps the target legal
// without relying on an earlier copy's artifact type.

/// The stored copiable values of a permanent: definition, name, face, colors
/// and subtypes.
type Form = (u16, String, u8, u8, Vec<u16>);

fn stored_form(state: &GameState, object: ObjectId) -> Form {
    let live = state.objects.get(object);
    (
        live.card_def,
        live.name.clone(),
        live.v4.face_index,
        live.v4.effective_color_mask,
        live.v4.effective_subtype_ids.clone(),
    )
}

/// Who owns and controls a permanent, whether it is a token, and which
/// battlefield incarnation it is. None of these is a copiable value (707.2),
/// so no copy effect starting or ending changes them.
type Identity = (PlayerId, PlayerId, bool, u32);

fn identity(state: &GameState, object: ObjectId) -> Identity {
    let live = state.objects.get(object);
    (
        live.owner,
        live.controller,
        live.v4.is_token,
        live.zone_change_count,
    )
}

/// The colors, power and toughness, and mana value `object` shows.
fn shown(state: &GameState, object: ObjectId) -> (u8, (i32, i32), u16) {
    (
        engine::object_color_mask(state, object),
        power_toughness(state, object),
        engine::object_mana_value(state, object),
    )
}

/// The colors, power and toughness, and mana value printed on `card`.
fn printed(card: &str) -> (u8, (i32, i32), u16) {
    let card = def(card);
    (
        mtg_kernel::card_def::mana_colors_mask(card.colors),
        (
            i32::from(card.power.unwrap()),
            i32::from(card.toughness.unwrap()),
        ),
        card.mana_value,
    )
}

/// `object` is on the battlefield as the creature `card`, showing that card's
/// name, colors, power and toughness, and mana value, and is an artifact
/// exactly when `artifact`.
fn assert_form(state: &GameState, object: ObjectId, card: &str, artifact: bool, when: &str) {
    assert_eq!(zone(state, object), Zone::Battlefield, "{when}");
    assert_eq!(
        CARD_DEFS[state.objects.get(object).card_def as usize].name,
        card,
        "{when}"
    );
    assert_eq!(
        engine::effective_name(state, object),
        def(card).object_name,
        "{when}"
    );
    assert_eq!(shown(state, object), printed(card), "{when}");
    assert!(has_type(state, object, CardType::Creature), "{when}");
    assert_eq!(
        has_type(state, object, CardType::Artifact),
        artifact,
        "{when}"
    );
}

/// The creature `aegis` is attached to, if any.
fn equipped_creature(state: &GameState, aegis: ObjectId) -> Option<ObjectId> {
    state
        .objects
        .get(aegis)
        .v4
        .attached_to
        .map(|link| link.object)
}

/// P0 casts Assimilation Aegis, whose entry trigger exiles the creature
/// `donor` until the Aegis leaves.
fn aegis_exiling(state: &mut GameState, donor: ObjectId) -> ObjectId {
    let aegis = put(state, P0, "Assimilation Aegis", Zone::Hand);
    pool(state, P0, &[ManaColor::W, ManaColor::U], 1);
    cast(state, aegis, &[]);
    let prompt = settle(state);
    assert!(
        matches!(prompt, Some(Decision::ChooseTargets { .. })),
        "{prompt:?}"
    );
    choose_target(state, Target::Object(donor));
    settled(state);
    assert_eq!(zone(state, aegis), Zone::Battlefield);
    assert_eq!(zone(state, donor), Zone::Exile);
    aegis
}

/// P0 casts Saheeli, Sublime Artificer.
fn cast_saheeli(state: &mut GameState) -> ObjectId {
    let saheeli = put(state, P0, "Saheeli, Sublime Artificer", Zone::Hand);
    pool(state, P0, &[ManaColor::U, ManaColor::R], 1);
    cast(state, saheeli, &[]);
    settled(state);
    assert_eq!(loyalty(state, saheeli), Some(5));
    saheeli
}

/// P0 pays equip {2} to attach `aegis` to `host`. The attach trigger
/// resolves without a prompt when it has at most one linked card.
fn equip(state: &mut GameState, aegis: ObjectId, host: ObjectId) {
    let who = identity(state, host);
    pool(state, P0, &[ManaColor::W; 2], 0);
    activate(state, aegis, 0, &[Target::Object(host)]);
    settled(state);
    assert_eq!(equipped_creature(state, aegis), Some(host));
    assert_eq!(identity(state, host), who, "as the Aegis's copy");
}

/// `equip` with the Aegis that exiled the Myr Enforcer `enforcer`. Returns
/// the form that copy gives `host`.
fn equip_aegis(state: &mut GameState, aegis: ObjectId, host: ObjectId, enforcer: ObjectId) -> Form {
    equip(state, aegis, host);
    assert_eq!(zone(state, enforcer), Zone::Exile);
    assert_form(state, host, "Myr Enforcer", true, "as the Aegis's copy");
    stored_form(state, host)
}

/// Saheeli's -2 makes `host` an artifact copy of the Gurmag Angler `angler`
/// until end of turn. Returns the form that copy gives `host`.
fn copy_angler(state: &mut GameState, saheeli: ObjectId, host: ObjectId, angler: ObjectId) -> Form {
    let who = identity(state, host);
    saheeli_copies(state, saheeli, host, angler);
    assert_eq!(loyalty(state, saheeli), Some(3));
    assert_form(state, host, "Gurmag Angler", true, "as Saheeli's copy");
    assert_eq!(identity(state, host), who, "as Saheeli's copy");
    stored_form(state, host)
}

/// P0 casts a second Saheeli, Sublime Artificer beside `first` and keeps the
/// new one under the legend rule (704.5j), so a -2 is available again in the
/// turn `first` used its own.
fn cast_second_saheeli(state: &mut GameState, first: ObjectId) -> ObjectId {
    let second = put(state, P0, "Saheeli, Sublime Artificer", Zone::Hand);
    pool(state, P0, &[ManaColor::U, ManaColor::R], 1);
    cast(state, second, &[]);
    let mut legend_choices = 0;
    settle_with(state, |_, decision| match decision {
        Decision::ChooseLegendPermanent { candidates, .. } => {
            assert!(
                candidates.contains(&first) && candidates.contains(&second),
                "{candidates:?}"
            );
            legend_choices += 1;
            Action::ChooseLegendPermanent(second)
        }
        other => panic!("unexpected choice: {other:?}"),
    });
    assert_eq!(legend_choices, 1);
    assert_eq!(zone(state, first), Zone::Graveyard);
    assert_eq!(loyalty(state, second), Some(5));
    second
}

/// Which of the two copy effects started later and so applies on top.
enum Newer {
    Saheeli,
    Aegis,
}

/// A creature under an Assimilation Aegis copy of Myr Enforcer and a Saheeli
/// copy of another creature at once.
struct TwoCopies {
    state: GameState,
    host: ObjectId,
    aegis: ObjectId,
    enforcer: ObjectId,
    /// `host`'s owner, controller, token status and incarnation from before
    /// either copy.
    who: Identity,
    /// `host`'s stored form before either copy.
    own: Form,
    /// The form the Aegis's copy gives `host`.
    as_enforcer: Form,
    /// The card Saheeli's copy makes `host`.
    model: &'static str,
    /// The form Saheeli's copy gives `host`.
    as_model: Form,
}

/// A first main phase of P0 with `card` on the battlefield under P0.
fn with_creature(card: &str) -> (GameState, ObjectId) {
    let mut state = plains();
    let creature = put(&mut state, P0, card, Zone::Battlefield);
    (state, creature)
}

/// Puts P0's creature `host` under both copies in P0's first main phase.
/// P0's Aegis exiles P1's Myr Enforcer and Saheeli's -2 copies P0's Gurmag
/// Angler. The effect `newer` names starts second, so `host` shows it.
fn two_copies((mut state, host): (GameState, ObjectId), newer: Newer) -> TwoCopies {
    let who = identity(&state, host);
    let own = stored_form(&state, host);
    let angler = put(&mut state, P0, "Gurmag Angler", Zone::Battlefield);
    let enforcer = put(&mut state, P1, "Myr Enforcer", Zone::Battlefield);
    let aegis = aegis_exiling(&mut state, enforcer);
    let saheeli = cast_saheeli(&mut state);
    let (as_enforcer, as_model) = match newer {
        Newer::Saheeli => {
            let as_enforcer = equip_aegis(&mut state, aegis, host, enforcer);
            let as_angler = copy_angler(&mut state, saheeli, host, angler);
            (as_enforcer, as_angler)
        }
        Newer::Aegis => {
            let as_angler = copy_angler(&mut state, saheeli, host, angler);
            let as_enforcer = equip_aegis(&mut state, aegis, host, enforcer);
            (as_enforcer, as_angler)
        }
    };
    assert_eq!(equipped_creature(&state, aegis), Some(host));
    assert_eq!(zone(&state, enforcer), Zone::Exile);
    assert_eq!(identity(&state, host), who, "under both copies");
    assert!(state.active_player == P0 && state.step == Step::Main1);
    TwoCopies {
        state,
        host,
        aegis,
        enforcer,
        who,
        own,
        as_enforcer,
        model: "Gurmag Angler",
        as_model,
    }
}

/// The renewal position. P0's prototyped Boulderbranch Golem is Saheeli's
/// artifact copy of Gurmag Angler, then the Aegis's Myr Enforcer copy, and
/// then, in the same turn, a second Saheeli's artifact copy of Llanowar
/// Elves. Both of Saheeli's copies last until end of turn, so from here the
/// Golem is under an Aegis copy and a newer copy of Saheeli's, exactly as
/// `two_copies` leaves it with `Newer::Saheeli`: the first Saheeli copy
/// never shows again.
fn saheeli_copy_renewed_over_an_aegis_copy() -> TwoCopies {
    let (mut state, host) = prototyped_golem();
    let who = identity(&state, host);
    let own = stored_form(&state, host);
    let angler = put(&mut state, P0, "Gurmag Angler", Zone::Battlefield);
    let elves = put(&mut state, P0, "Llanowar Elves", Zone::Battlefield);
    let enforcer = put(&mut state, P1, "Myr Enforcer", Zone::Battlefield);
    let aegis = aegis_exiling(&mut state, enforcer);
    let first = cast_saheeli(&mut state);
    copy_angler(&mut state, first, host, angler);
    let as_enforcer = equip_aegis(&mut state, aegis, host, enforcer);
    let second = cast_second_saheeli(&mut state, first);
    saheeli_copies(&mut state, second, host, elves);
    assert_eq!(loyalty(&state, second), Some(3));
    let when = "as the second Saheeli's copy";
    assert_form(&state, host, "Llanowar Elves", true, when);
    assert_eq!(identity(&state, host), who, "{when}");
    let as_model = stored_form(&state, host);
    assert_eq!(equipped_creature(&state, aegis), Some(host));
    assert_eq!(zone(&state, enforcer), Zone::Exile);
    assert!(state.active_player == P0 && state.step == Step::Main1);
    TwoCopies {
        state,
        host,
        aegis,
        enforcer,
        who,
        own,
        as_enforcer,
        model: "Llanowar Elves",
        as_model,
    }
}

/// P0's turn ends: the game passes its cleanup step and reaches P1's first
/// main phase.
fn through_cleanup(state: &mut GameState) {
    assert!(state.active_player == P0);
    to_next_main(state, P1);
    assert!(state.active_player == P1 && state.step == Step::Main1);
}

/// The Myr Enforcer the Aegis exiled is back under P1's control and is the
/// only Myr Enforcer on the battlefield.
fn assert_enforcer_returned(state: &GameState, enforcer: ObjectId) {
    assert_eq!(named(state, P1, "Myr Enforcer"), vec![enforcer]);
    assert!(named(state, P0, "Myr Enforcer").is_empty());
}

/// P0 destroys the Aegis while both copies last. Only its copy ends: the
/// exiled Myr Enforcer returns and the creature is Saheeli's artifact copy
/// until cleanup, then has its own form again. Returns the state after that
/// cleanup and the creature.
fn aegis_copy_ends_first(game: TwoCopies) -> (GameState, ObjectId) {
    let TwoCopies {
        mut state,
        host,
        aegis,
        enforcer,
        who,
        own,
        model,
        as_model,
        ..
    } = game;
    disenchant(&mut state, aegis);
    assert_enforcer_returned(&state, enforcer);
    assert_form(&state, host, model, true, "after the Aegis left");
    assert_eq!(stored_form(&state, host), as_model, "after the Aegis left");
    assert_eq!(identity(&state, host), who, "after the Aegis left");
    through_cleanup(&mut state);
    assert_eq!(stored_form(&state, host), own, "after cleanup");
    assert_eq!(identity(&state, host), who, "after cleanup");
    assert_enforcer_returned(&state, enforcer);
    (state, host)
}

/// Cleanup passes while both copies last. Only Saheeli's copy ends: the
/// creature is the Aegis's Myr Enforcer copy for as long as the Aegis stays
/// attached, and has its own form again once P0 destroys the Aegis on the
/// next turn, which returns the Myr Enforcer. Returns that state and the
/// creature.
fn saheeli_copy_ends_first(game: TwoCopies) -> (GameState, ObjectId) {
    let TwoCopies {
        mut state,
        host,
        aegis,
        enforcer,
        who,
        own,
        as_enforcer,
        ..
    } = game;
    through_cleanup(&mut state);
    assert_eq!(
        equipped_creature(&state, aegis),
        Some(host),
        "after cleanup"
    );
    assert_eq!(zone(&state, enforcer), Zone::Exile, "after cleanup");
    assert_form(&state, host, "Myr Enforcer", true, "after cleanup");
    assert_eq!(stored_form(&state, host), as_enforcer, "after cleanup");
    assert_eq!(identity(&state, host), who, "after cleanup");
    to_next_main(&mut state, P0);
    disenchant(&mut state, aegis);
    assert_enforcer_returned(&state, enforcer);
    assert_eq!(stored_form(&state, host), own, "after the Aegis left");
    assert_eq!(identity(&state, host), who, "after the Aegis left");
    (state, host)
}

/// P0 destroys the creature, an artifact under either stacking, while both
/// copies last. Both end with it: the card in the graveyard is the creature's
/// own card, also after cleanup, and the Aegis stays on the battlefield
/// unattached, still keeping the Myr Enforcer exiled.
fn creature_leaves_first(game: TwoCopies) {
    let TwoCopies {
        mut state,
        host,
        aegis,
        enforcer,
        who,
        own,
        ..
    } = game;
    disenchant(&mut state, host);
    let check = |state: &GameState, when: &str| {
        assert_eq!(zone(state, host), Zone::Graveyard, "{when}");
        assert_eq!(stored_form(state, host), own, "{when}");
        let card = state.objects.get(host);
        assert_eq!((card.owner, card.v4.is_token), (who.0, who.2), "{when}");
        assert_eq!(zone(state, aegis), Zone::Battlefield, "{when}");
        assert_eq!(equipped_creature(state, aegis), None, "{when}");
        assert_eq!(zone(state, enforcer), Zone::Exile, "{when}");
        assert!(named(state, P0, "Myr Enforcer").is_empty(), "{when}");
    };
    check(&state, "after the creature left");
    through_cleanup(&mut state);
    check(&state, "after cleanup");
}

/// The main position. Llanowar Elves is a Myr Enforcer through the Aegis and
/// then an artifact Gurmag Angler through Saheeli. Destroying the Aegis ends
/// the older copy only, so the Elves stays the artifact Angler until cleanup
/// and is Llanowar Elves from then on, beside the one returned Myr Enforcer.
#[test]
fn aegis_copy_ending_under_a_newer_saheeli_copy_leaves_that_copy_until_cleanup() {
    let game = two_copies(with_creature("Llanowar Elves"), Newer::Saheeli);
    let (state, elves) = aegis_copy_ends_first(game);
    assert_form(&state, elves, "Llanowar Elves", false, "after both ended");
}

/// The other order for the same stacking: cleanup ends Saheeli's newer copy
/// first, the Elves is the Aegis's Myr Enforcer copy again, and it is
/// Llanowar Elves once the Aegis leaves.
#[test]
fn saheeli_copy_ending_above_an_older_aegis_copy_leaves_that_copy_in_place() {
    let game = two_copies(with_creature("Llanowar Elves"), Newer::Saheeli);
    let (state, elves) = saheeli_copy_ends_first(game);
    assert_form(&state, elves, "Llanowar Elves", false, "after both ended");
}

/// A newer Aegis copy above Saheeli's. Baleful Strix, an artifact creature,
/// is an artifact Gurmag Angler through Saheeli and then a Myr Enforcer
/// through the Aegis. Cleanup ends the older copy only, so the Strix stays
/// the Aegis's Myr Enforcer copy and is Baleful Strix once the Aegis leaves.
#[test]
fn saheeli_copy_ending_under_a_newer_aegis_copy_leaves_that_copy_in_place() {
    let game = two_copies(with_creature("Baleful Strix"), Newer::Aegis);
    let (state, strix) = saheeli_copy_ends_first(game);
    assert_form(&state, strix, "Baleful Strix", true, "after both ended");
}

/// The other order for that stacking: destroying the Aegis ends its newer
/// copy first, the Strix is Saheeli's artifact Gurmag Angler again until
/// cleanup, and Baleful Strix from then on.
#[test]
fn aegis_copy_ending_above_an_older_saheeli_copy_leaves_that_copy_until_cleanup() {
    let game = two_copies(with_creature("Baleful Strix"), Newer::Aegis);
    let (state, strix) = aegis_copy_ends_first(game);
    assert_form(&state, strix, "Baleful Strix", true, "after both ended");
}

/// The creature leaves first, as Saheeli's artifact Gurmag Angler above the
/// Aegis's copy: the card in the graveyard is Llanowar Elves.
#[test]
fn creature_leaving_under_an_aegis_copy_and_a_newer_saheeli_copy_is_its_own_card() {
    creature_leaves_first(two_copies(with_creature("Llanowar Elves"), Newer::Saheeli));
}

/// The creature leaves first, as the Aegis's Myr Enforcer copy above
/// Saheeli's: the card in the graveyard is Baleful Strix.
#[test]
fn creature_leaving_under_a_saheeli_copy_and_a_newer_aegis_copy_is_its_own_card() {
    creature_leaves_first(two_copies(with_creature("Baleful Strix"), Newer::Aegis));
}

/// P0's Vaultborn Tyrant dies to Wrath of God in P0's first main phase, and
/// its trigger leaves a token copy that is an artifact in addition to its
/// other types. Returns the state and that token.
fn vaultborn_artifact_token() -> (GameState, ObjectId) {
    let (mut state, tyrant) = with_creature("Vaultborn Tyrant");
    let wrath = put(&mut state, P0, "Wrath of God", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::W, ManaColor::W], 2);
    cast(&mut state, wrath, &[]);
    settled(&mut state);
    assert_eq!(zone(&state, tyrant), Zone::Graveyard);
    let tokens = named(&state, P0, "Vaultborn Tyrant");
    assert_eq!(tokens.len(), 1, "the dies trigger made one token copy");
    assert_vaultborn_token(&state, tokens[0], "as created");
    (state, tokens[0])
}

/// `token` is the Vaultborn Tyrant artifact creature token its trigger made.
fn assert_vaultborn_token(state: &GameState, token: ObjectId, when: &str) {
    assert!(state.objects.get(token).v4.is_token, "{when}");
    assert_form(state, token, "Vaultborn Tyrant", true, when);
    assert!(has_subtype(state, token, Subtype::Dinosaur), "{when}");
    assert!(keyword(state, token, Keywords::TRAMPLE), "{when}");
}

/// A genuine Vaultborn Tyrant token under both copies has its own token
/// form again, still an artifact, once the Aegis's copy and then Saheeli's
/// have ended.
///
/// The Aegis donor is the artifact creature Myr Enforcer, so Saheeli's
/// target is an artifact by the Aegis copy's own values. With Llanowar Elves
/// as the donor it would not be one: "an artifact in addition" is an
/// exception of the copy effect that made the token (707.9b), so it is part
/// of the token's copiable values and the Aegis's later copy effect
/// overwrites it (707.2, 613.7). The token would be a plain Llanowar Elves
/// copy, which Saheeli's -2 cannot target.
#[test]
fn vaultborn_token_under_both_copies_keeps_its_token_form_when_the_aegis_copy_ends_first() {
    let game = two_copies(vaultborn_artifact_token(), Newer::Saheeli);
    let (state, token) = aegis_copy_ends_first(game);
    assert_vaultborn_token(&state, token, "after both ended");
}

/// The same token when cleanup ends Saheeli's copy first and the Aegis
/// leaves on a later turn.
#[test]
fn vaultborn_token_under_both_copies_keeps_its_token_form_when_saheelis_copy_ends_first() {
    let game = two_copies(vaultborn_artifact_token(), Newer::Saheeli);
    let (state, token) = saheeli_copy_ends_first(game);
    assert_vaultborn_token(&state, token, "after both ended");
}

/// `object` is on the battlefield as a copy of Vaultborn Tyrant with
/// Absorbing Man's exceptions: it has his name and is a legendary 4/4 Human
/// Villain creature with vigilance, in addition to the Tyrant's own mana
/// value, Dinosaur type and trample.
fn assert_absorbing_tyrant(state: &GameState, object: ObjectId, when: &str) {
    assert_eq!(zone(state, object), Zone::Battlefield, "{when}");
    assert_eq!(
        state.objects.get(object).card_def,
        id("Vaultborn Tyrant"),
        "{when}"
    );
    assert_eq!(
        engine::effective_name(state, object),
        "Absorbing Man",
        "{when}"
    );
    assert_eq!(power_toughness(state, object), (4, 4), "{when}");
    assert_eq!(
        engine::object_mana_value(state, object),
        def("Vaultborn Tyrant").mana_value,
        "{when}"
    );
    assert!(has_type(state, object, CardType::Creature), "{when}");
    assert!(
        engine::effective_supertypes(state, object).contains(&Supertype::Legendary),
        "{when}"
    );
    for subtype in [Subtype::Human, Subtype::Villain, Subtype::Dinosaur] {
        assert!(has_subtype(state, object, subtype), "{when}");
    }
    assert!(keyword(state, object, Keywords::VIGILANCE), "{when}");
    assert!(keyword(state, object, Keywords::TRAMPLE), "{when}");
}

/// The game plays on to P1's next first main phase, where the precombat main
/// trigger of P1's Absorbing Man `man` asks P1 once for up to one target and
/// P1 chooses `target`. The trigger has resolved when this returns.
fn absorbing_man_copies(state: &mut GameState, man: ObjectId, target: ObjectId) {
    assert_eq!(state.active_player, P0);
    let turn = state.turn;
    let mut prompts = 0;
    run_until(
        state,
        |s| {
            s.active_player == P1
                && s.step == Step::Main1
                && s.stack.is_empty()
                && s.engine.pending_triggers.is_empty()
        },
        |_, decision| match decision {
            Decision::ChooseTargets {
                player: P1,
                spell,
                legal_targets,
                can_finish: true,
                ..
            } if *spell == man => {
                assert!(
                    legal_targets.contains(&Target::Object(target)),
                    "{legal_targets:?}"
                );
                prompts += 1;
                Some(Action::ChooseTarget(Target::Object(target)))
            }
            _ => None,
        },
    );
    // The turn counter advances when play returns to the starting player, P0.
    assert_eq!(state.turn, turn, "stopped at P1's first precombat main");
    assert_eq!(prompts, 1, "Absorbing Man's trigger chose its target once");
}

/// P0 casts Reanimate on a Phyrexian Metamorph card in P0's graveyard and has
/// it enter as a copy of `permanent`. Returns the Metamorph, which moved to
/// the battlefield once, under its owner P0.
fn reanimated_metamorph_copying(state: &mut GameState, permanent: ObjectId) -> ObjectId {
    let metamorph = put(state, P0, "Phyrexian Metamorph", Zone::Graveyard);
    let card = identity(state, metamorph);
    let reanimate = put(state, P0, "Reanimate", Zone::Hand);
    pool(state, P0, &[ManaColor::B], 0);
    cast(state, reanimate, &[Target::Object(metamorph)]);
    let prompt = settle(state);
    assert!(
        matches!(
            &prompt,
            Some(Decision::ChooseEffectTargets {
                player: P0,
                source,
                legal_targets,
                can_finish: true,
                ..
            }) if *source == metamorph && legal_targets.contains(&Target::Object(permanent))
        ),
        "{prompt:?}"
    );
    act(state, Action::ChooseEffectTarget(Target::Object(permanent)));
    settled(state);
    assert_eq!(zone(state, metamorph), Zone::Battlefield);
    assert_eq!(
        identity(state, metamorph),
        (card.0, P0, card.2, card.3 + 1),
        "as Phyrexian Metamorph's copy"
    );
    metamorph
}

/// Phyrexian Metamorph copies an Absorbing Man that is a copy of a Vaultborn
/// Tyrant token wearing an Aegis copy of another Vaultborn Tyrant.
///
/// P0's real Vaultborn Tyrant token is the copy of an Aegis that exiled P1's
/// Vaultborn Tyrant, a card that is no artifact, so the token shows no
/// artifact type of its own while the Aegis stays attached. P0's Mycosynth
/// Lattice makes every permanent an artifact, which lets the precombat main
/// trigger of P1's Absorbing Man target the token. Absorbing Man is then a
/// copy of Vaultborn Tyrant with his own exceptions until P1's next turn. On
/// P0's next turn Reanimate returns Phyrexian Metamorph, which enters as a
/// copy of that still active Absorbing Man: the engine accepts the record
/// Absorbing Man's copy left of its target, and the copy completes.
///
/// The Lattice stays on the battlefield throughout, so nothing here reads
/// whether either copy would be an artifact without it. No permanent changes
/// owner, controller or incarnation after it entered.
#[test]
fn metamorph_copies_absorbing_man_copying_a_vaultborn_token_under_an_aegis_copy() {
    let (mut state, token) = vaultborn_artifact_token();
    let token_is = identity(&state, token);
    let tyrant = put(&mut state, P1, "Vaultborn Tyrant", Zone::Battlefield);
    let aegis = aegis_exiling(&mut state, tyrant);
    equip(&mut state, aegis, token);
    assert_eq!(zone(&state, tyrant), Zone::Exile);
    let when = "as the Aegis's copy";
    assert_form(&state, token, "Vaultborn Tyrant", false, when);

    let lattice = put(&mut state, P0, "Mycosynth Lattice", Zone::Hand);
    pool(&mut state, P0, &[], 6);
    cast(&mut state, lattice, &[]);
    settled(&mut state);
    assert_eq!(zone(&state, lattice), Zone::Battlefield);
    assert!(has_type(&state, token, CardType::Artifact), "the Lattice");

    let man = put(&mut state, P1, "Absorbing Man", Zone::Battlefield);
    let man_is = identity(&state, man);
    absorbing_man_copies(&mut state, man, token);
    let check = |state: &GameState, when: &str| {
        assert_absorbing_tyrant(state, man, when);
        assert_eq!(identity(state, man), man_is, "{when}");
        assert_eq!(identity(state, token), token_is, "{when}");
        assert_eq!(equipped_creature(state, aegis), Some(token), "{when}");
        assert_eq!(zone(state, tyrant), Zone::Exile, "{when}");
        assert_eq!(zone(state, lattice), Zone::Battlefield, "{when}");
    };
    check(&state, "as Absorbing Man's copy");

    to_next_main(&mut state, P0);
    check(&state, "on P0's next turn");
    let metamorph = reanimated_metamorph_copying(&mut state, man);
    let when = "as Phyrexian Metamorph's copy";
    assert_absorbing_tyrant(&state, metamorph, when);
    check(&state, when);
}

/// P0 casts Boulderbranch Golem for its prototype cost {3}{G} in P0's first
/// main phase: a green 3/3 with mana value 4, whose entry trigger gains 3
/// life. Returns the state and the Golem.
fn prototyped_golem() -> (GameState, ObjectId) {
    let mut state = plains();
    let golem = put(&mut state, P0, "Boulderbranch Golem", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::G], 3);
    assert!(castable(&mut state, golem));
    act(&mut state, Action::CastSpell(golem));
    if let Decision::ChooseCastMode { options, .. } = next(&mut state) {
        let prototype = engine::CastMode::Alternative;
        assert!(options.contains(&prototype), "{options:?}");
        act(&mut state, Action::ChooseCastMode(prototype));
    }
    settled(&mut state);
    assert_eq!(life(&state, P0), 23, "the entry trigger read power 3");
    assert_prototyped_golem(&state, golem, "as cast");
    (state, golem)
}

/// `golem` is on the battlefield as a prototyped Boulderbranch Golem (718.3):
/// a green 3/3 artifact creature with mana value 4, not the printed colorless
/// 6/5 with mana value 7.
fn assert_prototyped_golem(state: &GameState, golem: ObjectId, when: &str) {
    assert_eq!(zone(state, golem), Zone::Battlefield, "{when}");
    assert_eq!(
        CARD_DEFS[state.objects.get(golem).card_def as usize].name,
        "Boulderbranch Golem",
        "{when}"
    );
    assert_eq!(
        shown(state, golem),
        (mana_color_mask(ManaColor::G), (3, 3), 4),
        "{when}"
    );
    assert!(has_type(state, golem, CardType::Artifact), "{when}");
    assert!(has_type(state, golem, CardType::Creature), "{when}");
}

/// A prototyped Boulderbranch Golem under the Aegis's copy and then
/// Saheeli's copy of Gurmag Angler, which is not prototyped. Under each copy
/// it shows that card's own colors, power and toughness, and mana value.
/// Cleanup ends Saheeli's copy with the Aegis still attached, and when the
/// Aegis leaves the Golem is the prototyped green 3/3 with mana value 4
/// again, not the printed colorless 6/5.
#[test]
fn prototyped_golem_under_an_aegis_copy_and_a_newer_saheeli_copy_returns_prototyped() {
    let game = two_copies(prototyped_golem(), Newer::Saheeli);
    let (state, golem) = saheeli_copy_ends_first(game);
    assert_prototyped_golem(&state, golem, "after both ended");
}

/// The same Golem with Saheeli's copy first and the Aegis's copy applied over
/// it. The Aegis's Myr Enforcer copy stays through cleanup, and the Golem is
/// prototyped again when the Aegis leaves.
#[test]
fn prototyped_golem_under_a_saheeli_copy_and_a_newer_aegis_copy_returns_prototyped() {
    let game = two_copies(prototyped_golem(), Newer::Aegis);
    let (state, golem) = saheeli_copy_ends_first(game);
    assert_prototyped_golem(&state, golem, "after both ended");
}

/// A second Saheeli copy resolving over the newer Aegis copy is the newest
/// copy on the Golem. Destroying the Aegis ends the Aegis's copy only: the
/// Golem stays the second Saheeli's artifact Llanowar Elves, not the first
/// one's Gurmag Angler, until cleanup, and is the prototyped Golem from then
/// on.
#[test]
fn saheeli_copy_renewed_over_a_newer_aegis_copy_outlasts_that_aegis_copy() {
    let game = saheeli_copy_renewed_over_an_aegis_copy();
    let (state, golem) = aegis_copy_ends_first(game);
    assert_prototyped_golem(&state, golem, "after both ended");
}

/// The other order for the renewal: cleanup ends both of Saheeli's copies,
/// the Golem is the Aegis's Myr Enforcer copy again, and it is the prototyped
/// Golem once the Aegis leaves.
#[test]
fn saheeli_copy_renewed_over_a_newer_aegis_copy_ends_at_cleanup_above_it() {
    let game = saheeli_copy_renewed_over_an_aegis_copy();
    let (state, golem) = saheeli_copy_ends_first(game);
    assert_prototyped_golem(&state, golem, "after both ended");
}

/// Equal printings. P0's prototyped Boulderbranch Golem wears an Aegis that
/// exiled P1's Boulderbranch Golem, a card that was never cast prototyped.
/// The Aegis's copy has that card's values (707.2): a colorless 6/5 with mana
/// value 7, though the creature beneath it is the prototyped green 3/3 of the
/// same printing. Saheeli's copy of Gurmag Angler above it ends at cleanup
/// and leaves the Aegis's copy as it was. The Golem is the prototyped green
/// 3/3 again when the Aegis leaves.
#[test]
fn prototyped_golem_under_an_aegis_copy_of_an_unprototyped_golem_shows_that_card() {
    let (mut state, golem) = prototyped_golem();
    let who = identity(&state, golem);
    let own = stored_form(&state, golem);
    let angler = put(&mut state, P0, "Gurmag Angler", Zone::Battlefield);
    let donor = put(&mut state, P1, "Boulderbranch Golem", Zone::Battlefield);
    assert_form(&state, donor, "Boulderbranch Golem", true, "the donor");
    let aegis = aegis_exiling(&mut state, donor);
    let saheeli = cast_saheeli(&mut state);
    equip(&mut state, aegis, golem);
    assert_eq!(zone(&state, donor), Zone::Exile);
    let when = "as the Aegis's copy";
    assert_form(&state, golem, "Boulderbranch Golem", true, when);
    let as_donor = stored_form(&state, golem);
    copy_angler(&mut state, saheeli, golem, angler);
    through_cleanup(&mut state);
    let when = "after cleanup";
    assert_eq!(equipped_creature(&state, aegis), Some(golem), "{when}");
    assert_eq!(zone(&state, donor), Zone::Exile, "{when}");
    assert_form(&state, golem, "Boulderbranch Golem", true, when);
    assert_eq!(stored_form(&state, golem), as_donor, "{when}");
    assert_eq!(identity(&state, golem), who, "{when}");
    to_next_main(&mut state, P0);
    disenchant(&mut state, aegis);
    let when = "after the Aegis left";
    assert_eq!(named(&state, P1, "Boulderbranch Golem"), vec![donor]);
    assert_eq!(stored_form(&state, golem), own, "{when}");
    assert_eq!(identity(&state, golem), who, "{when}");
    assert_prototyped_golem(&state, golem, when);
}

fn resume_copy_game(state: &GameState) -> GameState {
    let mut restored: GameState =
        serde_json::from_slice(&serde_json::to_vec(state).unwrap()).unwrap();
    engine::step(&mut restored, Action::Pass).expect("the retained copy must still be legal");
    restored
}

/// The prototype belongs to the original Golem, not the Myr Enforcer
/// currently visible through the Aegis. Saheeli's earlier copy has expired.
#[test]
fn reanimated_metamorph_copies_the_enforcer_above_a_prototype_after_cleanup() {
    let TwoCopies {
        mut state,
        host,
        aegis,
        enforcer,
        who,
        ..
    } = two_copies(prototyped_golem(), Newer::Aegis);
    through_cleanup(&mut state);
    to_next_main(&mut state, P0);
    assert_form(&state, host, "Myr Enforcer", true, "after cleanup");
    assert_eq!(zone(&state, enforcer), Zone::Exile);
    let copy = reanimated_metamorph_copying(&mut state, host);
    assert_form(&state, copy, "Myr Enforcer", true, "at entry");
    disenchant(&mut state, aegis);
    assert_eq!(zone(&state, enforcer), Zone::Battlefield);
    assert_eq!(identity(&state, host), who);
    assert_prototyped_golem(&state, host, "after the Aegis left");
    assert_form(&state, copy, "Myr Enforcer", true, "after the Aegis left");
    let restored = resume_copy_game(&state);
    assert_prototyped_golem(&restored, host, "after reload");
    assert_form(&restored, copy, "Myr Enforcer", true, "after reload");
}

/// Phasing keeps the same incarnation and timestamp, including for a
/// directly phased Equipment whose attachment is held until it phases in.
fn phase_artifact(state: &GameState, target: ObjectId) -> GameState {
    let mut phased = state.clone();
    let charm = put(&mut phased, P0, "Vision Charm", Zone::Hand);
    pool(&mut phased, P0, &[ManaColor::U], 0);
    cast_mode(&mut phased, charm, 2, &[Target::Object(target)]);
    settled(&mut phased);
    assert_eq!(zone(&phased, target), Zone::Command);
    assert_eq!(
        phased.objects.get(target).zone_change_count,
        state.objects.get(target).zone_change_count
    );
    assert_eq!(
        phased.objects.get(target).v4.layer_timestamp,
        state.objects.get(target).v4.layer_timestamp
    );
    phased
}

/// The two Golems share a card definition. The copy must keep the 6/5
/// it saw even when its model goes back to being a green 3/3.
#[test]
fn reanimated_metamorph_keeps_the_full_size_golem_after_the_aegis_moves_and_leaves() {
    let (mut state, host) = prototyped_golem();
    let donor = put(&mut state, P1, "Boulderbranch Golem", Zone::Battlefield);
    let other = put(&mut state, P0, "Llanowar Elves", Zone::Battlefield);
    let aegis = aegis_exiling(&mut state, donor);
    equip(&mut state, aegis, host);
    assert_form(
        &state,
        host,
        "Boulderbranch Golem",
        true,
        "the equipped model",
    );
    let copy = reanimated_metamorph_copying(&mut state, host);
    assert_form(&state, copy, "Boulderbranch Golem", true, "at entry");

    let phased = phase_artifact(&state, aegis);
    assert_prototyped_golem(&phased, host, "with the Aegis phased out");
    let restored = resume_copy_game(&phased);
    assert_form(&restored, copy, "Boulderbranch Golem", true, "same host");

    equip(&mut state, aegis, other);
    assert_eq!(zone(&state, donor), Zone::Exile);
    assert_prototyped_golem(&state, host, "after moving the Aegis");
    for target in [aegis, other, copy] {
        let phased = phase_artifact(&state, target);
        let restored = resume_copy_game(&phased);
        if target != copy {
            assert_form(&restored, copy, "Boulderbranch Golem", true, "later move");
        }
    }
    let restored = resume_copy_game(&state);
    assert_form(
        &restored,
        copy,
        "Boulderbranch Golem",
        true,
        "with the card still exiled",
    );
    disenchant(&mut state, aegis);
    assert_eq!(zone(&state, donor), Zone::Battlefield);
    let restored = resume_copy_game(&state);
    assert_prototyped_golem(&restored, host, "after reload");
    assert_form(&restored, copy, "Boulderbranch Golem", true, "after reload");
}

fn springheart_copy_of_golem(state: &mut GameState, golem: ObjectId) -> ObjectId {
    let nantuko = put(state, P0, "Springheart Nantuko", Zone::Hand);
    pool(state, P0, &[ManaColor::G], 1);
    cast_mode(state, nantuko, 1, &[Target::Object(golem)]);
    settled(state);
    let forest = put(state, P0, "Forest", Zone::Hand);
    pool(state, P0, &[ManaColor::G], 1);
    play_land(state, forest);
    assert_eq!(mana(state, P0, ManaColor::G), 0);
    assert_eq!(mana(state, P0, ManaColor::C), 0);
    let tokens: Vec<_> = named(state, P0, "Boulderbranch Golem")
        .into_iter()
        .filter(|&id| state.objects.get(id).v4.is_token)
        .collect();
    assert_eq!(tokens.len(), 1);
    tokens[0]
}

fn borrow_full_golem_over_prototype(mut state: GameState, host: ObjectId) {
    let original = identity(&state, host);
    assert_prototyped_golem(&state, host, "the copy before equip");
    let full = put(&mut state, P1, "Boulderbranch Golem", Zone::Battlefield);
    let aegis = aegis_exiling(&mut state, full);
    equip(&mut state, aegis, host);
    assert_form(
        &state,
        host,
        "Boulderbranch Golem",
        true,
        "the full-size model",
    );
    let receiver = reanimated_metamorph_copying(&mut state, host);
    assert_form(&state, receiver, "Boulderbranch Golem", true, "at entry");
    disenchant(&mut state, aegis);
    let restored = resume_copy_game(&state);
    assert_eq!(identity(&restored, host), original);
    assert_prototyped_golem(&restored, host, "after losing Aegis");
    assert_form(
        &restored,
        receiver,
        "Boulderbranch Golem",
        true,
        "after reload",
    );
}

#[test]
fn metamorph_keeps_the_full_golem_borrowed_over_a_springheart_token() {
    let (mut state, golem) = prototyped_golem();
    let token = springheart_copy_of_golem(&mut state, golem);
    borrow_full_golem_over_prototype(state, token);
}

#[test]
fn metamorph_keeps_the_full_golem_borrowed_over_an_earlier_metamorph() {
    for cast_first in [true, false] {
        let (mut state, golem) = prototyped_golem();
        let host = if cast_first {
            let morph = put(&mut state, P0, "Phyrexian Metamorph", Zone::Hand);
            pool(&mut state, P0, &[ManaColor::U], 3);
            cast(&mut state, morph, &[]);
            settle_choosing(&mut state, golem);
            morph
        } else {
            reanimated_metamorph_copying(&mut state, golem)
        };
        borrow_full_golem_over_prototype(state, host);
    }
}

#[test]
fn a_prototyped_token_cannot_lend_an_aegis_copy_it_only_gets_later() {
    let (mut state, golem) = prototyped_golem();
    let token = springheart_copy_of_golem(&mut state, golem);
    let full = put(&mut state, P1, "Boulderbranch Golem", Zone::Battlefield);
    let aegis = aegis_exiling(&mut state, full);
    let model = put(&mut state, P0, "Boulderbranch Golem", Zone::Battlefield);
    let receiver = reanimated_metamorph_copying(&mut state, model);
    assert_form(&state, receiver, "Boulderbranch Golem", true, "at entry");
    equip(&mut state, aegis, token);
    disenchant(&mut state, aegis);
    assert_prototyped_golem(&state, token, "after the later borrow");
    refuse_substituted_model(&state, token);
}

#[test]
fn saheeli_copies_the_full_size_golem_shown_over_a_prototype() {
    let (mut state, host) = prototyped_golem();
    let donor = put(&mut state, P1, "Boulderbranch Golem", Zone::Battlefield);
    let artifact = put(&mut state, P0, "Myr Enforcer", Zone::Battlefield);
    let aegis = aegis_exiling(&mut state, donor);
    let saheeli = cast_saheeli(&mut state);
    equip(&mut state, aegis, host);
    saheeli_copies(&mut state, saheeli, artifact, host);
    assert_form(
        &state,
        artifact,
        "Boulderbranch Golem",
        true,
        "during Saheeli's copy",
    );
    disenchant(&mut state, aegis);
    assert_prototyped_golem(&state, host, "after the Aegis left");
    assert_form(
        &state,
        artifact,
        "Boulderbranch Golem",
        true,
        "after the Aegis left",
    );
    through_cleanup(&mut state);
    assert_form(&state, artifact, "Myr Enforcer", true, "after cleanup");
}

/// Change only the donor link in the retained entry, keeping the form it
/// claims to have copied. Both candidates are P0's battlefield permanents.
/// The original game must resume, and rejection must leave the save intact.
fn refuse_substituted_model(state: &GameState, other: ObjectId) {
    let _ = resume_copy_game(state);
    let generation = state.objects.get(other).zone_change_count;
    let mut save = serde_json::to_value(state).unwrap();
    let mut completed = 0;
    for row in save["engine"]["event_history"].as_array_mut().unwrap() {
        let Some(journal) = row
            .get_mut("MeddlingMageEntryV1")
            .and_then(|j| j.get_mut("journal"))
        else {
            continue;
        };
        for kind in ["NoncastCopyPrepared", "MetamorphCopied"] {
            if let Some(entry) = journal.get_mut(kind) {
                let copied = &mut entry["copy"]["copied"];
                assert_ne!(copied["source"], serde_json::json!(other));
                copied["source"] = serde_json::json!(other);
                copied["zone_change_count"] = serde_json::json!(generation);
                completed += usize::from(kind == "MetamorphCopied");
            }
        }
    }
    assert_eq!(completed, 1);
    let mut restored: GameState = serde_json::from_value(save).unwrap();
    let before = restored.state_hash();
    assert!(engine::step(&mut restored, Action::Pass).is_err());
    assert_eq!(restored.state_hash(), before);
}

#[test]
fn a_later_aegis_cannot_explain_an_earlier_copy_of_either_printing() {
    for printing in ["Boulderbranch Golem", "Myr Enforcer"] {
        let (mut state, host) = prototyped_golem();
        let model = put(&mut state, P0, printing, Zone::Battlefield);
        let copy = reanimated_metamorph_copying(&mut state, model);
        assert_form(&state, copy, printing, true, "at entry");
        refuse_substituted_model(&state, host);

        let donor = put(&mut state, P1, printing, Zone::Battlefield);
        let aegis = aegis_exiling(&mut state, donor);
        equip(&mut state, aegis, host);
        assert_form(&state, host, printing, true, "during the later copy");
        disenchant(&mut state, aegis);
        assert_prototyped_golem(&state, host, "after the later copy");
        refuse_substituted_model(&state, host);
    }
}

#[test]
fn an_aegis_with_a_golem_in_exile_needs_an_earlier_equip_target() {
    let (mut state, host) = prototyped_golem();
    let full = put(&mut state, P0, "Boulderbranch Golem", Zone::Battlefield);
    let donor = put(&mut state, P1, "Boulderbranch Golem", Zone::Battlefield);
    let aegis = aegis_exiling(&mut state, donor);
    let copy = reanimated_metamorph_copying(&mut state, full);
    assert_form(&state, copy, "Boulderbranch Golem", true, "at entry");
    equip(&mut state, aegis, host);
    disenchant(&mut state, aegis);
    assert_prototyped_golem(&state, host, "after the later equip");
    refuse_substituted_model(&state, host);
}

fn shock_host(state: &mut GameState, host: ObjectId) {
    let shock = put(state, P0, "Shock", Zone::Hand);
    pool(state, P0, &[ManaColor::R], 0);
    cast(state, shock, &[Target::Object(host)]);
    settled(state);
    assert_eq!(state.objects.get(host).damage, 2);
}

/// The exact target is right, but its recorded stack item belongs to
/// something other than equip. Only the later equip supplied that form.
fn refuse_late_equip_after_targeting(target: fn(&mut GameState, ObjectId)) {
    for printing in ["Boulderbranch Golem", "Myr Enforcer"] {
        let (mut state, host) = prototyped_golem();
        let model = put(&mut state, P0, printing, Zone::Battlefield);
        let donor = put(&mut state, P1, printing, Zone::Battlefield);
        let aegis = aegis_exiling(&mut state, donor);
        target(&mut state, host);
        let copy = reanimated_metamorph_copying(&mut state, model);
        assert_form(&state, copy, printing, true, "at entry");
        equip(&mut state, aegis, host);
        disenchant(&mut state, aegis);
        assert_prototyped_golem(&state, host, "after the late equip");
        refuse_substituted_model(&state, host);
    }
}

#[test]
fn a_spell_targeting_the_prototype_cannot_date_a_later_equip_before_entry() {
    refuse_late_equip_after_targeting(shock_host);
}

#[test]
fn minscs_reflexive_trigger_cannot_stand_in_for_equip() {
    refuse_late_equip_after_targeting(|state, host| {
        let minsc = put(state, P0, "Minsc & Boo, Timeless Heroes", Zone::Hand);
        pool(state, P0, &[ManaColor::R, ManaColor::G], 2);
        cast(state, minsc, &[]);
        settle_option(state, 1);
        let [boo] = named(state, P0, "Boo Token").try_into().unwrap();
        activate(state, minsc, 1, &[]);
        assert!(matches!(
            settle(state),
            Some(Decision::ChooseEffectTargets { .. })
        ));
        choose_target(state, Target::Object(boo));
        choose_target(state, Target::Object(host));
        settled(state);
        assert_eq!(state.objects.get(host).damage, 1);
    });
}

#[test]
fn a_storm_copy_retargeted_to_the_prototype_cannot_stand_in_for_equip() {
    refuse_late_equip_after_targeting(|state, host| {
        // The Golem and the Aegis were both cast this turn. Only the first
        // copy of Grapeshot gets a new target.
        let shot = put(state, P0, "Grapeshot", Zone::Hand);
        pool(state, P0, &[ManaColor::R], 1);
        cast(state, shot, &[Target::Player(P1)]);
        let mut copies = 0;
        settle_with(state, |_, decision| match decision {
            Decision::ChooseEffectTargets {
                source,
                legal_targets,
                can_finish: true,
                ..
            } if source == shot => {
                copies += 1;
                if copies == 1 {
                    assert!(legal_targets.contains(&Target::Object(host)));
                    Action::ChooseEffectTarget(Target::Object(host))
                } else {
                    Action::FinishEffectSelection
                }
            }
            other => panic!("unexpected choice: {other:?}"),
        });
        assert_eq!(copies, 2);
        assert_eq!(state.objects.get(host).damage, 1);
    });
}

#[test]
fn a_paid_fanatic_activation_cannot_stand_in_for_equip() {
    refuse_late_equip_after_targeting(|state, host| {
        let fanatic = put(state, P0, "Mogg Fanatic", Zone::Battlefield);
        activate(state, fanatic, 0, &[Target::Object(host)]);
        settled(state);
        assert_eq!(zone(state, fanatic), Zone::Graveyard);
        assert_eq!(state.objects.get(host).damage, 1);
    });
}

#[test]
fn an_expired_saheeli_copy_and_a_spell_cannot_stand_in_for_equip() {
    let (mut state, host) = prototyped_golem();
    let angler = put(&mut state, P0, "Gurmag Angler", Zone::Battlefield);
    let saheeli = cast_saheeli(&mut state);
    let donor = put(&mut state, P1, "Boulderbranch Golem", Zone::Battlefield);
    let aegis = aegis_exiling(&mut state, donor);
    // This target has a matching Saheeli application. The Golem's
    // printing is now in its copy history even though it never wore Aegis.
    copy_angler(&mut state, saheeli, host, angler);
    through_cleanup(&mut state);
    to_next_main(&mut state, P0);
    assert_prototyped_golem(&state, host, "after Saheeli");
    shock_host(&mut state, host);
    let model = put(&mut state, P0, "Boulderbranch Golem", Zone::Battlefield);
    let copy = reanimated_metamorph_copying(&mut state, model);
    assert_form(&state, copy, "Boulderbranch Golem", true, "at entry");
    assert_eq!(equipped_creature(&state, aegis), None);
    refuse_substituted_model(&state, host);
    disenchant(&mut state, aegis);
    refuse_substituted_model(&state, host);
}

#[test]
fn a_golem_taken_from_journey_to_nowhere_cannot_explain_an_aegis_copy() {
    let (mut state, host) = prototyped_golem();
    // Only the Golem belongs to P1, so it is Karn's sole choice.
    let enforcer = put(&mut state, P0, "Myr Enforcer", Zone::Battlefield);
    let aegis = aegis_exiling(&mut state, enforcer);
    let golem = put(&mut state, P1, "Boulderbranch Golem", Zone::Battlefield);
    let journey = put(&mut state, P0, "Journey to Nowhere", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::W], 1);
    cast(&mut state, journey, &[]);
    assert!(matches!(
        settle(&mut state),
        Some(Decision::ChooseTargets { .. })
    ));
    choose_target(&mut state, Target::Object(golem));
    settled(&mut state);
    assert_eq!(zone(&state, golem), Zone::Exile);
    let generation = state.objects.get(golem).zone_change_count;
    equip_aegis(&mut state, aegis, host, enforcer);
    let model = put(&mut state, P0, "Boulderbranch Golem", Zone::Battlefield);
    let copy = reanimated_metamorph_copying(&mut state, model);
    assert_form(&state, copy, "Boulderbranch Golem", true, "at entry");
    // Journey can also return the card normally. Its link has already
    // been removed when that move is recorded.
    let mut returned = state.clone();
    disenchant(&mut returned, journey);
    assert_eq!(zone(&returned, golem), Zone::Battlefield);
    disenchant(&mut returned, aegis);
    assert_prototyped_golem(&returned, host, "after both normal returns");
    refuse_substituted_model(&returned, host);

    // Moving the card before Journey leaves records which incarnation
    // left linked exile. The receipt survives the loss of both sources.
    karn_takes_the_card(&mut state, golem);
    disenchant(&mut state, journey);
    assert_eq!(zone(&state, golem), Zone::Hand);
    assert!(state.engine.event_history.iter().any(|entry| matches!(
        entry, event::CommittedEvent::LinkedExileDepartureV1 { exiled, .. }
            if exiled.object == golem && exiled.zone_change_count == generation
    )));
    disenchant(&mut state, aegis);
    assert_prototyped_golem(&state, host, "after both exiles ended");
    refuse_substituted_model(&state, host);
}

/// The two exile triggers go on the stack in the same window. The card
/// each returns belongs to that source, in either removal order.
#[test]
fn a_golem_returned_by_journey_after_show_and_tell_cannot_be_the_aegis_borrow() {
    for borrowed_golem in [false, true] {
        let (mut state, host) = prototyped_golem();
        let golem = put(&mut state, P1, "Boulderbranch Golem", Zone::Battlefield);
        let enforcer = put(&mut state, P0, "Myr Enforcer", Zone::Battlefield);
        let aegis = put(&mut state, P0, "Assimilation Aegis", Zone::Hand);
        let journey = put(&mut state, P1, "Journey to Nowhere", Zone::Hand);
        let show = put(&mut state, P0, "Show and Tell", Zone::Hand);
        pool(&mut state, P0, &[ManaColor::U], 2);
        cast(&mut state, show, &[]);
        let (borrowed, taken) = if borrowed_golem {
            (golem, enforcer)
        } else {
            (enforcer, golem)
        };
        settle_with(&mut state, |_, decision| match decision {
            Decision::ChooseEffectTargets { source, player, .. } if source == show => {
                Action::ChooseEffectTarget(Target::Object(if player == P0 {
                    aegis
                } else {
                    journey
                }))
            }
            Decision::ChooseTargets { spell, .. } if spell == aegis => {
                Action::ChooseTarget(Target::Object(borrowed))
            }
            Decision::ChooseTargets { spell, .. } if spell == journey => {
                Action::ChooseTarget(Target::Object(taken))
            }
            other => panic!("unexpected choice: {other:?}"),
        });
        assert_eq!(zone(&state, borrowed), Zone::Exile);
        assert_eq!(zone(&state, taken), Zone::Exile);
        equip(&mut state, aegis, host);
        let model = if borrowed_golem {
            host
        } else {
            put(&mut state, P0, "Boulderbranch Golem", Zone::Battlefield)
        };
        let copy = reanimated_metamorph_copying(&mut state, model);
        let check = |state: &GameState| {
            assert_eq!(zone(state, taken), Zone::Battlefield);
            assert_eq!(zone(state, borrowed), Zone::Battlefield);
            assert_prototyped_golem(state, host, "after both sources left");
            if borrowed_golem {
                assert_form(
                    &resume_copy_game(state),
                    copy,
                    "Boulderbranch Golem",
                    true,
                    "real borrow",
                );
            } else {
                refuse_substituted_model(state, host);
            }
        };
        let mut reversed = state.clone();
        disenchant(&mut reversed, aegis);
        assert_eq!(zone(&reversed, borrowed), Zone::Battlefield);
        assert_eq!(zone(&reversed, taken), Zone::Exile);
        disenchant(&mut reversed, journey);
        check(&reversed);

        disenchant(&mut state, journey);
        assert_eq!(zone(&state, taken), Zone::Battlefield);
        assert_eq!(zone(&state, borrowed), Zone::Exile);
        assert_eq!(equipped_creature(&state, aegis), Some(host));
        disenchant(&mut state, aegis);
        check(&state);
    }
}

#[test]
fn karn_cannot_take_the_card_from_a_departed_aegis() {
    let (mut state, host) = prototyped_golem();
    let golem = put(&mut state, P1, "Boulderbranch Golem", Zone::Battlefield);
    let enforcer = put(&mut state, P0, "Myr Enforcer", Zone::Battlefield);
    let aegis = put(&mut state, P0, "Assimilation Aegis", Zone::Hand);
    let solitude = put(&mut state, P1, "Solitude", Zone::Hand);
    let show = put(&mut state, P0, "Show and Tell", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::U], 2);
    cast(&mut state, show, &[]);
    settle_with(&mut state, |_, decision| match decision {
        Decision::ChooseEffectTargets { source, player, .. } if source == show => {
            Action::ChooseEffectTarget(Target::Object(if player == P0 { aegis } else { solitude }))
        }
        Decision::ChooseTargets { spell, .. } if spell == aegis => {
            Action::ChooseTarget(Target::Object(enforcer))
        }
        Decision::ChooseTargets { spell, .. } if spell == solitude => {
            Action::ChooseTarget(Target::Object(golem))
        }
        other => panic!("unexpected choice: {other:?}"),
    });
    assert_eq!(zone(&state, enforcer), Zone::Exile);
    assert_eq!(zone(&state, golem), Zone::Exile);
    equip(&mut state, aegis, host);
    let full = put(&mut state, P0, "Boulderbranch Golem", Zone::Battlefield);
    reanimated_metamorph_copying(&mut state, full);
    disenchant(&mut state, aegis);
    assert_eq!(zone(&state, enforcer), Zone::Battlefield);
    assert_eq!(zone(&state, golem), Zone::Exile);
    karn_takes_the_card(&mut state, golem);
    assert_prototyped_golem(&state, host, "after Karn");
    refuse_substituted_model(&state, host);
}

/// Containment Priest replaces the return with a new exile. Karn can
/// take that new incarnation even though the equipment has already left.
#[test]
fn an_aegis_return_replaced_by_containment_priest_preserves_the_borrow() {
    let (mut state, host) = prototyped_golem();
    let golem = put(&mut state, P1, "Boulderbranch Golem", Zone::Battlefield);
    let aegis = aegis_exiling(&mut state, golem);
    let first_exile = state.objects.get(golem).zone_change_count;
    equip(&mut state, aegis, host);
    let copy = reanimated_metamorph_copying(&mut state, host);
    let priest = put(&mut state, P0, "Containment Priest", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::W], 1);
    cast(&mut state, priest, &[]);
    settled(&mut state);
    disenchant(&mut state, aegis);
    assert_eq!(zone(&state, golem), Zone::Exile);
    assert_eq!(state.objects.get(golem).zone_change_count, first_exile + 1);
    karn_takes_the_card(&mut state, golem);
    assert_form(
        &resume_copy_game(&state),
        copy,
        "Boulderbranch Golem",
        true,
        "after Karn",
    );
}

#[test]
fn an_aegis_and_its_card_can_both_leave_and_return_after_the_borrow() {
    let (mut state, host) = prototyped_golem();
    let golem = put(&mut state, P1, "Boulderbranch Golem", Zone::Battlefield);
    let aegis = aegis_exiling(&mut state, golem);
    let first_exile = state.objects.get(golem).zone_change_count;
    equip(&mut state, aegis, host);
    let copy = reanimated_metamorph_copying(&mut state, host);
    through_cleanup(&mut state);
    let binding = put(&mut state, P1, "Leyline Binding", Zone::Hand);
    pool(&mut state, P1, &[ManaColor::W], 5);
    cast(&mut state, binding, &[]);
    settle_choosing(&mut state, aegis);
    assert_eq!(zone(&state, aegis), Zone::Exile);
    assert_eq!(zone(&state, golem), Zone::Battlefield);
    assert_prototyped_golem(&state, host, "after the first return");
    to_next_main(&mut state, P0);
    let spell = put(&mut state, P0, "Disenchant", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::W], 1);
    cast(&mut state, spell, &[Target::Object(binding)]);
    settle_choosing(&mut state, golem);
    assert_eq!(zone(&state, aegis), Zone::Battlefield);
    assert_eq!(zone(&state, golem), Zone::Exile);
    assert_eq!(state.objects.get(golem).zone_change_count, first_exile + 2);
    assert_form(
        &resume_copy_game(&state),
        copy,
        "Boulderbranch Golem",
        true,
        "after the second exile",
    );
}

#[test]
fn an_aegis_already_moved_off_the_prototype_cannot_supply_the_model() {
    let (mut state, host) = prototyped_golem();
    let donor = put(&mut state, P1, "Boulderbranch Golem", Zone::Battlefield);
    let other = put(&mut state, P0, "Llanowar Elves", Zone::Battlefield);
    let aegis = aegis_exiling(&mut state, donor);
    equip(&mut state, aegis, host);
    equip(&mut state, aegis, other);
    assert_prototyped_golem(&state, host, "before entry");
    let model = put(&mut state, P0, "Boulderbranch Golem", Zone::Battlefield);
    let copy = reanimated_metamorph_copying(&mut state, model);
    assert_form(&state, copy, "Boulderbranch Golem", true, "at entry");
    assert!(
        state.objects.get(aegis).v4.layer_timestamp.unwrap()
            < state.objects.get(copy).v4.layer_timestamp.unwrap()
    );
    refuse_substituted_model(&state, host);
    for target in [aegis, other, copy] {
        let phased = phase_artifact(&state, target);
        if target == other {
            assert_eq!(zone(&phased, aegis), Zone::Command);
        }
        refuse_substituted_model(&phased, host);
    }
}

#[test]
fn an_aegis_detached_by_saheeli_before_entry_cannot_supply_either_model() {
    for (printing, form) in [
        ("Boulderbranch Golem", "Llanowar Elves"),
        ("Myr Enforcer", "Sol Ring"),
    ] {
        let (mut state, host) = prototyped_golem();
        let donor = put(&mut state, P1, printing, Zone::Battlefield);
        let aegis = aegis_exiling(&mut state, donor);
        equip(&mut state, aegis, host);
        assert_form(&state, host, printing, true, "before Saheeli");
        let saheeli = cast_saheeli(&mut state);
        let other = put(&mut state, P0, form, Zone::Battlefield);
        saheeli_copies(&mut state, saheeli, aegis, other);
        assert_eq!(equipped_creature(&state, aegis), None);
        assert_prototyped_golem(&state, host, "detached before entry");
        let model = put(&mut state, P0, printing, Zone::Battlefield);
        let copy = reanimated_metamorph_copying(&mut state, model);
        assert_form(&state, copy, printing, true, "the real model");
        refuse_substituted_model(&state, host);
        through_cleanup(&mut state);
        to_next_main(&mut state, P0);
        assert_eq!(equipped_creature(&state, aegis), None);
        refuse_substituted_model(&state, host);
        disenchant(&mut state, aegis);
        refuse_substituted_model(&state, host);
    }
}

#[test]
fn an_earlier_detachment_still_requires_a_new_equip_before_entry() {
    for printing in ["Boulderbranch Golem", "Myr Enforcer"] {
        let (mut state, host) = prototyped_golem();
        let donor = put(&mut state, P1, printing, Zone::Battlefield);
        let aegis = aegis_exiling(&mut state, donor);
        equip(&mut state, aegis, host);
        let first = cast_saheeli(&mut state);
        let elves = put(&mut state, P0, "Llanowar Elves", Zone::Battlefield);
        saheeli_copies(&mut state, first, aegis, elves);
        let model = put(&mut state, P0, printing, Zone::Battlefield);
        let check = |mut detached: GameState| {
            assert_eq!(equipped_creature(&detached, aegis), None);
            assert_prototyped_golem(&detached, host, "after detachment");
            reanimated_metamorph_copying(&mut detached, model);
            refuse_substituted_model(&detached, host);
            disenchant(&mut detached, aegis);
            refuse_substituted_model(&detached, host);
        };
        // A second -2 makes the artifact Equipment again without attaching it.
        let mut same_turn = state.clone();
        let second = cast_second_saheeli(&mut same_turn, first);
        let greaves = put(&mut same_turn, P0, "Lightning Greaves", Zone::Battlefield);
        saheeli_copies(&mut same_turn, second, aegis, greaves);
        check(same_turn.clone());

        // Equipping as Lightning Greaves gives shroud, but it cannot
        // start an Aegis copy. The attachment alone proves no borrow.
        activate(&mut same_turn, aegis, 0, &[Target::Object(host)]);
        settled(&mut same_turn);
        assert_eq!(equipped_creature(&same_turn, aegis), Some(host));
        assert_prototyped_golem(&same_turn, host, "wearing the Greaves");
        reanimated_metamorph_copying(&mut same_turn, model);
        refuse_substituted_model(&same_turn, host);
        disenchant(&mut same_turn, aegis);
        refuse_substituted_model(&same_turn, host);

        // Letting the first effect expire also leaves the Aegis unattached.
        through_cleanup(&mut state);
        to_next_main(&mut state, P0);
        check(state.clone());

        equip(&mut state, aegis, host);
        let copy = reanimated_metamorph_copying(&mut state, host);
        disenchant(&mut state, aegis);
        assert_form(
            &resume_copy_game(&state),
            copy,
            printing,
            true,
            "after re-equipping",
        );
    }
}

#[test]
fn an_aegis_that_stayed_attached_as_an_aura_can_still_supply_the_model() {
    let (mut state, host) = prototyped_golem();
    let golem = put(&mut state, P1, "Boulderbranch Golem", Zone::Battlefield);
    let aegis = aegis_exiling(&mut state, golem);
    equip(&mut state, aegis, host);
    let other = put(&mut state, P0, "Llanowar Elves", Zone::Battlefield);
    let theirs = put(&mut state, P1, "Llanowar Elves", Zone::Battlefield);
    let aura = put(&mut state, P0, "Sheltered by Ghosts", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::W], 1);
    cast(&mut state, aura, &[Target::Object(other)]);
    settle_choosing(&mut state, theirs);
    assert_eq!(equipped_creature(&state, aura), Some(other));
    let lattice = put(&mut state, P0, "Mycosynth Lattice", Zone::Hand);
    pool(&mut state, P0, &[], 6);
    cast(&mut state, lattice, &[]);
    settled(&mut state);
    let saheeli = cast_saheeli(&mut state);
    saheeli_copies(&mut state, saheeli, aegis, aura);
    assert_eq!(state.objects.get(aegis).card_def, id("Sheltered by Ghosts"));
    assert_eq!(equipped_creature(&state, aegis), Some(host));
    through_cleanup(&mut state);
    to_next_main(&mut state, P0);
    disenchant(&mut state, lattice);
    assert_eq!(equipped_creature(&state, aegis), Some(host));
    let copy = reanimated_metamorph_copying(&mut state, host);
    disenchant(&mut state, aegis);
    assert_form(
        &resume_copy_game(&state),
        copy,
        "Boulderbranch Golem",
        true,
        "after the Aura",
    );
}

#[test]
fn saheeli_can_leave_the_aegis_attached_or_change_it_after_the_borrow() {
    // Lion Sash is a creature in print but ceases to be one while attached.
    for form in ["Lion Sash", "Lightning Greaves", "Llanowar Elves"] {
        let (mut state, host) = prototyped_golem();
        let donor = put(&mut state, P1, "Boulderbranch Golem", Zone::Battlefield);
        let aegis = aegis_exiling(&mut state, donor);
        equip(&mut state, aegis, host);
        let saheeli = cast_saheeli(&mut state);
        let other = put(&mut state, P0, form, Zone::Battlefield);
        let copy = if form == "Llanowar Elves" {
            let copy = reanimated_metamorph_copying(&mut state, host);
            saheeli_copies(&mut state, saheeli, aegis, other);
            assert_eq!(equipped_creature(&state, aegis), None);
            copy
        } else {
            saheeli_copies(&mut state, saheeli, aegis, other);
            assert_eq!(equipped_creature(&state, aegis), Some(host));
            reanimated_metamorph_copying(&mut state, host)
        };
        disenchant(&mut state, aegis);
        assert_prototyped_golem(&state, host, form);
        let restored = resume_copy_game(&state);
        assert_form(&restored, copy, "Boulderbranch Golem", true, form);
    }
}

/// The Woodland ability targets a card in the graveyard. Its resolution
/// can restore the Aegis form before equip without another Saheeli -2.
#[test]
fn a_woodland_copy_of_the_aegis_can_start_a_real_borrow() {
    let (mut state, host) = prototyped_golem();
    let golem = put(&mut state, P1, "Boulderbranch Golem", Zone::Battlefield);
    let aegis = aegis_exiling(&mut state, golem);
    let woodland = put(&mut state, P0, "Shifting Woodland", Zone::Battlefield);
    let grave = put(&mut state, P0, "Assimilation Aegis", Zone::Graveyard);
    for card in ["Lightning Bolt", "Island", "Llanowar Elves"] {
        put(&mut state, P0, card, Zone::Graveyard);
    }
    let lattice = put(&mut state, P0, "Mycosynth Lattice", Zone::Hand);
    pool(&mut state, P0, &[], 6);
    cast(&mut state, lattice, &[]);
    settled(&mut state);
    let saheeli = cast_saheeli(&mut state);
    saheeli_copies(&mut state, saheeli, aegis, woodland);
    disenchant(&mut state, lattice);
    pool(&mut state, P0, &[ManaColor::G; 2], 2);
    activate(&mut state, aegis, 0, &[Target::Object(grave)]);
    settled(&mut state);
    assert_eq!(state.objects.get(aegis).card_def, id("Assimilation Aegis"));
    equip(&mut state, aegis, host);
    assert_form(&state, host, "Boulderbranch Golem", true, "after equip");
    let copy = reanimated_metamorph_copying(&mut state, host);
    disenchant(&mut state, aegis);
    assert_prototyped_golem(&state, host, "after the Aegis left");
    assert_form(
        &resume_copy_game(&state),
        copy,
        "Boulderbranch Golem",
        true,
        "after reload",
    );
}

/// A Woodland form with no Aegis to copy cannot turn Ballista's aim
/// into an equip, even though the host has shown both Golem forms.
#[test]
fn a_woodland_with_no_aegis_in_the_graveyard_cannot_supply_an_equip() {
    let (mut state, host, full) = earlier_full_golem();
    through_cleanup(&mut state);
    to_next_main(&mut state, P0);
    let ballista = cast_ballista_for_two(&mut state);
    let golem = put(&mut state, P1, "Boulderbranch Golem", Zone::Battlefield);
    let aegis = aegis_exiling(&mut state, golem);
    let woodland = put(&mut state, P0, "Shifting Woodland", Zone::Battlefield);
    let lattice = put(&mut state, P0, "Mycosynth Lattice", Zone::Hand);
    pool(&mut state, P0, &[], 6);
    cast(&mut state, lattice, &[]);
    settled(&mut state);
    let saheeli = named(&state, P0, "Saheeli, Sublime Artificer")[0];
    saheeli_copies(&mut state, saheeli, aegis, woodland);
    disenchant(&mut state, lattice);
    activate(&mut state, ballista, 1, &[Target::Object(host)]);
    settled(&mut state);
    assert_eq!(state.objects.get(host).damage, 1);
    assert_prototyped_golem(&state, host, "after the shot");
    reanimated_metamorph_copying(&mut state, full);
    disenchant(&mut state, aegis);
    refuse_substituted_model(&state, host);
}

/// A real borrow survives a later aim at the Golem while the Aegis
/// shows another Equipment. Only the earlier aim can be its equip.
#[test]
fn ballista_targeting_the_host_after_aegis_became_lion_sash_preserves_the_borrow() {
    let (mut state, host) = prototyped_golem();
    let ballista = cast_ballista_for_two(&mut state);
    let golem = put(&mut state, P1, "Boulderbranch Golem", Zone::Battlefield);
    let aegis = aegis_exiling(&mut state, golem);
    equip(&mut state, aegis, host);
    let saheeli = cast_saheeli(&mut state);
    let sash = put(&mut state, P0, "Lion Sash", Zone::Battlefield);
    saheeli_copies(&mut state, saheeli, aegis, sash);
    assert_eq!(equipped_creature(&state, aegis), Some(host));
    activate(&mut state, ballista, 1, &[Target::Object(host)]);
    settled(&mut state);
    assert_eq!(state.objects.get(host).damage, 1);
    assert_form(&state, host, "Boulderbranch Golem", true, "after the shot");
    let copy = reanimated_metamorph_copying(&mut state, host);
    disenchant(&mut state, aegis);
    assert_prototyped_golem(&state, host, "after the Sash left");
    assert_form(
        &resume_copy_game(&state),
        copy,
        "Boulderbranch Golem",
        true,
        "after reload",
    );
}

#[test]
fn an_earlier_spell_does_not_obscure_the_actual_equip() {
    let (mut state, host) = prototyped_golem();
    let donor = put(&mut state, P1, "Myr Enforcer", Zone::Battlefield);
    let aegis = aegis_exiling(&mut state, donor);
    shock_host(&mut state, host);
    equip_aegis(&mut state, aegis, host, donor);
    let copy = reanimated_metamorph_copying(&mut state, host);
    disenchant(&mut state, aegis);
    assert_prototyped_golem(&state, host, "after the Aegis left");
    assert_form(
        &resume_copy_game(&state),
        copy,
        "Myr Enforcer",
        true,
        "after reload",
    );
}

#[test]
fn reanimated_metamorph_copies_an_uncovered_prototype_only_from_the_prototyped_golem() {
    let (mut state, host) = prototyped_golem();
    let full = put(&mut state, P0, "Boulderbranch Golem", Zone::Battlefield);
    let copy = reanimated_metamorph_copying(&mut state, host);
    assert_prototyped_golem(&state, copy, "at entry");
    refuse_substituted_model(&state, full);
}

/// The first Aegis has already returned the borrowed creature. Later
/// changes to that card must not change Phyrexian Metamorph's model.
fn returned_aegis_card(printing: &str) -> (GameState, ObjectId, ObjectId, ObjectId) {
    let (mut state, host) = prototyped_golem();
    let card = put(&mut state, P0, printing, Zone::Battlefield);
    let aegis = aegis_exiling(&mut state, card);
    equip(&mut state, aegis, host);
    let copy = reanimated_metamorph_copying(&mut state, host);
    assert_form(&state, copy, printing, true, "at entry");
    disenchant(&mut state, aegis);
    assert_prototyped_golem(&state, host, "after the first Aegis left");
    assert_form(&state, card, printing, true, "returned from exile");
    (state, host, card, copy)
}

#[test]
fn the_returned_card_can_wear_saheeli_and_a_second_aegis_in_either_order() {
    for printing in ["Boulderbranch Golem", "Myr Enforcer"] {
        for newer in [Newer::Saheeli, Newer::Aegis] {
            let (state, host, card, copy) = returned_aegis_card(printing);
            let TwoCopies { state, who, .. } = two_copies((state, card), newer);
            let restored = resume_copy_game(&state);
            assert_eq!(identity(&restored, card), who);
            assert_eq!(stored_form(&restored, card), stored_form(&state, card));
            assert_prototyped_golem(&restored, host, "after reload");
            assert_form(&restored, copy, printing, true, "after reload");
        }
    }
}

#[test]
fn the_returned_card_can_keep_curies_copy_beneath_saheelis() {
    let (mut state, host, card, copy) = returned_aegis_card("Myr Enforcer");
    let curie = put(&mut state, P1, CURIE, Zone::Battlefield);
    let aegis = aegis_exiling(&mut state, curie);
    equip(&mut state, aegis, card);
    let strix = put(&mut state, P0, "Baleful Strix", Zone::Battlefield);
    activate_curie_ability_exiling(&mut state, card, strix);
    settled(&mut state);
    assert_form(&state, card, "Baleful Strix", true, "over the second Aegis");
    let _ = resume_copy_game(&state);
    disenchant(&mut state, aegis);
    let angler = put(&mut state, P0, "Gurmag Angler", Zone::Battlefield);
    let saheeli = cast_saheeli(&mut state);
    copy_angler(&mut state, saheeli, card, angler);
    let restored = resume_copy_game(&state);
    assert_form(&restored, card, "Gurmag Angler", true, "after reload");
    assert_prototyped_golem(&restored, host, "after reload");
    assert_form(&restored, copy, "Myr Enforcer", true, "after reload");
}

#[test]
fn a_returned_enforcer_that_only_later_copies_a_golem_cannot_supply_that_golem() {
    let (mut state, host) = prototyped_golem();
    let card = put(&mut state, P0, "Myr Enforcer", Zone::Battlefield);
    let aegis = aegis_exiling(&mut state, card);
    equip_aegis(&mut state, aegis, host, card);
    let full = put(&mut state, P0, "Boulderbranch Golem", Zone::Battlefield);
    let copy = reanimated_metamorph_copying(&mut state, full);
    disenchant(&mut state, aegis);
    assert_prototyped_golem(&state, host, "after the first Aegis left");
    let saheeli = cast_saheeli(&mut state);
    saheeli_copies(&mut state, saheeli, card, full);
    assert_form(
        &state,
        card,
        "Boulderbranch Golem",
        true,
        "only after entry",
    );
    let strix = put(&mut state, P1, "Baleful Strix", Zone::Battlefield);
    let second = aegis_exiling(&mut state, strix);
    equip(&mut state, second, card);
    assert_form(&state, card, "Baleful Strix", true, "under both copies");
    assert_form(
        &state,
        copy,
        "Boulderbranch Golem",
        true,
        "Metamorph's model",
    );
    refuse_substituted_model(&state, host);
}

/// P1 takes their only exiled artifact with Karn and passes back to P0.
fn karn_takes_the_card(state: &mut GameState, card: ObjectId) {
    through_cleanup(state);
    let karn = put(state, P1, "Karn, the Great Creator", Zone::Hand);
    pool(state, P1, &[], 4);
    cast(state, karn, &[]);
    settled(state);
    activate(state, karn, 1, &[]);
    let prompt = settle(state);
    assert!(
        matches!(&prompt, Some(Decision::ChooseEffectTargets { player: P1, legal_targets, .. })
            if legal_targets == &[Target::Object(card)]),
        "{prompt:?}"
    );
    act(state, Action::ChooseEffectTarget(Target::Object(card)));
    settle_with(state, |_, choice| match choice {
        Decision::ChooseEffectTargets {
            can_finish: true, ..
        } => Action::FinishEffectSelection,
        other => panic!("unexpected choice: {other:?}"),
    });
    assert_eq!(loyalty(state, karn), Some(3));
    assert_eq!(zone(state, card), Zone::Hand);
    assert!(state.players[P1.index()].hand.contains(&card));

    to_next_main(state, P0);
}

/// Shock supplies a target after Karn took the card. Two damage lets
/// even the original 3/3 live when the Aegis leaves.
fn karn_takes_the_card_then_shock_targets_the_host(
    state: &mut GameState,
    card: ObjectId,
    host: ObjectId,
) {
    karn_takes_the_card(state, card);
    shock_host(state, host);
}

#[test]
fn metamorph_keeps_the_borrowed_form_when_karn_took_the_card_before_entry() {
    for printing in ["Boulderbranch Golem", "Myr Enforcer"] {
        let (mut state, host) = prototyped_golem();
        let who = identity(&state, host);
        let card = put(&mut state, P1, printing, Zone::Battlefield);
        let aegis = aegis_exiling(&mut state, card);
        equip(&mut state, aegis, host);
        karn_takes_the_card_then_shock_targets_the_host(&mut state, card, host);
        assert_eq!(equipped_creature(&state, aegis), Some(host));
        assert_form(&state, host, printing, true, "after Karn took the card");

        let copy = reanimated_metamorph_copying(&mut state, host);
        assert_form(&state, copy, printing, true, "at entry");
        disenchant(&mut state, aegis);
        assert_eq!(identity(&state, host), who);
        assert_eq!(zone(&state, card), Zone::Hand);
        assert_prototyped_golem(&state, host, "after the Aegis left");
        let restored = resume_copy_game(&state);
        assert_prototyped_golem(&restored, host, "after reload");
        assert_form(&restored, copy, printing, true, "after reload");
    }
}

/// Both forms are in the host's history. Saheeli targeted it before
/// the exile and Shock targeted it afterward. Neither happened while
/// the card could supply the Aegis's copy.
#[test]
fn targets_straddling_karns_exile_choice_cannot_explain_an_aegis_copy() {
    for printing in ["Boulderbranch Golem", "Myr Enforcer"] {
        let (mut state, host) = prototyped_golem();
        let model = put(&mut state, P0, printing, Zone::Battlefield);
        let saheeli = cast_saheeli(&mut state);
        saheeli_copies(&mut state, saheeli, host, model);
        assert_form(&state, host, printing, true, "during Saheeli's copy");
        let card = put(&mut state, P1, printing, Zone::Battlefield);
        let aegis = aegis_exiling(&mut state, card);
        karn_takes_the_card_then_shock_targets_the_host(&mut state, card, host);
        assert_eq!(equipped_creature(&state, aegis), None);
        assert_prototyped_golem(&state, host, "Saheeli's copy has ended");
        let copy = reanimated_metamorph_copying(&mut state, model);
        assert_form(&state, copy, printing, true, "at entry");
        refuse_substituted_model(&state, host);
    }
}

/// The only card the Aegis took was an Elf. Another effect took the
/// full-size Golem. Karn subsequently removes that card from exile.
fn unrelated_golem_exile(
    exile: impl FnOnce(&mut GameState, ObjectId),
) -> (GameState, ObjectId, ObjectId) {
    let (mut state, host) = prototyped_golem();
    let elf = put(&mut state, P1, "Llanowar Elves", Zone::Battlefield);
    let aegis = aegis_exiling(&mut state, elf);
    let golem = put(&mut state, P1, "Boulderbranch Golem", Zone::Battlefield);
    exile(&mut state, golem);
    finish_unrelated_exile(state, host, elf, aegis, golem)
}

fn finish_unrelated_exile(
    mut state: GameState,
    host: ObjectId,
    elf: ObjectId,
    aegis: ObjectId,
    golem: ObjectId,
) -> (GameState, ObjectId, ObjectId) {
    assert_eq!(zone(&state, golem), Zone::Exile);
    equip(&mut state, aegis, host);
    assert_form(
        &state,
        host,
        "Llanowar Elves",
        false,
        "the only linked card",
    );
    let full = put(&mut state, P0, "Boulderbranch Golem", Zone::Battlefield);
    let copy = reanimated_metamorph_copying(&mut state, full);
    let other = put(&mut state, P0, "Myr Enforcer", Zone::Battlefield);
    equip(&mut state, aegis, other);
    assert_prototyped_golem(&state, host, "after moving the Aegis");
    karn_takes_the_card_then_shock_targets_the_host(&mut state, golem, host);
    assert_eq!(equipped_creature(&state, aegis), Some(other));
    assert_eq!(zone(&state, elf), Zone::Exile);
    assert_form(&state, copy, "Boulderbranch Golem", true, "after Karn");
    (state, host, aegis)
}

#[test]
fn a_surviving_aegis_cannot_claim_the_card_exiled_by_solitude_after_karn_takes_it() {
    let (mut state, host, aegis) = unrelated_golem_exile(|state, card| {
        let solitude = put(state, P0, "Solitude", Zone::Hand);
        pool(state, P0, &[ManaColor::W; 2], 3);
        cast(state, solitude, &[]);
        settle_with(state, |_, decision| match decision {
            Decision::ChooseCastMode { .. } => Action::ChooseCastMode(engine::CastMode::Normal),
            Decision::ChooseTargets { .. } => Action::ChooseTarget(Target::Object(card)),
            other => panic!("unexpected choice: {other:?}"),
        });
        assert_eq!(zone(state, solitude), Zone::Battlefield);
    });
    refuse_substituted_model(&state, host);
    disenchant(&mut state, aegis);
    refuse_substituted_model(&state, host);
}

/// The Aegis returns during payment. A spell below the trigger can
/// leave before the exile if it is countered in response to the trigger.
#[test]
fn an_aegis_returned_by_bargaining_away_binding_can_lend_the_golem() {
    borrow_during_bargain(None, false);
}

#[test]
fn countering_beseech_below_the_aegis_trigger_preserves_the_borrow() {
    borrow_during_bargain(None, true);
}

#[test]
fn countering_etalis_second_spell_below_the_aegis_trigger_preserves_the_borrow() {
    for second in ["Llanowar Elves", "Shock"] {
        borrow_during_bargain(Some(second), true);
    }
}

fn borrow_during_bargain(second: Option<&str>, countered: bool) {
    let (mut state, host) = prototyped_golem();
    let aegis = put(&mut state, P0, "Assimilation Aegis", Zone::Battlefield);
    through_cleanup(&mut state);
    let binding = put(&mut state, P1, "Leyline Binding", Zone::Hand);
    pool(&mut state, P1, &[ManaColor::W], 5);
    cast(&mut state, binding, &[]);
    settle_choosing(&mut state, aegis);
    assert_eq!(zone(&state, aegis), Zone::Exile);
    let donor = put(&mut state, P1, "Boulderbranch Golem", Zone::Battlefield);
    let before = state.engine.event_history.len();
    let (beseech, child) = if let Some(name) = second {
        let beseech = put(&mut state, P1, "Beseech the Mirror", Zone::Library);
        let other = put(&mut state, P0, name, Zone::Library);
        let etali = put(&mut state, P1, "Etali, Primal Conqueror", Zone::Hand);
        pool(&mut state, P1, &[ManaColor::R; 2], 5);
        cast(&mut state, etali, &[]);
        (beseech, Some((etali, other)))
    } else {
        let beseech = put(&mut state, P1, "Beseech the Mirror", Zone::Hand);
        pool(&mut state, P1, &[ManaColor::B; 3], 1);
        cast(&mut state, beseech, &[]);
        (beseech, None)
    };
    loop {
        let decision = settle(&mut state).expect("the returned Aegis must target");
        let action = match decision {
            Decision::ChooseEffectTargets {
                source,
                legal_targets,
                ..
            } if child.is_some_and(|(etali, _)| source == etali) => {
                let card = if zone(&state, beseech) == Zone::Exile {
                    beseech
                } else {
                    child.unwrap().1
                };
                assert!(legal_targets.contains(&Target::Object(card)));
                Action::ChooseEffectTarget(Target::Object(card))
            }
            Decision::ChooseEffectOption { source, .. }
                if source == beseech && zone(&state, binding) == Zone::Battlefield =>
            {
                Action::ChooseEffectOption(1)
            }
            Decision::ChooseCostTargets { candidates, .. } if candidates.contains(&binding) => {
                Action::ChooseCostTarget(binding)
            }
            Decision::ChooseTargets { spell, .. } if spell == aegis => {
                choose_target(&mut state, Target::Object(donor));
                break;
            }
            Decision::ChooseTargets { spell, .. }
                if child.is_some_and(|(_, other)| spell == other) =>
            {
                Action::ChooseTarget(Target::Object(donor))
            }
            other => first_answer(other),
        };
        act(&mut state, action);
    }
    let _ = priority(&mut state);
    let below = child.map_or(beseech, |(_, other)| other);
    assert_eq!(state.stack.first().unwrap().source, beseech);
    assert_eq!(state.stack[state.stack.len() - 2].source, below);
    let trigger = state.stack.last().unwrap();
    assert_eq!(trigger.source, aegis);
    let trigger_id = trigger.v4.stack_item_id;
    if countered {
        if state.priority_player == P1 {
            act(&mut state, Action::Pass);
        }
        let counter = put(&mut state, P0, "Counterspell", Zone::Hand);
        pool(&mut state, P0, &[ManaColor::U; 2], 0);
        cast(&mut state, counter, &[Target::Object(below)]);
        pass_until(&mut state, |s| zone(s, below) == Zone::Graveyard);
        assert_eq!(zone(&state, donor), Zone::Battlefield);
        assert_eq!(state.stack.last().unwrap().v4.stack_item_id, trigger_id);
    }
    settle_first(&mut state);
    assert_eq!(zone(&state, binding), Zone::Graveyard);
    assert_eq!(zone(&state, donor), Zone::Exile);
    let mut later = state.engine.event_history.iter().skip(before);
    assert!(
        later.any(|event| matches!(event, event::CommittedEvent::ZoneChange {
        object, from: Zone::Exile, to: Zone::Battlefield, ..
    } if *object == aegis))
    );
    assert!(later.any(
        |event| matches!(event, event::CommittedEvent::PublishedCastIdentityV1 {
        receipt
    } if receipt.spell == beseech)
    ));
    if child.is_some() {
        assert!(later.any(
            |event| matches!(event, event::CommittedEvent::PublishedCastIdentityV1 {
            receipt
        } if receipt.spell == below)
        ));
    }
    assert!(
        later.any(|event| matches!(event, event::CommittedEvent::Targeted {
        target, targeting_stack_item, ..
    } if *target == donor && *targeting_stack_item == trigger_id))
    );
    let left_stack = |event: &event::CommittedEvent| {
        matches!(event,
        event::CommittedEvent::ZoneChange { object, from: Zone::Stack, .. } if *object == below)
    };
    if countered {
        assert!(later.any(left_stack));
    }
    assert!(
        later.any(|event| matches!(event, event::CommittedEvent::ZoneChange {
        object, to: Zone::Exile, ..
    } if *object == donor))
    );
    if !countered {
        assert!(later.any(left_stack));
    }
    to_next_main(&mut state, P0);
    equip(&mut state, aegis, host);
    let copy = reanimated_metamorph_copying(&mut state, host);
    disenchant(&mut state, aegis);
    assert_prototyped_golem(&state, host, "after the Aegis left");
    assert_form(
        &resume_copy_game(&state),
        copy,
        "Boulderbranch Golem",
        true,
        "after reload",
    );
}

fn cast_ballista_for_two(state: &mut GameState) -> ObjectId {
    let ballista = put(state, P0, "Walking Ballista", Zone::Hand);
    pool(state, P0, &[], 4);
    cast(state, ballista, &[]);
    settle_option(state, 2);
    assert_eq!(state.objects.get(ballista).counters.plus1_plus1, 2);
    ballista
}

/// Stoneforge puts the Aegis onto the battlefield without a cast.
fn stoneforge_exiles_elf(state: &mut GameState, elf: ObjectId) -> ObjectId {
    let mystic = put(state, P0, "Stoneforge Mystic", Zone::Battlefield);
    let aegis = put(state, P0, "Assimilation Aegis", Zone::Hand);
    pool(state, P0, &[ManaColor::W], 1);
    activate(state, mystic, 0, &[]);
    settle_with(state, |_, decision| match decision {
        Decision::ChooseEffectTargets { source, .. } if source == mystic => {
            Action::ChooseEffectTarget(Target::Object(aegis))
        }
        Decision::ChooseTargets { spell, .. } if spell == aegis => {
            Action::ChooseTarget(Target::Object(elf))
        }
        other => first_answer(other),
    });
    assert_eq!(zone(state, elf), Zone::Exile);
    aegis
}

/// Aegis and Solitude each exile one creature. Solitude was already
/// a spell below Stoneforge, so its entry cannot precede Aegis's choice.
#[test]
fn solitude_resolving_below_stoneforge_cannot_supply_the_aegis_exile() {
    let (mut state, host) = prototyped_golem();
    let mystic = put(&mut state, P0, "Stoneforge Mystic", Zone::Battlefield);
    let elf = put(&mut state, P1, "Llanowar Elves", Zone::Battlefield);
    let golem = put(&mut state, P1, "Boulderbranch Golem", Zone::Battlefield);
    let aegis = put(&mut state, P0, "Assimilation Aegis", Zone::Hand);
    let solitude = put(&mut state, P0, "Solitude", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::W; 2], 3);
    cast(&mut state, solitude, &[]);
    if let Decision::ChooseCastMode { .. } = next(&mut state) {
        act(&mut state, Action::ChooseCastMode(engine::CastMode::Normal));
    }
    pool(&mut state, P0, &[ManaColor::W], 1);
    activate(&mut state, mystic, 0, &[]);
    let _ = priority(&mut state);
    assert_eq!(state.stack[0].source, solitude);
    assert_eq!(state.stack[1].source, mystic);

    for borrowed in [golem, elf] {
        let mut game = state.clone();
        let other = if borrowed == golem { elf } else { golem };
        settle_with(&mut game, |s, decision| match decision {
            Decision::ChooseEffectTargets { source, .. } if source == mystic => {
                Action::ChooseEffectTarget(Target::Object(aegis))
            }
            Decision::ChooseTargets { spell, .. } if spell == aegis => {
                assert_eq!(zone(s, solitude), Zone::Stack);
                Action::ChooseTarget(Target::Object(borrowed))
            }
            Decision::ChooseTargets { spell, .. } if spell == solitude => {
                assert_eq!(zone(s, borrowed), Zone::Exile);
                Action::ChooseTarget(Target::Object(other))
            }
            other => first_answer(other),
        });
        assert_eq!(zone(&game, solitude), Zone::Battlefield);
        assert_eq!(zone(&game, other), Zone::Exile);
        if borrowed == golem {
            equip(&mut game, aegis, host);
            let copy = reanimated_metamorph_copying(&mut game, host);
            disenchant(&mut game, aegis);
            assert_eq!(zone(&game, golem), Zone::Battlefield);
            assert_form(
                &resume_copy_game(&game),
                copy,
                "Boulderbranch Golem",
                true,
                "after reload",
            );
        } else {
            let (mut game, host, aegis) = finish_unrelated_exile(game, host, elf, aegis, golem);
            disenchant(&mut game, aegis);
            assert_eq!(zone(&game, elf), Zone::Battlefield);
            refuse_substituted_model(&game, host);
        }
    }
}

/// Give the prototype a genuine earlier copy history, then let that
/// effect end before the Aegis enters.
fn earlier_full_golem() -> (GameState, ObjectId, ObjectId) {
    let (mut state, host) = prototyped_golem();
    let full = put(&mut state, P0, "Boulderbranch Golem", Zone::Battlefield);
    let saheeli = cast_saheeli(&mut state);
    saheeli_copies(&mut state, saheeli, host, full);
    assert_form(
        &state,
        host,
        "Boulderbranch Golem",
        true,
        "during the first turn",
    );
    (state, host, full)
}

fn decline_aegis(state: &mut GameState, aegis: ObjectId) {
    loop {
        let decision = settle(state).expect("Aegis must offer a target");
        if matches!(decision, Decision::ChooseTargets { spell, can_finish: true, .. } if spell == aegis)
        {
            act(state, Action::FinishEffectSelection);
            return;
        }
        act(state, first_answer(decision));
    }
}

/// Only Swords exiled the Golem. Ballista targets it above that spell.
/// After Karn takes the card, neither the link nor the exile is live.
fn refuse_swords_after_declining_aegis(
    mut state: GameState,
    host: ObjectId,
    full: ObjectId,
    aegis: ObjectId,
    ballista: ObjectId,
    golem: ObjectId,
) {
    assert_eq!(zone(&state, aegis), Zone::Battlefield);
    assert_eq!(zone(&state, golem), Zone::Battlefield);
    let swords = put(&mut state, P0, "Swords to Plowshares", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::W], 0);
    cast(&mut state, swords, &[Target::Object(golem)]);
    activate(&mut state, ballista, 1, &[Target::Object(golem)]);
    let _ = priority(&mut state);
    assert!(state.stack.iter().any(|row| row.source == swords));
    assert_eq!(state.stack.last().unwrap().source, ballista);
    pass_until(&mut state, |s| zone(s, swords) == Zone::Graveyard);
    assert_eq!(state.objects.get(ballista).counters.plus1_plus1, 1);
    assert_eq!(zone(&state, golem), Zone::Exile);
    settle_first(&mut state);
    equip(&mut state, aegis, host);
    assert_prototyped_golem(&state, host, "the Aegis exiled nothing");
    let copy = reanimated_metamorph_copying(&mut state, full);
    karn_takes_the_card(&mut state, golem);
    disenchant(&mut state, aegis);
    assert_form(&state, copy, "Boulderbranch Golem", true, "after Karn");
    refuse_substituted_model(&state, host);
}

#[test]
fn a_shock_still_below_swords_cannot_delay_the_aegis_target() {
    let (mut state, host, full) = earlier_full_golem();
    through_cleanup(&mut state);
    to_next_main(&mut state, P0);
    let ballista = cast_ballista_for_two(&mut state);
    let golem = put(&mut state, P1, "Boulderbranch Golem", Zone::Battlefield);
    let mystic = put(&mut state, P0, "Stoneforge Mystic", Zone::Battlefield);
    let aegis = put(&mut state, P0, "Assimilation Aegis", Zone::Hand);
    let shock = put(&mut state, P0, "Shock", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::R], 0);
    cast(&mut state, shock, &[Target::Player(P1)]);
    pass_until(&mut state, |s| {
        s.stack.len() == 1 && s.stack[0].source == shock && s.priority_player == P0
    });
    pool(&mut state, P0, &[ManaColor::W], 1);
    activate(&mut state, mystic, 0, &[]);
    let choice = settle(&mut state);
    assert!(
        matches!(choice, Some(Decision::ChooseEffectTargets { source, .. }) if source == mystic),
        "{choice:?}"
    );
    choose_target(&mut state, Target::Object(aegis));
    decline_aegis(&mut state, aegis);
    pass_until(&mut state, |s| {
        s.stack.len() == 1 && s.stack[0].source == shock && s.priority_player == P0
    });
    refuse_swords_after_declining_aegis(state, host, full, aegis, ballista, golem);
}

/// Even with a real bargain, a subsequent cast from hand is a
/// response. Etali can cast two exiled cards before placing the trigger.
#[test]
fn swords_from_hand_after_a_real_bargain_is_still_a_response() {
    let (mut state, host, full) = earlier_full_golem();
    through_cleanup(&mut state);
    to_next_main(&mut state, P0);
    let ballista = cast_ballista_for_two(&mut state);
    let golem = put(&mut state, P1, "Boulderbranch Golem", Zone::Battlefield);
    let aegis = put(&mut state, P0, "Assimilation Aegis", Zone::Battlefield);
    let iceberg = put(&mut state, P0, "Aang's Iceberg", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::W], 2);
    cast(&mut state, iceberg, &[]);
    settle_choosing(&mut state, aegis);
    assert_eq!(zone(&state, aegis), Zone::Exile);
    let beseech = put(&mut state, P0, "Beseech the Mirror", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::B; 3], 1);
    cast(&mut state, beseech, &[]);
    loop {
        let choice = settle(&mut state).expect("bargain must return the Aegis");
        let action = match choice {
            Decision::ChooseEffectOption { source, .. } if source == beseech => {
                Action::ChooseEffectOption(1)
            }
            Decision::ChooseCostTargets { candidates, .. } if candidates.contains(&iceberg) => {
                Action::ChooseCostTarget(iceberg)
            }
            Decision::ChooseTargets {
                spell,
                can_finish: true,
                ..
            } if spell == aegis => {
                act(&mut state, Action::FinishEffectSelection);
                break;
            }
            other => first_answer(other),
        };
        act(&mut state, action);
    }
    pass_until(&mut state, |s| {
        s.stack.len() == 1 && s.stack[0].source == beseech && s.priority_player == P0
    });
    assert_eq!(zone(&state, iceberg), Zone::Graveyard);
    refuse_swords_after_declining_aegis(state, host, full, aegis, ballista, golem);
}

#[test]
fn sacrificing_an_iceberg_cannot_be_a_payment_for_the_later_swords() {
    let (mut state, host, full) = earlier_full_golem();
    through_cleanup(&mut state);
    to_next_main(&mut state, P0);
    let ballista = cast_ballista_for_two(&mut state);
    let golem = put(&mut state, P1, "Boulderbranch Golem", Zone::Battlefield);
    let aegis = put(&mut state, P0, "Assimilation Aegis", Zone::Battlefield);
    let iceberg = put(&mut state, P0, "Aang's Iceberg", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::W], 2);
    cast(&mut state, iceberg, &[]);
    settle_choosing(&mut state, aegis);
    assert_eq!(zone(&state, aegis), Zone::Exile);
    pool(&mut state, P0, &[], 3);
    activate(&mut state, iceberg, 0, &[]);
    decline_aegis(&mut state, aegis);
    settle_first(&mut state);
    assert_eq!(zone(&state, iceberg), Zone::Graveyard);
    refuse_swords_after_declining_aegis(state, host, full, aegis, ballista, golem);
}

#[test]
fn blast_zone_destroying_binding_cannot_delay_the_aegis_target_until_after_swords() {
    let (mut state, host, full) = earlier_full_golem();
    let blast = put(&mut state, P0, "Blast Zone", Zone::Battlefield);
    pool(&mut state, P0, &[], 12);
    activate(&mut state, blast, 6, &[]);
    settled(&mut state);
    assert_eq!(state.objects.get(blast).counters.charge, 6);
    let aegis = put(&mut state, P0, "Assimilation Aegis", Zone::Battlefield);
    through_cleanup(&mut state);
    let binding = put(&mut state, P1, "Leyline Binding", Zone::Hand);
    pool(&mut state, P1, &[ManaColor::W], 5);
    cast(&mut state, binding, &[]);
    settle_choosing(&mut state, aegis);
    assert_eq!(zone(&state, aegis), Zone::Exile);
    to_next_main(&mut state, P0);
    let ballista = cast_ballista_for_two(&mut state);
    let golem = put(&mut state, P1, "Boulderbranch Golem", Zone::Battlefield);
    pool(&mut state, P0, &[], 3);
    activate(&mut state, blast, 8, &[]);
    decline_aegis(&mut state, aegis);
    settled(&mut state);
    assert_eq!(zone(&state, binding), Zone::Graveyard);
    refuse_swords_after_declining_aegis(state, host, full, aegis, ballista, golem);
}

#[test]
fn a_ballista_response_to_swords_after_stoneforge_cannot_supply_an_aegis_target() {
    let (mut state, host) = prototyped_golem();
    let ballista = cast_ballista_for_two(&mut state);
    let elf = put(&mut state, P1, "Llanowar Elves", Zone::Battlefield);
    let golem = put(&mut state, P1, "Boulderbranch Golem", Zone::Battlefield);
    let aegis = stoneforge_exiles_elf(&mut state, elf);
    let swords = put(&mut state, P0, "Swords to Plowshares", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::W], 0);
    cast(&mut state, swords, &[Target::Object(golem)]);
    activate(&mut state, ballista, 1, &[Target::Object(golem)]);
    let _ = priority(&mut state);
    assert_eq!(state.stack.len(), 2);
    assert_eq!(state.stack[0].source, swords);
    settled(&mut state);
    assert_eq!(state.objects.get(ballista).counters.plus1_plus1, 1);
    let (mut state, host, aegis) = finish_unrelated_exile(state, host, elf, aegis, golem);
    disenchant(&mut state, aegis);
    refuse_substituted_model(&state, host);
}

#[test]
fn an_aegis_in_upkeep_cannot_claim_solitudes_main_phase_exile() {
    let (mut state, host) = prototyped_golem();
    let vial = put(&mut state, P0, "Aether Vial", Zone::Battlefield);
    run_until(
        &mut state,
        |s| {
            s.step == Step::Upkeep
                && s.active_player == P0
                && s.stack.is_empty()
                && s.objects.get(vial).counters.charge == 5
        },
        |_, decision| match decision {
            Decision::ChooseEffectOption { source, .. } if *source == vial => {
                Some(Action::ChooseEffectOption(1))
            }
            _ => None,
        },
    );
    let elf = put(&mut state, P1, "Llanowar Elves", Zone::Battlefield);
    let golem = put(&mut state, P1, "Boulderbranch Golem", Zone::Battlefield);
    let aegis = stoneforge_exiles_elf(&mut state, elf);
    assert_eq!(state.step, Step::Upkeep);
    let before = state.engine.event_history.len();
    pass_until(&mut state, |s| s.step == Step::Main1 && s.stack.is_empty());
    assert!(state
        .engine
        .event_history
        .iter()
        .skip(before)
        .any(|event| matches!(
            event,
            event::CommittedEvent::BeginningPrecombatMainV1 { .. }
        )));
    let solitude = put(&mut state, P0, "Solitude", Zone::Hand);
    activate(&mut state, vial, 0, &[]);
    settle_with(&mut state, |_, decision| match decision {
        Decision::ChooseEffectTargets { source, .. } if source == vial => {
            Action::ChooseEffectTarget(Target::Object(solitude))
        }
        Decision::ChooseTargets { spell, .. } if spell == solitude => {
            Action::ChooseTarget(Target::Object(golem))
        }
        other => first_answer(other),
    });
    assert_eq!(zone(&state, solitude), Zone::Battlefield);
    let (mut state, host, aegis) = finish_unrelated_exile(state, host, elf, aegis, golem);
    disenchant(&mut state, aegis);
    refuse_substituted_model(&state, host);
}

/// The last target is an activated ability. It cannot be the Aegis's
/// trigger, which was placed before either of these spells was cast.
#[test]
fn a_ballista_response_to_swords_cannot_supply_an_aegis_target() {
    let (mut state, host, aegis) = unrelated_golem_exile(|state, card| {
        let ballista = cast_ballista_for_two(state);
        let swords = put(state, P0, "Swords to Plowshares", Zone::Hand);
        pool(state, P0, &[ManaColor::W], 0);
        cast(state, swords, &[Target::Object(card)]);
        activate(state, ballista, 1, &[Target::Object(card)]);
        let _ = priority(state);
        assert_eq!(state.stack.len(), 2);
        assert_eq!(state.stack[0].source, swords);
        settled(state);
        assert_eq!(state.objects.get(ballista).counters.plus1_plus1, 1);
    });
    disenchant(&mut state, aegis);
    refuse_substituted_model(&state, host);
}

/// A later ability on the same creature must not hide the earlier aim of
/// the Aegis. The Ballista and Shock both resolve before the exile.
#[test]
fn a_ballista_response_to_shock_leaves_the_original_aegis_target_intact() {
    let (mut state, host) = prototyped_golem();
    let ballista = cast_ballista_for_two(&mut state);
    borrow_after_response(state, host, |state, card| {
        let shock = put(state, P0, "Shock", Zone::Hand);
        pool(state, P0, &[ManaColor::R], 0);
        cast(state, shock, &[Target::Object(card)]);
        activate(state, ballista, 1, &[Target::Object(card)]);
        let _ = priority(state);
        assert_eq!(state.stack.len(), 3);
        assert_eq!(state.stack[1].source, shock);
        settled(state);
        assert_eq!(state.objects.get(ballista).counters.plus1_plus1, 1);
    });
}

/// Cast Emeritus of Ideation for the Ancestral Recall it prepares in exile.
fn prepare_recall(state: &mut GameState) -> ObjectId {
    let emeritus = put(state, P0, "Emeritus of Ideation", Zone::Hand);
    pool(state, P0, &[ManaColor::U; 2], 3);
    cast(state, emeritus, &[]);
    settled(state);
    let mut copies = state
        .exile
        .iter()
        .copied()
        .filter(|&object| state.objects.get(object).card_def == id("Ancestral Recall"));
    let recall = copies.next().expect("Emeritus prepared Recall");
    assert_eq!(copies.next(), None);
    recall
}

/// The prepared copy ceases after it draws three. Its object still
/// shows the stack zone while the original spell or trigger waits.
fn resolve_prepared_recall_in_response(state: &mut GameState, recall: ObjectId) {
    let hand = state.players[P0.index()].hand.len();
    pool(state, P0, &[ManaColor::U], 0);
    cast(state, recall, &[Target::Player(P0)]);
    let _ = priority(state);
    let [lower, response] = state.stack.as_slice() else {
        panic!("expected Recall above the original spell or trigger");
    };
    assert_eq!(response.source, recall);
    let lower = lower.v4.stack_item_id;
    let cast_id = response.v4.stack_item_id;
    pass_until(state, |s| {
        s.stack.len() == 1 && s.stack[0].v4.stack_item_id == lower
    });
    assert_eq!(state.players[P0.index()].hand.len(), hand + 3);
    assert_eq!(zone(state, recall), Zone::Stack);
    assert!(state.engine.event_history.iter().any(|entry| matches!(
        entry,
        event::CommittedEvent::PrepareCopyCeasedV1 { stack_item_id } if *stack_item_id == cast_id
    )));
}

/// Wrenn supplies an earlier target of the same incarnation. Leave
/// Swords on the stack so either it or a copy can exile the Golem.
fn swords_after_wrenn(state: &mut GameState, card: ObjectId) -> ObjectId {
    let wrenn = put(state, P0, "Wrenn and Six", Zone::Hand);
    pool(state, P0, &[ManaColor::R, ManaColor::G], 0);
    cast(state, wrenn, &[]);
    settled(state);
    activate(state, wrenn, 1, &[Target::Object(card)]);
    settled(state);
    assert_eq!(state.objects.get(card).damage, 1);
    let swords = put(state, P0, "Swords to Plowshares", Zone::Hand);
    pool(state, P0, &[ManaColor::W], 0);
    cast(state, swords, &[Target::Object(card)]);
    swords
}

#[test]
fn a_target_below_swords_to_plowshares_cannot_explain_its_exile_even_after_aegis_leaves() {
    for with_response in [false, true] {
        let (mut state, host, aegis) = unrelated_golem_exile(|state, card| {
            let recall = with_response.then(|| prepare_recall(state));
            let swords = swords_after_wrenn(state, card);
            if let Some(recall) = recall {
                // The cessation is for Recall alone. Swords still owns the exile.
                resolve_prepared_recall_in_response(state, recall);
                assert_eq!(state.stack[0].source, swords);
            }
            settled(state);
        });
        refuse_substituted_model(&state, host);
        disenchant(&mut state, aegis);
        refuse_substituted_model(&state, host);
    }
}

/// P0 flashes in Lutri, keeps the spell's target, then counters only
/// the original. Stop with the copy still waiting to resolve.
fn lutri_copy_over_countered_spell(state: &mut GameState, spell: ObjectId) -> ObjectId {
    let lutri = put(state, P0, "Lutri, the Spellchaser", Zone::Hand);
    pool(state, P0, &[ManaColor::U; 2], 1);
    cast(state, lutri, &[]);
    assert!(matches!(
        settle(state),
        Some(Decision::ChooseTargets { spell: source, .. }) if source == lutri
    ));
    choose_target(state, Target::Object(spell));
    assert!(matches!(
        settle(state),
        Some(Decision::ChooseEffectOption { source, .. }) if source == lutri
    ));
    act(state, Action::ChooseEffectOption(0));
    let _ = priority(state);
    let [.., original, copied] = state.stack.as_slice() else {
        panic!("expected a spell and Lutri's copy");
    };
    assert_eq!(original.source, spell);
    assert!(copied.is_copy);
    assert_eq!(copied.targets, original.targets);
    let copy = copied.source;
    let item = copied.v4.stack_item_id;
    assert!(state.engine.event_history.iter().any(|entry| matches!(
        entry, event::CommittedEvent::SpellCopyCreatedV1 { copy: made, stack_item_id, .. }
            if *made == copy && *stack_item_id == item
    )));
    let counter = put(state, P0, "Counterspell", Zone::Hand);
    pool(state, P0, &[ManaColor::U; 2], 0);
    cast(state, counter, &[Target::Object(spell)]);
    pass_until(state, |s| zone(s, spell) == Zone::Graveyard);
    assert_eq!(zone(state, counter), Zone::Graveyard);
    assert!(state
        .stack
        .last()
        .is_some_and(|top| top.source == copy && top.v4.stack_item_id == item));
    copy
}

#[test]
fn an_exile_by_lutris_copy_after_the_original_is_countered_cannot_explain_a_borrow() {
    let (mut state, host, aegis) = unrelated_golem_exile(|state, card| {
        let swords = swords_after_wrenn(state, card);
        let copy = lutri_copy_over_countered_spell(state, swords);
        assert_eq!(state.stack.len(), 1);
        assert_eq!(zone(state, card), Zone::Battlefield);
        let item = state.stack[0].v4.stack_item_id;
        let before = state.engine.event_history.len();
        settled(state);
        // The copy ceased only after the exile. Advancing the same
        // iterator checks the order without assuming adjacent events.
        let mut later = state.engine.event_history.iter().skip(before);
        assert!(later.any(|entry| matches!(
            entry, event::CommittedEvent::ZoneChange {
                object, from: Zone::Battlefield, to: Zone::Exile, ..
            } if *object == card
        )));
        assert!(later.any(|entry| matches!(
            entry, event::CommittedEvent::SpellCopyCeasedV1 { copy: ended, stack_item_id }
                if *ended == copy && *stack_item_id == item
        )));
    });
    refuse_substituted_model(&state, host);
    disenchant(&mut state, aegis);
    refuse_substituted_model(&state, host);
}

#[test]
fn an_answer_that_resolves_before_the_aegis_exile_does_not_hide_a_real_borrow() {
    let (state, host) = prototyped_golem();
    borrow_after_response(state, host, |state, card| {
        let shock = put(state, P0, "Shock", Zone::Hand);
        pool(state, P0, &[ManaColor::R], 0);
        cast(state, shock, &[Target::Object(card)]);
        settled(state);
        assert_eq!(zone(state, shock), Zone::Graveyard);
    });
}

#[test]
fn a_prepared_recall_that_ceased_before_the_aegis_exile_allows_the_real_borrow() {
    let (mut state, host) = prototyped_golem();
    let recall = prepare_recall(&mut state);
    borrow_after_response(state, host, |state, card| {
        resolve_prepared_recall_in_response(state, recall);
        assert_eq!(zone(state, card), Zone::Battlefield);
        settled(state);
    });
}

#[test]
fn a_lutri_copy_that_ceased_before_the_aegis_exile_allows_the_real_borrow() {
    let (state, host) = prototyped_golem();
    borrow_after_response(state, host, |state, card| {
        let shock = put(state, P0, "Shock", Zone::Hand);
        pool(state, P0, &[ManaColor::R], 0);
        cast(state, shock, &[Target::Object(card)]);
        let copy = lutri_copy_over_countered_spell(state, shock);
        pass_until(state, |s| s.stack.len() == 1);
        assert_eq!(zone(state, card), Zone::Battlefield);
        assert_eq!(state.objects.get(card).damage, 2);
        assert!(state.engine.event_history.iter().any(|e| matches!(
            e, event::CommittedEvent::SpellCopyCeasedV1 { copy: ended, .. } if *ended == copy
        )));
        settled(state);
    });
}

#[test]
fn a_sage_copy_that_entered_before_the_aegis_exile_allows_the_real_borrow() {
    let (mut state, host) = prototyped_golem();
    let aluren = put(&mut state, P0, "Aluren", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::G; 2], 2);
    cast(&mut state, aluren, &[]);
    settled(&mut state);
    borrow_after_response(state, host, |state, card| {
        // Aluren lets P0 cast the Sage in response. Its copy leaves the
        // stack by entering as a token, before the original resolves.
        let sage = put(state, P0, "Sage of the Skies", Zone::Hand);
        cast(state, sage, &[]);
        pass_until(state, |s| s.stack.last().is_some_and(|item| item.is_copy));
        let copy = state.stack.last().unwrap().source;
        assert_ne!(copy, sage);
        pass_until(state, |s| zone(s, sage) == Zone::Battlefield);
        assert_eq!(zone(state, card), Zone::Battlefield);
        assert_eq!(zone(state, copy), Zone::Battlefield);
        assert!(state.objects.get(copy).v4.is_token);
        assert!(state.engine.event_history.iter().any(|e| matches!(e,
            event::CommittedEvent::ZoneChange {
                object, from: Zone::Stack, to: Zone::Battlefield, ..
            } if *object == copy
        )));
        settled(state);
    });
}

fn borrow_after_response(
    mut state: GameState,
    host: ObjectId,
    respond: impl FnOnce(&mut GameState, ObjectId),
) {
    let card = put(&mut state, P1, "Boulderbranch Golem", Zone::Battlefield);
    let aegis = put(&mut state, P0, "Assimilation Aegis", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::W, ManaColor::U], 1);
    cast(&mut state, aegis, &[]);
    assert!(matches!(
        settle(&mut state),
        Some(Decision::ChooseTargets { .. })
    ));
    choose_target(&mut state, Target::Object(card));
    respond(&mut state, card);
    assert_eq!(zone(&state, card), Zone::Exile);
    equip(&mut state, aegis, host);
    let copy = reanimated_metamorph_copying(&mut state, host);
    // Move the Aegis after entry, while P0 can still activate equip.
    // P1's Karn will prevent artifact activations once it enters.
    let other = put(&mut state, P0, "Myr Enforcer", Zone::Battlefield);
    equip(&mut state, aegis, other);
    assert_prototyped_golem(&state, host, "after moving the Aegis");
    karn_takes_the_card_then_shock_targets_the_host(&mut state, card, host);
    assert_eq!(equipped_creature(&state, aegis), Some(other));
    assert_form(
        &resume_copy_game(&state),
        copy,
        "Boulderbranch Golem",
        true,
        "with the link",
    );
    disenchant(&mut state, aegis);
    assert_form(
        &resume_copy_game(&state),
        copy,
        "Boulderbranch Golem",
        true,
        "after the Aegis left",
    );
}

/// Show and Tell puts Greaves and Solitude onto the battlefield.
/// Saheeli makes the Greaves an Aegis only after Solitude's exile.
#[test]
fn becoming_an_aegis_after_solitudes_exile_cannot_explain_the_earlier_target() {
    let (mut state, host, full) = earlier_full_golem();
    through_cleanup(&mut state);
    to_next_main(&mut state, P0);
    let golem = put(&mut state, P1, "Boulderbranch Golem", Zone::Battlefield);
    let greaves = put(&mut state, P0, "Lightning Greaves", Zone::Hand);
    let solitude = put(&mut state, P1, "Solitude", Zone::Hand);
    let show = put(&mut state, P0, "Show and Tell", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::U], 2);
    cast(&mut state, show, &[]);
    settle_with(&mut state, |_, decision| match decision {
        Decision::ChooseEffectTargets { source, player, .. } if source == show => {
            Action::ChooseEffectTarget(Target::Object(if player == P0 {
                greaves
            } else {
                solitude
            }))
        }
        Decision::ChooseTargets { spell, .. } if spell == solitude => {
            Action::ChooseTarget(Target::Object(golem))
        }
        other => first_answer(other),
    });
    // Saheeli's trigger on Show and Tell also put a Servo into play
    // before Solitude targeted the Golem. It entered as a Servo.
    let servos = named(&state, P0, "Servo Token");
    assert_eq!(servos.len(), 1);
    refuse_later_aegis(state.clone(), host, full, golem, servos[0], "Servo Token");
    refuse_later_aegis(state, host, full, golem, greaves, "Lightning Greaves");
}

/// The Metamorph entered as Solitude. No Aegis was available at entry.
/// Its first chance to become an Aegis came after exiling the Golem.
#[test]
fn a_cast_metamorph_needs_an_aegis_to_copy_when_it_enters() {
    let (mut state, host, full) = earlier_full_golem();
    through_cleanup(&mut state);
    to_next_main(&mut state, P0);
    let golem = put(&mut state, P1, "Boulderbranch Golem", Zone::Battlefield);
    let solitude = put(&mut state, P0, "Solitude", Zone::Battlefield);
    let equipment = put(&mut state, P0, "Phyrexian Metamorph", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::U], 3);
    cast(&mut state, equipment, &[]);
    settle_with(&mut state, |_, decision| match decision {
        Decision::ChooseEffectTargets { legal_targets, .. }
            if legal_targets.contains(&Target::Object(solitude)) =>
        {
            Action::ChooseEffectTarget(Target::Object(solitude))
        }
        Decision::ChooseTargets { spell, .. } if spell == equipment => {
            Action::ChooseTarget(Target::Object(golem))
        }
        other => first_answer(other),
    });
    assert_eq!(state.objects.get(equipment).card_def, id("Solitude"));
    refuse_later_aegis(state, host, full, golem, equipment, "Phyrexian Metamorph");
}

fn refuse_later_aegis(
    mut state: GameState,
    host: ObjectId,
    full: ObjectId,
    golem: ObjectId,
    equipment: ObjectId,
    printing: &str,
) {
    assert_eq!(zone(&state, golem), Zone::Exile);
    assert_eq!(zone(&state, equipment), Zone::Battlefield);
    let aegis = put(&mut state, P0, "Assimilation Aegis", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::W, ManaColor::U], 1);
    cast(&mut state, aegis, &[]);
    decline_aegis(&mut state, aegis);
    settled(&mut state);
    let saheeli = named(&state, P0, "Saheeli, Sublime Artificer")[0];
    saheeli_copies(&mut state, saheeli, equipment, aegis);
    equip(&mut state, equipment, host);
    assert_prototyped_golem(&state, host, "neither equipment exiled a card");
    reanimated_metamorph_copying(&mut state, full);
    karn_takes_the_card(&mut state, golem);
    if state.objects.get(equipment).v4.is_token {
        let spell = put(&mut state, P0, "Disenchant", Zone::Hand);
        pool(&mut state, P0, &[ManaColor::W], 1);
        cast(&mut state, spell, &[Target::Object(equipment)]);
        settled(&mut state);
        assert_ne!(zone(&state, equipment), Zone::Battlefield);
    } else {
        disenchant(&mut state, equipment);
        assert_eq!(state.objects.get(equipment).card_def, id(printing));
    }
    refuse_substituted_model(&state, host);
}

/// The only equipment present at entry was itself a copy, and is a
/// Metamorph card in the graveyard by the time the save resumes.
#[test]
fn metamorph_keeps_the_golem_borrowed_from_a_departed_copy_of_aegis() {
    let (mut state, host) = prototyped_golem();
    let original = put(&mut state, P0, "Assimilation Aegis", Zone::Battlefield);
    let card = put(&mut state, P1, "Boulderbranch Golem", Zone::Battlefield);
    let equipment = put(&mut state, P0, "Phyrexian Metamorph", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::U], 3);
    cast(&mut state, equipment, &[]);
    let prompt = settle(&mut state);
    assert!(
        matches!(&prompt, Some(Decision::ChooseEffectTargets { legal_targets, .. })
            if legal_targets.contains(&Target::Object(original))),
        "{prompt:?}"
    );
    act(
        &mut state,
        Action::ChooseEffectTarget(Target::Object(original)),
    );
    assert!(matches!(
        settle(&mut state),
        Some(Decision::ChooseTargets { .. })
    ));
    choose_target(&mut state, Target::Object(card));
    settled(&mut state);
    assert_eq!(zone(&state, card), Zone::Exile);
    assert_eq!(
        state.objects.get(equipment).card_def,
        id("Assimilation Aegis")
    );
    equip(&mut state, equipment, host);
    disenchant(&mut state, original);
    assert_eq!(zone(&state, card), Zone::Exile);
    assert_form(
        &state,
        host,
        "Boulderbranch Golem",
        true,
        "the equipped model",
    );

    let copy = reanimated_metamorph_copying(&mut state, host);
    assert_form(&state, copy, "Boulderbranch Golem", true, "at entry");
    disenchant(&mut state, equipment);
    assert_eq!(
        state.objects.get(equipment).card_def,
        id("Phyrexian Metamorph")
    );
    assert_eq!(zone(&state, card), Zone::Battlefield);
    let restored = resume_copy_game(&state);
    assert_prototyped_golem(&restored, host, "after reload");
    assert_form(&restored, copy, "Boulderbranch Golem", true, "after reload");
}

/// The Cauldron and Aegis can share an object and a battlefield
/// incarnation. Only the exile from the Aegis's own linked ability can
/// supply its copy (607.2a, 607.5).
fn cauldron_exiles_a_golem(state: &mut GameState, cauldron: ObjectId) -> ObjectId {
    let elves = put(state, P0, "Llanowar Elves", Zone::Battlefield);
    let card = put(state, P1, "Boulderbranch Golem", Zone::Graveyard);
    activate(state, cauldron, 0, &[Target::Object(card)]);
    settle_choosing(state, elves);
    assert_eq!(zone(state, card), Zone::Exile);
    assert_eq!(state.objects.get(elves).counters.plus1_plus1, 1);
    let link = state.objects.get(card).v4.exiled_by.unwrap();
    assert_eq!(link.object, cauldron);
    assert_eq!(
        link.zone_change_count,
        state.objects.get(cauldron).zone_change_count
    );
    card
}

#[test]
fn cauldron_becoming_an_aegis_cannot_lend_the_card_it_exiled() {
    let (mut state, host) = prototyped_golem();
    let cauldron = put(&mut state, P0, "Agatha's Soul Cauldron", Zone::Battlefield);
    let card = cauldron_exiles_a_golem(&mut state, cauldron);
    let model = put(&mut state, P0, "Assimilation Aegis", Zone::Battlefield);
    let saheeli = cast_saheeli(&mut state);
    saheeli_copies(&mut state, saheeli, cauldron, model);
    equip(&mut state, cauldron, host);
    assert_prototyped_golem(&state, host, "the Aegis has no linked creature card");
    let copy = reanimated_metamorph_copying(&mut state, host);
    assert_prototyped_golem(&state, copy, "Metamorph sees the actual prototype");
    disenchant(&mut state, cauldron);
    assert_eq!(zone(&state, card), Zone::Exile);
    let restored = resume_copy_game(&state);
    assert_prototyped_golem(&restored, host, "after reload");
    assert_prototyped_golem(&restored, copy, "after reload");
}

#[test]
fn aegis_that_was_a_cauldron_can_only_lend_its_own_exiled_card() {
    let (mut state, host) = prototyped_golem();
    let enforcer = put(&mut state, P1, "Myr Enforcer", Zone::Battlefield);
    let aegis = aegis_exiling(&mut state, enforcer);
    let model = put(&mut state, P0, "Agatha's Soul Cauldron", Zone::Battlefield);
    let saheeli = cast_saheeli(&mut state);
    saheeli_copies(&mut state, saheeli, aegis, model);
    let card = cauldron_exiles_a_golem(&mut state, aegis);
    through_cleanup(&mut state);
    to_next_main(&mut state, P0);
    assert_eq!(state.objects.get(aegis).card_def, id("Assimilation Aegis"));
    assert_eq!(
        state.objects.get(card).v4.exiled_by,
        state.objects.get(enforcer).v4.exiled_by
    );
    assert!(state.objects.get(card).v4.exiled_by.is_some());
    // A single legal card resolves without a choice between the two.
    equip(&mut state, aegis, host);
    assert_form(&state, host, "Myr Enforcer", true, "the Aegis's own card");
    disenchant(&mut state, aegis);
    assert_prototyped_golem(&state, host, "after the Aegis left");
    assert_eq!(zone(&state, enforcer), Zone::Battlefield);
    assert_eq!(zone(&state, card), Zone::Exile);
}

const CURIE: &str = "Curie, Emergent Intelligence";

/// Generic ward in the public view comes from the stored characteristics,
/// while actual ward triggers consult the definition of the visible form.
fn assert_copy_ward(state: &GameState, host: ObjectId, expected: u16, when: &str) {
    use mtg_kernel::rl::observe_v2;
    use mtg_kernel::surface_v2::HarnessSurfaceV2;
    let live = state.objects.get(host);
    let printed = ObjectStateV4::from_card_def(live.card_def).ward_generic;
    assert_eq!(printed, expected, "{when}");
    for viewer in [P0, P1] {
        let seen = observe_v2(state, &HarnessSurfaceV2::new(), viewer, 0).unwrap();
        let card = seen
            .projection
            .battlefield
            .iter()
            .flatten()
            .find(|card| card.stable.arena_id == host.0)
            .unwrap();
        assert_eq!(
            card.stable.zone_change_count, live.zone_change_count,
            "{when}"
        );
        assert_eq!(
            card.characteristics.effective_keywords.ward_generic, expected,
            "{when} for {viewer:?}"
        );
    }
    assert_eq!(live.v4.ward_generic, expected, "{when}");
}

#[test]
fn ward_returns_only_when_saheelis_copy_above_the_aegis_ends() {
    let mut state = plains();
    let enforcer = put(&mut state, P1, "Myr Enforcer", Zone::Battlefield);
    let aegis = aegis_exiling(&mut state, enforcer);
    let saheeli = cast_saheeli(&mut state);
    let host = put(&mut state, P0, "Patchwork Automaton", Zone::Battlefield);
    let angler = put(&mut state, P0, "Gurmag Angler", Zone::Battlefield);
    assert_copy_ward(&state, host, 2, "before copying");
    equip_aegis(&mut state, aegis, host, enforcer);
    assert_copy_ward(&state, host, 0, "as Myr Enforcer");
    copy_angler(&mut state, saheeli, host, angler);
    disenchant(&mut state, aegis);
    assert_form(&state, host, "Gurmag Angler", true, "after Aegis left");
    assert_copy_ward(&state, host, 0, "while Saheeli's copy remains");
    through_cleanup(&mut state);
    assert_form(&state, host, "Patchwork Automaton", true, "after cleanup");
    assert_copy_ward(&state, host, 2, "after cleanup");
}

#[test]
fn saheelis_ward_ends_under_a_newer_aegis_copy() {
    let mut state = plains();
    let enforcer = put(&mut state, P1, "Myr Enforcer", Zone::Battlefield);
    let aegis = aegis_exiling(&mut state, enforcer);
    let saheeli = cast_saheeli(&mut state);
    let host = put(&mut state, P0, "Patchwork Automaton", Zone::Battlefield);
    let kappa = put(&mut state, P0, "Kappa Cannoneer", Zone::Battlefield);
    saheeli_copies(&mut state, saheeli, host, kappa);
    assert_copy_ward(&state, host, 4, "as Kappa Cannoneer");
    equip_aegis(&mut state, aegis, host, enforcer);
    through_cleanup(&mut state);
    assert_copy_ward(&state, host, 0, "still Myr Enforcer after cleanup");
    to_next_main(&mut state, P0);
    disenchant(&mut state, aegis);
    assert_copy_ward(&state, host, 2, "the Automaton, not the expired copy");
}

#[test]
fn curies_copy_keeps_its_ward_when_the_aegis_beneath_it_leaves() {
    let mut state = plains();
    let curie = put(&mut state, P1, CURIE, Zone::Battlefield);
    let aegis = aegis_exiling(&mut state, curie);
    let host = put(&mut state, P0, "Patchwork Automaton", Zone::Battlefield);
    let kappa = put(&mut state, P0, "Kappa Cannoneer", Zone::Battlefield);
    equip(&mut state, aegis, host);
    assert_copy_ward(&state, host, 0, "as Curie");
    activate_curie_ability_exiling(&mut state, host, kappa);
    settled(&mut state);
    assert_copy_ward(&state, host, 4, "as Kappa Cannoneer");
    disenchant(&mut state, aegis);
    assert_copy_ward(&state, host, 4, "after Aegis left");
    through_cleanup(&mut state);
    assert_copy_ward(&state, host, 4, "still Kappa Cannoneer");
}

/// P0's Llanowar Elves under three copy effects at once, oldest first: the
/// copy of an Aegis that exiled Curie, the copy of Myr Enforcer that the
/// borrowed Curie ability made it, and Saheeli's copy of Gurmag Angler.
struct ThreeCopies {
    state: GameState,
    elves: ObjectId,
    aegis: ObjectId,
    /// P1's Curie, exiled with the Aegis.
    curie: ObjectId,
    /// P0's Myr Enforcer, exiled to pay for the borrowed ability.
    enforcer: ObjectId,
    /// The Elves' owner, controller, token status and incarnation from
    /// before any copy.
    who: Identity,
    /// The Elves' stored form before any copy.
    own: Form,
    /// The form the borrowed ability's copy gives the Elves.
    as_enforcer: Form,
    /// The form Saheeli's copy gives the Elves.
    as_angler: Form,
}

/// Puts P0's Llanowar Elves under those three copies in P0's first main
/// phase. P0's Aegis exiles P1's Curie and makes the Elves a copy of it. The
/// Elves then activates the ability it borrowed, "{1}{U}, Exile another
/// nontoken artifact creature you control: Curie becomes a copy of the exiled
/// creature", exiling P0's Myr Enforcer. Saheeli's -2 makes that artifact a
/// copy of P0's Gurmag Angler until end of turn.
///
/// Each copy has its own duration (611.2): the Aegis's lasts while the Aegis
/// stays attached, the ability's while the Elves stays on the battlefield and
/// Saheeli's until end of turn. They apply in timestamp order (613.7, 707.2),
/// so the Elves shows the newest one still in effect.
fn curie_copy_between_an_aegis_copy_and_saheelis_copy() -> ThreeCopies {
    let (mut state, elves) = with_creature("Llanowar Elves");
    let who = identity(&state, elves);
    let own = stored_form(&state, elves);
    let angler = put(&mut state, P0, "Gurmag Angler", Zone::Battlefield);
    let enforcer = put(&mut state, P0, "Myr Enforcer", Zone::Battlefield);
    let curie = put(&mut state, P1, CURIE, Zone::Battlefield);
    let aegis = aegis_exiling(&mut state, curie);
    let saheeli = cast_saheeli(&mut state);
    equip(&mut state, aegis, elves);
    assert_eq!(zone(&state, curie), Zone::Exile);
    assert_form(&state, elves, CURIE, true, "as the Aegis's copy");
    // The Myr Enforcer is the only other nontoken artifact creature P0
    // controls, so it is the one exiled.
    pool(&mut state, P0, &[ManaColor::U], 1);
    activate(&mut state, elves, 0, &[]);
    settle_choosing(&mut state, enforcer);
    let when = "as the copy of the exiled Myr Enforcer";
    assert_eq!(zone(&state, enforcer), Zone::Exile, "{when}");
    assert_form(&state, elves, "Myr Enforcer", true, when);
    assert_eq!(identity(&state, elves), who, "{when}");
    let as_enforcer = stored_form(&state, elves);
    let as_angler = copy_angler(&mut state, saheeli, elves, angler);
    assert_eq!(equipped_creature(&state, aegis), Some(elves));
    assert_eq!(zone(&state, curie), Zone::Exile);
    assert_eq!(zone(&state, enforcer), Zone::Exile);
    assert!(state.active_player == P0 && state.step == Step::Main1);
    ThreeCopies {
        state,
        elves,
        aegis,
        curie,
        enforcer,
        who,
        own,
        as_enforcer,
        as_angler,
    }
}

/// P0's Llanowar Elves is in the graveyard as its own card, and the Myr
/// Enforcer it exiled as a cost stays exiled, on no one's battlefield.
fn assert_elves_card_in_graveyard(
    state: &GameState,
    elves: ObjectId,
    enforcer: ObjectId,
    who: Identity,
    own: &Form,
    when: &str,
) {
    assert_eq!(zone(state, elves), Zone::Graveyard, "{when}");
    assert_eq!(&stored_form(state, elves), own, "{when}");
    let card = state.objects.get(elves);
    assert_eq!((card.owner, card.v4.is_token), (who.0, who.2), "{when}");
    assert_eq!(zone(state, enforcer), Zone::Exile, "{when}");
    assert!(named(state, P0, "Myr Enforcer").is_empty(), "{when}");
}

/// Destroying the Aegis ends the oldest of the three copies only, and
/// returns Curie. The Elves stays Saheeli's artifact Gurmag Angler until
/// cleanup and is the Myr Enforcer copy from then on, not Llanowar Elves:
/// that copy has no end while the Elves stays on the battlefield. Destroyed
/// on P0's next turn, the card in the graveyard is Llanowar Elves.
#[test]
fn aegis_copy_ending_beneath_a_curie_copy_and_saheelis_copy_leaves_both_in_place() {
    let ThreeCopies {
        mut state,
        elves,
        aegis,
        curie,
        enforcer,
        who,
        own,
        as_enforcer,
        as_angler,
    } = curie_copy_between_an_aegis_copy_and_saheelis_copy();
    disenchant(&mut state, aegis);
    let when = "after the Aegis left";
    assert_eq!(named(&state, P1, CURIE), vec![curie], "{when}");
    assert_eq!(zone(&state, enforcer), Zone::Exile, "{when}");
    assert_form(&state, elves, "Gurmag Angler", true, when);
    assert_eq!(stored_form(&state, elves), as_angler, "{when}");
    assert_eq!(identity(&state, elves), who, "{when}");
    through_cleanup(&mut state);
    let when = "after cleanup";
    assert_eq!(zone(&state, enforcer), Zone::Exile, "{when}");
    assert_form(&state, elves, "Myr Enforcer", true, when);
    assert_eq!(stored_form(&state, elves), as_enforcer, "{when}");
    assert_eq!(identity(&state, elves), who, "{when}");
    to_next_main(&mut state, P0);
    disenchant(&mut state, elves);
    let when = "after the Elves left";
    assert_elves_card_in_graveyard(&state, elves, enforcer, who, &own, when);
    assert_eq!(named(&state, P1, CURIE), vec![curie], "{when}");
}

/// The other order: cleanup ends Saheeli's copy, the newest, with the Aegis
/// still attached. The Elves is the Myr Enforcer copy, which is newer than
/// the Aegis's copy of Curie, and stays that when P0 destroys the Aegis on
/// the next turn and Curie returns. Destroyed then, the card in the graveyard
/// is Llanowar Elves.
#[test]
fn saheelis_copy_ending_above_a_curie_copy_and_an_aegis_copy_leaves_both_in_place() {
    let ThreeCopies {
        mut state,
        elves,
        aegis,
        curie,
        enforcer,
        who,
        own,
        as_enforcer,
        ..
    } = curie_copy_between_an_aegis_copy_and_saheelis_copy();
    through_cleanup(&mut state);
    let when = "after cleanup";
    assert_eq!(equipped_creature(&state, aegis), Some(elves), "{when}");
    assert_eq!(zone(&state, curie), Zone::Exile, "{when}");
    assert_eq!(zone(&state, enforcer), Zone::Exile, "{when}");
    assert_form(&state, elves, "Myr Enforcer", true, when);
    assert_eq!(stored_form(&state, elves), as_enforcer, "{when}");
    assert_eq!(identity(&state, elves), who, "{when}");
    to_next_main(&mut state, P0);
    disenchant(&mut state, aegis);
    let when = "after the Aegis left";
    assert_eq!(named(&state, P1, CURIE), vec![curie], "{when}");
    assert_eq!(zone(&state, enforcer), Zone::Exile, "{when}");
    assert_form(&state, elves, "Myr Enforcer", true, when);
    assert_eq!(stored_form(&state, elves), as_enforcer, "{when}");
    assert_eq!(identity(&state, elves), who, "{when}");
    disenchant(&mut state, elves);
    let when = "after the Elves left";
    assert_elves_card_in_graveyard(&state, elves, enforcer, who, &own, when);
    assert_eq!(named(&state, P1, CURIE), vec![curie], "{when}");
}

/// P0 destroys the Elves, Saheeli's artifact Gurmag Angler, while all three
/// copies last. All of them end with it: the card in the graveyard is
/// Llanowar Elves, also after cleanup, and the Aegis stays on the
/// battlefield unattached, still keeping Curie exiled.
#[test]
fn creature_leaving_under_an_aegis_copy_a_curie_copy_and_saheelis_copy_is_its_own_card() {
    let ThreeCopies {
        mut state,
        elves,
        aegis,
        curie,
        enforcer,
        who,
        own,
        ..
    } = curie_copy_between_an_aegis_copy_and_saheelis_copy();
    disenchant(&mut state, elves);
    let check = |state: &GameState, when: &str| {
        assert_elves_card_in_graveyard(state, elves, enforcer, who, &own, when);
        assert_eq!(zone(state, aegis), Zone::Battlefield, "{when}");
        assert_eq!(equipped_creature(state, aegis), None, "{when}");
        assert_eq!(zone(state, curie), Zone::Exile, "{when}");
        assert!(named(state, P0, CURIE).is_empty(), "{when}");
    };
    check(&state, "after the Elves left");
    through_cleanup(&mut state);
    check(&state, "after cleanup");
}

/// P0 attacks with `creature` alone and it is not blocked. It deals combat
/// damage equal to `power`, and the trigger it kept from Curie draws P0 that
/// many cards: its base power.
fn assert_kept_trigger_draws(state: &mut GameState, creature: ObjectId, power: i32, when: &str) {
    assert_eq!(engine::effective_base_power(state, creature), Some(power));
    let life_before = life(state, P1);
    let hand_before = state.players[P0.index()].hand.len();
    attack_with(state, vec![creature], |_, _| None);
    assert_eq!(life(state, P1), life_before - power, "{when}");
    assert_eq!(
        state.players[P0.index()].hand.len(),
        hand_before + usize::try_from(power).unwrap(),
        "{when}"
    );
}

/// The copy the borrowed ability made keeps "Whenever this creature deals
/// combat damage to a player, draw cards equal to its base power" as its own
/// exception (707.9a), so the trigger does not end with the Aegis's copy of
/// Curie beneath it. With the Aegis destroyed and Saheeli's copy ended, the
/// Elves attacks as a Myr Enforcer and P0 draws four.
#[test]
fn curie_copy_keeps_curies_trigger_after_the_aegis_copy_beneath_it_ends() {
    let ThreeCopies {
        mut state,
        elves,
        aegis,
        who,
        as_enforcer,
        ..
    } = curie_copy_between_an_aegis_copy_and_saheelis_copy();
    disenchant(&mut state, aegis);
    through_cleanup(&mut state);
    to_next_main(&mut state, P0);
    let when = "on P0's next turn";
    assert_form(&state, elves, "Myr Enforcer", true, when);
    assert_eq!(stored_form(&state, elves), as_enforcer, "{when}");
    assert_eq!(identity(&state, elves), who, "{when}");
    assert_kept_trigger_draws(&mut state, elves, 4, when);
    assert_form(&state, elves, "Myr Enforcer", true, "after combat");
}

/// The trigger the Myr Enforcer copy kept is one of that copy's copiable
/// values (707.9a), so Saheeli's newer copy overwrites it with the rest of
/// them (613.7) for as long as it lasts. With the Aegis destroyed, the Elves
/// attacks before cleanup as Saheeli's artifact Gurmag Angler: it deals 5
/// and P0 draws nothing. Cleanup ends Saheeli's copy, and on P0's next turn
/// the Elves attacks as the Myr Enforcer copy, which has the kept trigger:
/// it deals 4 and P0 draws four.
#[test]
fn curie_copy_beneath_saheelis_copy_has_no_trigger_until_that_copy_ends() {
    let ThreeCopies {
        mut state,
        elves,
        aegis,
        who,
        as_enforcer,
        as_angler,
        ..
    } = curie_copy_between_an_aegis_copy_and_saheelis_copy();
    disenchant(&mut state, aegis);
    let when = "as Saheeli's copy, after the Aegis left";
    assert_form(&state, elves, "Gurmag Angler", true, when);
    assert_eq!(stored_form(&state, elves), as_angler, "{when}");
    let life_before = life(&state, P1);
    let hand_before = state.players[P0.index()].hand.len();
    attack_with(&mut state, vec![elves], |_, _| None);
    let when = "after combat as Saheeli's copy";
    assert!(state.active_player == P0, "{when}");
    assert_eq!(life(&state, P1), life_before - 5, "{when}");
    assert_eq!(state.players[P0.index()].hand.len(), hand_before, "{when}");
    assert_form(&state, elves, "Gurmag Angler", true, when);
    through_cleanup(&mut state);
    to_next_main(&mut state, P0);
    let when = "on P0's next turn";
    assert_form(&state, elves, "Myr Enforcer", true, when);
    assert_eq!(stored_form(&state, elves), as_enforcer, "{when}");
    assert_eq!(identity(&state, elves), who, "{when}");
    assert_kept_trigger_draws(&mut state, elves, 4, when);
    assert_form(&state, elves, "Myr Enforcer", true, "after combat");
}

/// P0's Baleful Strix under two copy effects, older first: Saheeli's copy of
/// Curie and the copy of Myr Enforcer that the copied Curie ability made it.
struct CurieCopyAboveSaheelis {
    state: GameState,
    strix: ObjectId,
    saheeli: ObjectId,
    /// The Strix's owner, controller, token status and incarnation from
    /// before either copy.
    who: Identity,
    /// The Strix's stored form before either copy.
    own: Form,
    /// The form the copied ability's copy gives the Strix.
    as_enforcer: Form,
}

/// Puts P0's Baleful Strix under those two copies in P0's first main phase.
/// Saheeli's -2 makes it a copy of P0's Curie until end of turn, and P0
/// keeps it under the legend rule (704.5j). It then activates the ability it
/// copied, exiling P0's Myr Enforcer, and becomes a copy of that card for as
/// long as it stays on the battlefield.
fn curie_copy_above_saheelis_copy() -> CurieCopyAboveSaheelis {
    let (mut state, strix) = with_creature("Baleful Strix");
    let who = identity(&state, strix);
    let own = stored_form(&state, strix);
    let enforcer = put(&mut state, P0, "Myr Enforcer", Zone::Battlefield);
    let curie = put(&mut state, P0, CURIE, Zone::Battlefield);
    let saheeli = cast_saheeli(&mut state);
    saheeli_copies_keeping(&mut state, saheeli, strix, curie, strix);
    assert_eq!(loyalty(&state, saheeli), Some(3));
    assert_eq!(zone(&state, curie), Zone::Graveyard, "the legend rule");
    assert_form(&state, strix, CURIE, true, "as Saheeli's copy");
    pool(&mut state, P0, &[ManaColor::U], 1);
    activate(&mut state, strix, 0, &[]);
    settle_choosing(&mut state, enforcer);
    let when = "as the copy of the exiled Myr Enforcer";
    assert_eq!(zone(&state, enforcer), Zone::Exile, "{when}");
    assert_form(&state, strix, "Myr Enforcer", true, when);
    assert_eq!(identity(&state, strix), who, "{when}");
    let as_enforcer = stored_form(&state, strix);
    assert!(state.active_player == P0 && state.step == Step::Main1);
    CurieCopyAboveSaheelis {
        state,
        strix,
        saheeli,
        who,
        own,
        as_enforcer,
    }
}

/// `strix` is in the graveyard as P0's Baleful Strix card.
fn assert_strix_card_in_graveyard(state: &GameState, strix: ObjectId, who: Identity, own: &Form) {
    assert_eq!(zone(state, strix), Zone::Graveyard);
    assert_eq!(&stored_form(state, strix), own);
    let card = state.objects.get(strix);
    assert_eq!((card.owner, card.v4.is_token), (who.0, who.2));
}

/// Cleanup ends Saheeli's copy beneath the newer Myr Enforcer copy, which
/// stays: the Strix is not Baleful Strix again while it is on the
/// battlefield. It still has the trigger that copy kept, so it attacks on
/// P0's next turn and P0 draws four. Destroyed after that, the card in the
/// graveyard is Baleful Strix.
#[test]
fn curie_copy_above_saheelis_copy_stays_and_keeps_curies_trigger_after_cleanup() {
    let CurieCopyAboveSaheelis {
        mut state,
        strix,
        who,
        own,
        as_enforcer,
        ..
    } = curie_copy_above_saheelis_copy();
    through_cleanup(&mut state);
    let when = "after cleanup";
    assert_form(&state, strix, "Myr Enforcer", true, when);
    assert_eq!(stored_form(&state, strix), as_enforcer, "{when}");
    assert_eq!(identity(&state, strix), who, "{when}");
    to_next_main(&mut state, P0);
    assert_kept_trigger_draws(&mut state, strix, 4, "on P0's next turn");
    disenchant(&mut state, strix);
    assert_strix_card_in_graveyard(&state, strix, who, &own);
}

/// A second Saheeli copy resolving over the Myr Enforcer copy is the newest
/// copy on the Strix, and the first one never shows again. Cleanup ends it
/// and leaves the Myr Enforcer copy, not Baleful Strix. Destroyed on P0's
/// next turn, the card in the graveyard is Baleful Strix.
#[test]
fn saheeli_copy_renewed_over_a_newer_curie_copy_ends_at_cleanup_above_it() {
    let CurieCopyAboveSaheelis {
        mut state,
        strix,
        saheeli,
        who,
        own,
        as_enforcer,
    } = curie_copy_above_saheelis_copy();
    let angler = put(&mut state, P0, "Gurmag Angler", Zone::Battlefield);
    let second = cast_second_saheeli(&mut state, saheeli);
    saheeli_copies(&mut state, second, strix, angler);
    assert_eq!(loyalty(&state, second), Some(3));
    let when = "as the second Saheeli's copy";
    assert_form(&state, strix, "Gurmag Angler", true, when);
    assert_eq!(identity(&state, strix), who, "{when}");
    through_cleanup(&mut state);
    let when = "after cleanup";
    assert_form(&state, strix, "Myr Enforcer", true, when);
    assert_eq!(stored_form(&state, strix), as_enforcer, "{when}");
    assert_eq!(identity(&state, strix), who, "{when}");
    to_next_main(&mut state, P0);
    disenchant(&mut state, strix);
    assert_strix_card_in_graveyard(&state, strix, who, &own);
}

/// The Curie ability renewed over a newer Aegis copy. P0's Curie exiles Myr
/// Enforcer and is a copy of it, then wears an Aegis that exiled P1's Curie
/// and so has the ability again, and exiles Baleful Strix to become a copy
/// of that card: the newest copy on it. Destroying the Aegis ends the
/// Aegis's copy only, so it stays a Baleful Strix and is not a Myr Enforcer
/// again. Destroyed, the card in the graveyard is Curie.
#[test]
fn curie_copy_renewed_over_a_newer_aegis_copy_outlasts_that_aegis_copy() {
    let (mut state, host) = with_creature(CURIE);
    let who = identity(&state, host);
    let own = stored_form(&state, host);
    let enforcer = put(&mut state, P0, "Myr Enforcer", Zone::Battlefield);
    let strix = put(&mut state, P0, "Baleful Strix", Zone::Battlefield);
    let other = put(&mut state, P1, CURIE, Zone::Battlefield);
    pool(&mut state, P0, &[ManaColor::U], 1);
    activate(&mut state, host, 0, &[]);
    settle_choosing(&mut state, enforcer);
    let when = "as the copy of the exiled Myr Enforcer";
    assert_eq!(zone(&state, enforcer), Zone::Exile, "{when}");
    assert_eq!(zone(&state, strix), Zone::Battlefield, "{when}");
    assert_form(&state, host, "Myr Enforcer", true, when);
    let aegis = aegis_exiling(&mut state, other);
    equip(&mut state, aegis, host);
    assert_form(&state, host, CURIE, true, "as the Aegis's copy");
    pool(&mut state, P0, &[ManaColor::U], 1);
    activate(&mut state, host, 0, &[]);
    settle_choosing(&mut state, strix);
    let when = "as the copy of the exiled Baleful Strix";
    assert_eq!(zone(&state, strix), Zone::Exile, "{when}");
    assert_form(&state, host, "Baleful Strix", true, when);
    assert_eq!(equipped_creature(&state, aegis), Some(host), "{when}");
    assert_eq!(identity(&state, host), who, "{when}");
    let as_strix = stored_form(&state, host);
    disenchant(&mut state, aegis);
    let when = "after the Aegis left";
    assert_eq!(named(&state, P1, CURIE), vec![other], "{when}");
    assert_form(&state, host, "Baleful Strix", true, when);
    assert_eq!(stored_form(&state, host), as_strix, "{when}");
    assert_eq!(identity(&state, host), who, "{when}");
    disenchant(&mut state, host);
    let when = "after it left";
    assert_eq!(zone(&state, host), Zone::Graveyard, "{when}");
    assert_eq!(stored_form(&state, host), own, "{when}");
    assert_eq!(zone(&state, enforcer), Zone::Exile, "{when}");
    assert_eq!(zone(&state, strix), Zone::Exile, "{when}");
}

/// Whether P0 could activate `source`'s ability `index` now with {2} more in
/// the mana pool, tried on a copy of `state`.
fn activatable_with_two_more(state: &GameState, source: ObjectId, index: u8) -> bool {
    let mut probe = state.clone();
    pool(&mut probe, P0, &[], 2);
    activatable(&mut probe, source, index)
}

/// Where a Thespian's Stage that shows `card` would have the ability it
/// kept, "{2}, {T}: This land becomes a copy of target land, except it has
/// this ability": one index past the abilities printed on `card`.
fn kept_stage_ability(card: &str) -> u8 {
    u8::try_from(def(card).activated_abilities.len()).unwrap()
}

/// An indefinite copy replaces Woodland's temporary copy on the same
/// permanent. The old expiration cannot end the new one at cleanup.
#[test]
fn a_curie_copy_on_shifting_woodland_outlasts_the_woodland_copy() {
    for borrowed in [false, true] {
        let mut state = plains();
        let land = put(&mut state, P0, "Shifting Woodland", Zone::Battlefield);
        let model = if borrowed { "Gurmag Angler" } else { CURIE };
        let grave = put(&mut state, P0, model, Zone::Graveyard);
        for card in ["Lightning Bolt", "Mind Stone", "Island"] {
            put(&mut state, P0, card, Zone::Graveyard);
        }
        pool(&mut state, P0, &[ManaColor::G; 2], 2);
        activate(&mut state, land, 0, &[Target::Object(grave)]);
        settled(&mut state);
        assert_eq!(named(&state, P0, model), [land]);

        let equipment = borrowed.then(|| {
            let curie = put(&mut state, P1, CURIE, Zone::Battlefield);
            let aegis = aegis_exiling(&mut state, curie);
            equip(&mut state, aegis, land);
            aegis
        });
        assert_form(&state, land, CURIE, true, "before renewal");
        let material = put(&mut state, P0, "Myr Enforcer", Zone::Battlefield);
        activate_curie_ability_exiling(&mut state, land, material);
        settled(&mut state);
        assert_form(&state, land, "Myr Enforcer", true, "before cleanup");
        through_cleanup(&mut state);
        assert_form(&state, land, "Myr Enforcer", true, "after cleanup");
        to_next_main(&mut state, P0);
        if let Some(aegis) = equipment {
            assert_eq!(equipped_creature(&state, aegis), Some(land));
            disenchant(&mut state, aegis);
        }
        assert_form(&state, land, "Myr Enforcer", true, "after removal");
        assert_kept_trigger_draws(&mut state, land, 4, "after renewal");
        disenchant(&mut state, land);
        assert_eq!(state.objects.get(land).card_def, id("Shifting Woodland"));
        assert_eq!(zone(&state, grave), Zone::Graveyard);
        assert_eq!(zone(&state, material), Zone::Exile);
    }
}

/// The Stage keeps its copy ability when it copies Shifting Woodland.
/// The Woodland ability itself makes a copy with no such exception.
#[test]
fn shifting_woodland_copy_over_a_stage_copy_does_not_keep_the_stage_ability() {
    let mut state = plains();
    let stage = put(&mut state, P0, "Thespian's Stage", Zone::Battlefield);
    let woodland = put(&mut state, P1, "Shifting Woodland", Zone::Battlefield);
    let angler = put(&mut state, P0, "Gurmag Angler", Zone::Graveyard);
    for card in ["Lightning Bolt", "Mind Stone", "Island"] {
        put(&mut state, P0, card, Zone::Graveyard);
    }
    pool(&mut state, P0, &[], 2);
    activate(&mut state, stage, 0, &[Target::Object(woodland)]);
    settled(&mut state);
    to_next_main(&mut state, P0);
    assert_eq!(named(&state, P0, "Shifting Woodland"), [stage]);
    assert!(activatable_with_two_more(
        &state,
        stage,
        kept_stage_ability("Shifting Woodland")
    ));

    pool(&mut state, P0, &[ManaColor::G, ManaColor::G], 2);
    activate(&mut state, stage, 0, &[Target::Object(angler)]);
    settled(&mut state);
    assert_eq!(named(&state, P0, "Gurmag Angler"), [stage]);
    assert_eq!(zone(&state, angler), Zone::Graveyard);
    assert!(!state.objects.get(stage).tapped);
    assert!(!activatable_with_two_more(
        &state,
        stage,
        kept_stage_ability("Gurmag Angler")
    ));
}

/// The Curie ability renewed over a newer Aegis copy on a permanent whose
/// earlier copy kept another ability. P0's Thespian's Stage is a copy of
/// P1's Dryad Arbor and has the ability it kept. An Aegis that exiled P1's
/// Curie then makes it a copy of Curie. The kept ability is a copiable value
/// of the older copy (707.9a), so the Aegis's newer copy overwrites it with
/// the rest (613.7): the Stage has only Curie's abilities. It activates the
/// one it borrowed, exiling P0's Myr Enforcer, and is a copy of that card:
/// the newest copy on it. That copy keeps Curie's trigger, the exception of
/// the ability that made it, and not the Stage's ability. It attacks and P0
/// draws four. Destroying the Aegis leaves it a Myr Enforcer. Destroyed, the
/// card in the graveyard is Thespian's Stage.
#[test]
fn stage_copy_renewed_by_a_borrowed_curie_ability_keeps_curies_trigger_only() {
    let mut state = plains();
    let stage = put(&mut state, P0, "Thespian's Stage", Zone::Battlefield);
    let who = identity(&state, stage);
    let own = stored_form(&state, stage);
    let enforcer = put(&mut state, P0, "Myr Enforcer", Zone::Battlefield);
    let arbor = put(&mut state, P1, "Dryad Arbor", Zone::Battlefield);
    let other = put(&mut state, P1, CURIE, Zone::Battlefield);
    let aegis = aegis_exiling(&mut state, other);
    pool(&mut state, P0, &[], 2);
    activate(&mut state, stage, 0, &[Target::Object(arbor)]);
    settled(&mut state);
    let when = "as the copy of Dryad Arbor";
    assert_eq!(named(&state, P0, "Dryad Arbor"), vec![stage], "{when}");
    assert!(has_type(&state, stage, CardType::Creature), "{when}");
    assert_eq!(identity(&state, stage), who, "{when}");
    // The Stage tapped for that copy. It untaps on P0's next turn, where
    // the ability it kept shows: no newer copy is on it.
    through_cleanup(&mut state);
    to_next_main(&mut state, P0);
    let when = "on P0's next turn";
    assert_eq!(named(&state, P0, "Dryad Arbor"), vec![stage], "{when}");
    assert!(
        activatable_with_two_more(&state, stage, kept_stage_ability("Dryad Arbor")),
        "{when}"
    );
    equip(&mut state, aegis, stage);
    let when = "as the Aegis's copy";
    assert_eq!(zone(&state, other), Zone::Exile, "{when}");
    assert_form(&state, stage, CURIE, true, when);
    assert!(
        !activatable_with_two_more(&state, stage, kept_stage_ability(CURIE)),
        "{when}"
    );
    // The Myr Enforcer is the only other nontoken artifact creature P0
    // controls, so it is the one exiled.
    pool(&mut state, P0, &[ManaColor::U], 1);
    activate(&mut state, stage, 0, &[]);
    settle_choosing(&mut state, enforcer);
    let when = "as the copy of the exiled Myr Enforcer";
    assert_eq!(zone(&state, enforcer), Zone::Exile, "{when}");
    assert_form(&state, stage, "Myr Enforcer", true, when);
    assert_eq!(equipped_creature(&state, aegis), Some(stage), "{when}");
    assert_eq!(identity(&state, stage), who, "{when}");
    let as_enforcer = stored_form(&state, stage);
    assert!(
        !activatable_with_two_more(&state, stage, kept_stage_ability("Myr Enforcer")),
        "{when}"
    );
    assert_kept_trigger_draws(&mut state, stage, 4, when);
    disenchant(&mut state, aegis);
    let when = "after the Aegis left";
    assert_eq!(named(&state, P1, CURIE), vec![other], "{when}");
    assert_form(&state, stage, "Myr Enforcer", true, when);
    assert_eq!(stored_form(&state, stage), as_enforcer, "{when}");
    assert_eq!(identity(&state, stage), who, "{when}");
    disenchant(&mut state, stage);
    let when = "after it left";
    assert_eq!(zone(&state, stage), Zone::Graveyard, "{when}");
    assert_eq!(stored_form(&state, stage), own, "{when}");
    assert_eq!(zone(&state, enforcer), Zone::Exile, "{when}");
}

/// P0 activates the Curie ability `source` has, "{1}{U}, Exile another
/// nontoken artifact creature you control", exiling `material`, and keeps
/// priority with the ability on the stack and its cost paid.
fn activate_curie_ability_exiling(state: &mut GameState, source: ObjectId, material: ObjectId) {
    let unspent = [ManaColor::U, ManaColor::C].map(|color| mana(state, P0, color));
    pool(state, P0, &[ManaColor::U], 1);
    activate(state, source, 0, &[]);
    // A sole candidate is exiled without a choice.
    if let Decision::ChooseCostTargets { candidates, .. } = next(state) {
        assert!(candidates.contains(&material), "{candidates:?}");
        act(state, Action::ChooseCostTarget(material));
    }
    let decision = next(state);
    assert!(
        matches!(decision, Decision::CastSpellOrPass { player: P0, .. }),
        "{decision:?}"
    );
    assert_eq!(zone(state, material), Zone::Exile);
    assert_eq!(
        [ManaColor::U, ManaColor::C].map(|color| mana(state, P0, color)),
        unspent
    );
    assert_eq!(state.stack.len(), 1);
    assert_eq!(state.stack[0].source, source);
}

/// P0 answers the one ability on the stack by destroying `aegis` with
/// Disenchant, which returns `donor`, the creature exiled with it. The
/// ability is still on the stack.
fn disenchant_aegis_in_response(state: &mut GameState, aegis: ObjectId, donor: ObjectId) {
    assert_eq!(state.stack.len(), 1);
    let pending = state.stack[0].source;
    let spell = put(state, P0, "Disenchant", Zone::Hand);
    pool(state, P0, &[ManaColor::W], 1);
    cast(state, spell, &[Target::Object(aegis)]);
    pass_until(state, |state| zone(state, donor) == Zone::Battlefield);
    assert_eq!(zone(state, aegis), Zone::Graveyard);
    assert_eq!(state.stack.len(), 1);
    assert_eq!(state.stack[0].source, pending);
}

/// The Curie ability can resolve after the copy that lent it has ended, and
/// its copy still keeps Curie's trigger: the ability says so, whatever its
/// source shows by then (707.9a). P0's Curie exiles Baleful Strix and is a
/// copy of it. Saheeli's -2 makes that artifact a copy of Gurmag Angler, and
/// an Aegis that exiled P1's Curie makes it a copy of Curie, so it has the
/// ability again. It activates it, exiling Myr Enforcer, and P0 answers by
/// destroying the Aegis: P1's Curie returns, and the creature is Saheeli's
/// artifact Gurmag Angler with the ability still on the stack. The ability
/// resolves and renews the earlier copy over Saheeli's: a Myr Enforcer, the
/// newest copy on it, with the trigger. It attacks before cleanup and P0
/// draws four. Cleanup ends Saheeli's copy beneath it, and on P0's next turn
/// it attacks again and P0 draws four. Destroyed, the card in the graveyard
/// is Curie, and both exiled cards stay exiled.
#[test]
fn curie_copy_renewed_by_an_ability_whose_aegis_copy_ended_first_keeps_curies_trigger() {
    let (mut state, host) = with_creature(CURIE);
    let who = identity(&state, host);
    let own = stored_form(&state, host);
    let strix = put(&mut state, P0, "Baleful Strix", Zone::Battlefield);
    let enforcer = put(&mut state, P0, "Myr Enforcer", Zone::Battlefield);
    let angler = put(&mut state, P0, "Gurmag Angler", Zone::Battlefield);
    let other = put(&mut state, P1, CURIE, Zone::Battlefield);
    let aegis = aegis_exiling(&mut state, other);
    let saheeli = cast_saheeli(&mut state);
    activate_curie_ability_exiling(&mut state, host, strix);
    settled(&mut state);
    let when = "as the copy of the exiled Baleful Strix";
    assert_form(&state, host, "Baleful Strix", true, when);
    let as_angler = copy_angler(&mut state, saheeli, host, angler);
    equip(&mut state, aegis, host);
    assert_form(&state, host, CURIE, true, "as the Aegis's copy");
    // The Myr Enforcer is the only other nontoken artifact creature P0 still
    // controls, so it is the one exiled.
    activate_curie_ability_exiling(&mut state, host, enforcer);
    disenchant_aegis_in_response(&mut state, aegis, other);
    let when = "with the ability on the stack, after the Aegis left";
    assert_eq!(named(&state, P1, CURIE), vec![other], "{when}");
    assert_form(&state, host, "Gurmag Angler", true, when);
    assert_eq!(stored_form(&state, host), as_angler, "{when}");
    assert_eq!(identity(&state, host), who, "{when}");
    assert_eq!(zone(&state, enforcer), Zone::Exile, "{when}");
    settled(&mut state);
    let when = "as the copy of the exiled Myr Enforcer";
    assert_form(&state, host, "Myr Enforcer", true, when);
    assert_eq!(identity(&state, host), who, "{when}");
    let as_enforcer = stored_form(&state, host);
    assert_kept_trigger_draws(&mut state, host, 4, "before cleanup");
    through_cleanup(&mut state);
    let when = "after cleanup";
    assert_form(&state, host, "Myr Enforcer", true, when);
    assert_eq!(stored_form(&state, host), as_enforcer, "{when}");
    assert_eq!(identity(&state, host), who, "{when}");
    to_next_main(&mut state, P0);
    assert_kept_trigger_draws(&mut state, host, 4, "on P0's next turn");
    disenchant(&mut state, host);
    let when = "after it left";
    assert_eq!(stored_form(&state, host), own, "{when}");
    assert_eq!(zone(&state, strix), Zone::Exile, "{when}");
    assert_eq!(zone(&state, enforcer), Zone::Exile, "{when}");
    assert_eq!(named(&state, P1, CURIE), vec![other], "{when}");
}

/// The same answer to the first use of a borrowed ability (#1213). P0's
/// Llanowar Elves wears an Aegis that exiled P1's Curie and activates the
/// ability it borrowed, exiling Myr Enforcer. P0 destroys the Aegis in
/// response: Curie returns and the Elves is Llanowar Elves again, with the
/// ability still on the stack. It resolves and the Elves is a copy of Myr
/// Enforcer with Curie's trigger, though it showed no Curie by then: it
/// attacks for 4 and P0 draws four. Destroyed, the card in the graveyard is
/// Llanowar Elves.
#[test]
fn curie_copy_made_by_an_ability_whose_aegis_copy_ended_first_keeps_curies_trigger() {
    let (mut state, elves) = with_creature("Llanowar Elves");
    let who = identity(&state, elves);
    let own = stored_form(&state, elves);
    let enforcer = put(&mut state, P0, "Myr Enforcer", Zone::Battlefield);
    let curie = put(&mut state, P1, CURIE, Zone::Battlefield);
    let aegis = aegis_exiling(&mut state, curie);
    equip(&mut state, aegis, elves);
    assert_form(&state, elves, CURIE, true, "as the Aegis's copy");
    activate_curie_ability_exiling(&mut state, elves, enforcer);
    disenchant_aegis_in_response(&mut state, aegis, curie);
    let when = "with the ability on the stack, after the Aegis left";
    assert_eq!(named(&state, P1, CURIE), vec![curie], "{when}");
    assert_form(&state, elves, "Llanowar Elves", false, when);
    assert_eq!(stored_form(&state, elves), own, "{when}");
    assert_eq!(identity(&state, elves), who, "{when}");
    assert_eq!(zone(&state, enforcer), Zone::Exile, "{when}");
    settled(&mut state);
    let when = "as the copy of the exiled Myr Enforcer";
    assert_form(&state, elves, "Myr Enforcer", true, when);
    assert_eq!(identity(&state, elves), who, "{when}");
    assert_kept_trigger_draws(&mut state, elves, 4, when);
    assert_form(&state, elves, "Myr Enforcer", true, "after combat");
    assert_eq!(named(&state, P1, CURIE), vec![curie], "after combat");
    disenchant(&mut state, elves);
    assert_elves_card_in_graveyard(&state, elves, enforcer, who, &own, "after the Elves left");
}

/// The same position, answered by flickering the Elves with Ephemerate
/// instead: it leaves and returns as a new object (400.7) while the ability
/// is on the stack. The ability's source was the Elves that left, so it
/// resolves without making the returned Elves a copy. That one is Llanowar
/// Elves, also after cleanup, the Myr Enforcer stays exiled, and the Aegis
/// stays on the battlefield unattached, still keeping Curie exiled.
#[test]
fn curie_ability_resolving_after_its_source_left_and_returned_copies_nothing() {
    let (mut state, elves) = with_creature("Llanowar Elves");
    let who = identity(&state, elves);
    let own = stored_form(&state, elves);
    let enforcer = put(&mut state, P0, "Myr Enforcer", Zone::Battlefield);
    let curie = put(&mut state, P1, CURIE, Zone::Battlefield);
    let aegis = aegis_exiling(&mut state, curie);
    equip(&mut state, aegis, elves);
    assert_form(&state, elves, CURIE, true, "as the Aegis's copy");
    activate_curie_ability_exiling(&mut state, elves, enforcer);
    let flicker = put(&mut state, P0, "Ephemerate", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::W], 0);
    cast(&mut state, flicker, &[Target::Object(elves)]);
    pass_until(&mut state, |state| {
        zone(state, elves) == Zone::Battlefield && identity(state, elves).3 != who.3
    });
    assert_eq!(state.stack.len(), 1, "the ability is still on the stack");
    assert_eq!(state.stack[0].source, elves);
    let back = identity(&state, elves);
    assert_eq!((back.0, back.1, back.2), (who.0, who.1, who.2));
    settled(&mut state);
    let check = |state: &GameState, when: &str| {
        assert_form(state, elves, "Llanowar Elves", false, when);
        assert_eq!(stored_form(state, elves), own, "{when}");
        assert_eq!(identity(state, elves), back, "{when}");
        assert_eq!(zone(state, enforcer), Zone::Exile, "{when}");
        assert!(named(state, P0, "Myr Enforcer").is_empty(), "{when}");
        assert_eq!(zone(state, aegis), Zone::Battlefield, "{when}");
        assert_eq!(equipped_creature(state, aegis), None, "{when}");
        assert_eq!(zone(state, curie), Zone::Exile, "{when}");
    };
    check(&state, "after the ability resolved");
    through_cleanup(&mut state);
    check(&state, "after cleanup");
}

/// P0's Curie under three copy effects at once, oldest first: the copy of
/// Baleful Strix its own ability made it, Saheeli's copy of Gurmag Angler
/// and the copy of an Aegis that exiled P1's Curie.
struct CurieUnderThreeCopies {
    state: GameState,
    host: ObjectId,
    aegis: ObjectId,
    /// P0's Gurmag Angler, the card Saheeli's copy copies.
    angler: ObjectId,
    /// P0's Baleful Strix, exiled to pay for the ability.
    strix: ObjectId,
    /// P1's Curie, exiled with the Aegis.
    other: ObjectId,
    /// The host's owner, controller, token status and incarnation from
    /// before any copy.
    who: Identity,
    /// The host's stored form before any copy.
    own: Form,
    /// The form Saheeli's copy gives the host.
    as_angler: Form,
}

/// Puts P0's Curie under those three copies in P0's first main phase, the
/// position the renewal test above reaches before its second activation. The
/// host shows the newest copy, so it is a Curie and has Curie's trigger. The
/// trigger its own copy kept is beneath Saheeli's copy (707.9a, 613.7): once
/// the Aegis's copy ends, the host is Saheeli's artifact Gurmag Angler and
/// has no trigger of Curie's.
fn curie_under_its_own_copy_saheelis_copy_and_an_aegis_copy() -> CurieUnderThreeCopies {
    let (mut state, host) = with_creature(CURIE);
    let who = identity(&state, host);
    let own = stored_form(&state, host);
    let strix = put(&mut state, P0, "Baleful Strix", Zone::Battlefield);
    let angler = put(&mut state, P0, "Gurmag Angler", Zone::Battlefield);
    let other = put(&mut state, P1, CURIE, Zone::Battlefield);
    let aegis = aegis_exiling(&mut state, other);
    let saheeli = cast_saheeli(&mut state);
    // The Baleful Strix is the only other nontoken artifact creature P0
    // controls, so it is the one exiled.
    activate_curie_ability_exiling(&mut state, host, strix);
    settled(&mut state);
    let when = "as the copy of the exiled Baleful Strix";
    assert_form(&state, host, "Baleful Strix", true, when);
    let as_angler = copy_angler(&mut state, saheeli, host, angler);
    equip(&mut state, aegis, host);
    let when = "as the Aegis's copy";
    assert_eq!(zone(&state, other), Zone::Exile, "{when}");
    assert_form(&state, host, CURIE, true, when);
    assert_eq!(identity(&state, host), who, "{when}");
    assert!(state.active_player == P0 && state.step == Step::Main1);
    CurieUnderThreeCopies {
        state,
        host,
        aegis,
        angler,
        strix,
        other,
        who,
        own,
        as_angler,
    }
}

/// P0 attacks with `creature` alone and it is not blocked. The game stops in
/// the combat damage step with the damage dealt, nothing drawn and P0
/// holding priority: the trigger `creature` has from Curie is the one item
/// on the stack.
fn attack_holding_curies_trigger(state: &mut GameState, creature: ObjectId) {
    use mtg_kernel::state::StackItemKind;

    let power = engine::effective_power(state, creature);
    let life_before = life(state, P1);
    let hand_before = state.players[P0.index()].hand.len();
    pass_until(state, |state| state.step == Step::DeclareAttackers);
    act(state, Action::DeclareAttackers(vec![creature]));
    pass_until(state, |state| !state.stack.is_empty());
    let decision = next(state);
    assert!(
        matches!(decision, Decision::CastSpellOrPass { player: P0, .. }),
        "{decision:?}"
    );
    assert!(state.step == Step::CombatDamage);
    assert_eq!(life(state, P1), life_before - power);
    assert_eq!(state.players[P0.index()].hand.len(), hand_before);
    assert_eq!(state.stack.len(), 1);
    assert_eq!(state.stack[0].source, creature);
    assert_eq!(state.stack[0].kind, StackItemKind::TriggeredAbility);
}

/// The base power each record of a Curie departure in the history holds,
/// oldest first: the last known information a Curie draw counts once its
/// source has left the battlefield.
fn curie_departure_powers(state: &GameState) -> Vec<u64> {
    let save = serde_json::to_value(state).unwrap();
    save["engine"]["event_history"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|entry| {
            entry["EternalOwnedDrawV1"]["journal"]["CurieDeparture"]["power"].as_u64()
        })
        .collect()
}

/// A draw that Curie's trigger owes still counts its cards when its source
/// has left the battlefield showing another card. P0's Curie attacks under
/// those three copies as a Curie and deals 1. With the trigger on the stack
/// P0 destroys the Aegis: P1's Curie returns and the attacker is Saheeli's
/// artifact Gurmag Angler. Before the trigger resolves, P0 destroys that
/// artifact too. The card in the graveyard is Curie, and the trigger draws
/// five: the base power its source had as it left (the Gurmag Angler's), not
/// the 1 damage it dealt and not the base power of the Curie it was then.
#[test]
fn curie_trigger_whose_source_left_as_saheelis_copy_draws_its_last_base_power() {
    let CurieUnderThreeCopies {
        mut state,
        host,
        aegis,
        strix,
        other,
        who,
        own,
        as_angler,
        ..
    } = curie_under_its_own_copy_saheelis_copy_and_an_aegis_copy();
    assert_eq!(engine::effective_base_power(&state, host), Some(1));
    let life_before = life(&state, P1);
    let hand_before = state.players[P0.index()].hand.len();
    attack_holding_curies_trigger(&mut state, host);
    let trigger = state.stack[0].v4.stack_item_id;
    disenchant_aegis_in_response(&mut state, aegis, other);
    let when = "with the trigger on the stack, after the Aegis left";
    assert_eq!(named(&state, P1, CURIE), vec![other], "{when}");
    assert_form(&state, host, "Gurmag Angler", true, when);
    assert_eq!(stored_form(&state, host), as_angler, "{when}");
    assert_eq!(identity(&state, host), who, "{when}");
    assert_eq!(
        engine::effective_base_power(&state, host),
        Some(5),
        "{when}"
    );
    assert_eq!(state.stack[0].v4.stack_item_id, trigger, "{when}");
    assert!(curie_departure_powers(&state).is_empty(), "{when}");
    // Saheeli's copy makes the Gurmag Angler an artifact, so Disenchant can
    // destroy it.
    let spell = put(&mut state, P0, "Disenchant", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::W], 1);
    cast(&mut state, spell, &[Target::Object(host)]);
    pass_until(&mut state, |state| zone(state, host) == Zone::Graveyard);
    let when = "with the trigger on the stack, after its source left";
    assert_eq!(stored_form(&state, host), own, "{when}");
    let card = state.objects.get(host);
    assert_eq!((card.owner, card.v4.is_token), (who.0, who.2), "{when}");
    assert_eq!(state.stack.len(), 1, "{when}");
    assert_eq!(state.stack[0].source, host, "{when}");
    assert_eq!(state.stack[0].v4.stack_item_id, trigger, "{when}");
    assert_eq!(state.players[P0.index()].hand.len(), hand_before, "{when}");
    settled(&mut state);
    let when = "after the trigger resolved";
    assert_eq!(
        state.players[P0.index()].hand.len(),
        hand_before + 5,
        "{when}"
    );
    assert_eq!(life(&state, P1), life_before - 1, "{when}");
    assert_eq!(curie_departure_powers(&state), [5], "{when}");
    assert_eq!(zone(&state, host), Zone::Graveyard, "{when}");
    assert_eq!(stored_form(&state, host), own, "{when}");
    assert_eq!(zone(&state, strix), Zone::Exile, "{when}");
    assert_eq!(named(&state, P1, CURIE), vec![other], "{when}");
}

/// The same draw when its source leaves as one of several permanents moved
/// at once. With the trigger on the stack and the Aegis destroyed, P0 casts
/// Echoing Truth on the Gurmag Angler that Saheeli's copy copies. The
/// attacker has that name, so both return to P0's hand together, the
/// attacker second. The card that returns for it is Curie, and the trigger
/// draws five.
#[test]
fn curie_trigger_whose_source_left_with_its_namesake_draws_its_last_base_power() {
    let CurieUnderThreeCopies {
        mut state,
        host,
        aegis,
        angler,
        other,
        own,
        as_angler,
        ..
    } = curie_under_its_own_copy_saheelis_copy_and_an_aegis_copy();
    let life_before = life(&state, P1);
    let hand_before = state.players[P0.index()].hand.len();
    attack_holding_curies_trigger(&mut state, host);
    let trigger = state.stack[0].v4.stack_item_id;
    disenchant_aegis_in_response(&mut state, aegis, other);
    let when = "with the trigger on the stack, after the Aegis left";
    assert_form(&state, host, "Gurmag Angler", true, when);
    assert_eq!(stored_form(&state, host), as_angler, "{when}");
    assert_eq!(
        engine::effective_base_power(&state, host),
        Some(5),
        "{when}"
    );
    let truth = put(&mut state, P0, "Echoing Truth", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::U], 1);
    cast(&mut state, truth, &[Target::Object(angler)]);
    pass_until(&mut state, |state| zone(state, host) == Zone::Hand);
    let when = "with the trigger on the stack, after both returned";
    let returned = state
        .engine
        .event_history
        .iter()
        .filter_map(|entry| match entry {
            event::CommittedEvent::ZoneChange {
                object,
                from: Zone::Battlefield,
                to: Zone::Hand,
                ..
            } => Some(*object),
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(returned, [angler, host], "{when}");
    assert!(hand_contains(&state, P0, angler), "{when}");
    assert!(hand_contains(&state, P0, host), "{when}");
    assert_eq!(stored_form(&state, host), own, "{when}");
    assert_eq!(state.stack.len(), 1, "{when}");
    assert_eq!(state.stack[0].source, host, "{when}");
    assert_eq!(state.stack[0].v4.stack_item_id, trigger, "{when}");
    assert_eq!(
        state.players[P0.index()].hand.len(),
        hand_before + 2,
        "{when}"
    );
    settled(&mut state);
    let when = "after the trigger resolved";
    assert_eq!(
        state.players[P0.index()].hand.len(),
        hand_before + 7,
        "{when}"
    );
    assert_eq!(life(&state, P1), life_before - 1, "{when}");
    assert_eq!(curie_departure_powers(&state), [5], "{when}");
    assert_eq!(stored_form(&state, host), own, "{when}");
}

/// A draw that has resolved waits for nothing. P0's Curie attacks under
/// those three copies as a Curie, deals 1, and its trigger draws one. P0
/// then destroys the Aegis and, after it, the creature, by now Saheeli's
/// artifact Gurmag Angler. No Curie draw can count that creature's last base
/// power, so its departure records none: the place right after its move in
/// the history stays free for a record another card's ability may need.
#[test]
fn curie_trigger_that_resolved_records_nothing_when_its_source_leaves_as_saheelis_copy() {
    let CurieUnderThreeCopies {
        mut state,
        host,
        aegis,
        other,
        own,
        as_angler,
        ..
    } = curie_under_its_own_copy_saheelis_copy_and_an_aegis_copy();
    assert_kept_trigger_draws(&mut state, host, 1, "as the Aegis's copy");
    assert_form(&state, host, CURIE, true, "after combat");
    disenchant(&mut state, aegis);
    let when = "after the Aegis left";
    assert_eq!(named(&state, P1, CURIE), vec![other], "{when}");
    assert_form(&state, host, "Gurmag Angler", true, when);
    assert_eq!(stored_form(&state, host), as_angler, "{when}");
    let hand_before = state.players[P0.index()].hand.len();
    disenchant(&mut state, host);
    let when = "after it left";
    assert_eq!(stored_form(&state, host), own, "{when}");
    assert_eq!(state.players[P0.index()].hand.len(), hand_before, "{when}");
    assert!(curie_departure_powers(&state).is_empty(), "{when}");
}

/// Trample and deathtouch put the draw and the death in the same checkpoint.
/// The stack is still empty when both creatures die. Curie's trigger must
/// count the Dreadnought's base power, not the damage that got through.
#[test]
fn curie_dying_in_combat_records_its_power_before_the_draw_reaches_the_stack() {
    let mut state = plains();
    let curie = put(&mut state, P0, CURIE, Zone::Battlefield);
    let dreadnought = put(&mut state, P0, "Phyrexian Dreadnought", Zone::Battlefield);
    let strix = put(&mut state, P1, "Baleful Strix", Zone::Battlefield);
    activate_curie_ability_exiling(&mut state, curie, dreadnought);
    settled(&mut state);
    assert_eq!(power_toughness(&state, curie), (12, 12));
    assert!(keyword(&state, curie, Keywords::TRAMPLE));
    assert!(keyword(&state, strix, Keywords::DEATHTOUCH));

    let hand = state.players[P0.index()].hand.len();
    let before = life(&state, P1);
    attack_with(&mut state, vec![curie], |_, choice| match choice {
        Decision::DeclareBlockers { .. } => Some(Action::DeclareBlockers(vec![(strix, curie)])),
        // Assign one lethal damage to the Strix and the remaining eleven to P1.
        Decision::ChooseCombatDamageRange { .. } => {
            Some(Action::ChooseCombatDamageRange { upper_half: false })
        }
        _ => None,
    });
    assert_eq!(life(&state, P1), before - 11);
    assert_eq!(zone(&state, strix), Zone::Graveyard);
    assert_eq!(zone(&state, curie), Zone::Graveyard);
    assert_eq!(state.objects.get(curie).card_def, id(CURIE));
    assert_eq!(curie_departure_powers(&state), [12]);
    assert_eq!(state.players[P0.index()].hand.len(), hand + 12);
}

/// The Aegis gives Absorbing Man a legal target, but the physical card
/// is in exile. Only the creature wearing the Aegis can trigger.
#[test]
fn an_exiled_absorbing_man_does_not_trigger_alongside_its_copy() {
    for attached in [false, true] {
        let mut state = plains();
        let man = put(&mut state, P0, "Absorbing Man", Zone::Battlefield);
        let host = put(&mut state, P0, "Llanowar Elves", Zone::Battlefield);
        let aegis = aegis_exiling(&mut state, man);
        if attached {
            equip(&mut state, aegis, host);
            assert_eq!(named(&state, P0, "Absorbing Man"), [host]);
        }
        through_cleanup(&mut state);
        pass_until(&mut state, |s| {
            s.active_player == P0 && s.step == Step::Main1
        });
        assert_eq!(zone(&state, man), Zone::Exile);
        assert_eq!(zone(&state, aegis), Zone::Battlefield);
        let decision = next(&mut state);
        if attached {
            assert!(
                matches!(&decision,
                    Decision::ChooseTargets { spell, legal_targets, .. }
                        if *spell == host && legal_targets.contains(&Target::Object(aegis))
                ),
                "{decision:?}"
            );
        } else {
            assert!(
                matches!(decision, Decision::CastSpellOrPass { player: P0, .. }),
                "{decision:?}"
            );
            assert!(state.stack.is_empty() && state.engine.pending_triggers.is_empty());
        }
    }
}

/// Minsc's damage needs the history entry immediately after the source's move.
/// A resolved draw from an earlier turn has no claim on that entry, even
/// though the same permanent still has a copy record with Curie's grant.
#[test]
fn resolved_curie_draw_leaves_the_departure_entry_for_minsc_and_boo() {
    const MINSC: &str = "Minsc & Boo, Timeless Heroes";
    let mut state = plains();
    let host = put(&mut state, P0, MINSC, Zone::Hand);
    pool(&mut state, P0, &[ManaColor::R, ManaColor::G], 2);
    cast(&mut state, host, &[]);
    settle_option(&mut state, 1);
    let [boo] = named(&state, P0, "Boo Token").try_into().unwrap();
    let who = identity(&state, host);
    to_next_main(&mut state, P0);
    assert_eq!(loyalty(&state, host), Some(3));

    // Lattice makes both the planeswalker and Absorbing Man artifacts.
    let lattice = put(&mut state, P0, "Mycosynth Lattice", Zone::Hand);
    pool(&mut state, P0, &[], 6);
    cast(&mut state, lattice, &[]);
    settled(&mut state);
    let donor = put(&mut state, P1, CURIE, Zone::Battlefield);
    let aegis = aegis_exiling(&mut state, donor);
    let saheeli = cast_saheeli(&mut state);
    let strix = put(&mut state, P0, "Baleful Strix", Zone::Battlefield);
    let man = put(&mut state, P0, "Absorbing Man", Zone::Battlefield);
    saheeli_copies(&mut state, saheeli, host, strix);
    equip(&mut state, aegis, host);
    assert_eq!(named(&state, P0, CURIE), [host]);
    activate_curie_ability_exiling(&mut state, host, man);
    settled(&mut state);
    assert_eq!(named(&state, P0, "Absorbing Man"), [host]);
    assert_kept_trigger_draws(&mut state, host, 4, "as Absorbing Man");

    // End both lower copies. On P0's next turn Absorbing Man copies P1's
    // artifact planeswalker. The three loyalty counters are still P0's.
    through_cleanup(&mut state);
    let other = put(&mut state, P1, MINSC, Zone::Hand);
    pool(&mut state, P1, &[ManaColor::R, ManaColor::G], 2);
    cast(&mut state, other, &[]);
    settle_option(&mut state, 0);
    act(&mut state, Action::Pass);
    disenchant(&mut state, aegis);
    assert_eq!(named(&state, P1, CURIE), [donor]);
    assert_eq!(named(&state, P0, "Absorbing Man"), [host]);
    pass_until(&mut state, |s| {
        s.active_player == P0 && s.step == Step::Main1
    });
    let decision = next(&mut state);
    assert!(
        matches!(&decision, Decision::ChooseTargets { spell, .. } if *spell == host),
        "{decision:?}"
    );
    choose_target(&mut state, Target::Object(other));
    settled(&mut state);
    assert_eq!(identity(&state, host), who);
    assert_eq!(named(&state, P0, MINSC), [host]);
    assert_eq!(loyalty(&state, host), Some(3));

    // The activation is staged until the next decision pays its cost.
    // Hold priority with the -2 on the stack, then remove the source.
    activate(&mut state, host, 1, &[]);
    let decision = next(&mut state);
    assert!(
        matches!(decision, Decision::CastSpellOrPass { player: P0, .. }),
        "{decision:?}"
    );
    assert_eq!(state.stack.len(), 1);
    assert_eq!(
        state.stack[0].kind,
        mtg_kernel::state::StackItemKind::ActivatedAbility
    );
    assert_eq!(state.stack[0].source, host);
    let activation = state.stack[0].v4.stack_item_id;
    assert_eq!(loyalty(&state, host), Some(1));
    let removal = put(&mut state, P0, "Disenchant", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::W], 1);
    cast(&mut state, removal, &[Target::Object(host)]);
    pass_until(&mut state, |s| zone(s, host) == Zone::Graveyard);
    assert_eq!(state.stack.len(), 1);
    assert_eq!(state.stack[0].source, host);
    assert_eq!(state.stack[0].v4.stack_item_id, activation);
    let hand = state.players[P0.index()].hand.len();
    let before = life(&state, P1);
    assert!(matches!(
        settle(&mut state),
        Some(Decision::ChooseEffectTargets { .. })
    ));
    choose_target(&mut state, Target::Object(boo));
    choose_target(&mut state, Target::Player(P1));
    settled(&mut state);
    assert_eq!(life(&state, P1), before - 1);
    assert_eq!(state.players[P0.index()].hand.len(), hand + 1);
    assert!(curie_departure_powers(&state).is_empty());
    let at = state
        .engine
        .event_history
        .iter()
        .position(|entry| {
            matches!(entry, event::CommittedEvent::ZoneChange {
            object, from: Zone::Battlefield, to: Zone::Graveyard, ..
        } if *object == host)
        })
        .unwrap();
    let save = serde_json::to_value(&state).unwrap();
    let next_entry = &save["engine"]["event_history"][at + 1];
    assert_eq!(
        next_entry["EternalOwnedDrawV1"]["journal"]["MinscDeparture"]["at"],
        at
    );
}

/// What P0 could target with Disenchant now, tried on a copy of `state`.
fn disenchant_targets(state: &GameState) -> Vec<Target> {
    let mut probe = state.clone();
    let spell = put(&mut probe, P0, "Disenchant", Zone::Hand);
    pool(&mut probe, P0, &[ManaColor::W], 1);
    cast_targets(&probe, spell)
}

/// P0's artifact creature `host` becomes Saheeli's artifact copy of Gurmag
/// Angler and then the copy of an Aegis that exiled P1's Llanowar Elves, a
/// card that is no artifact. Every "an artifact in addition" on `host` is an
/// exception of a copy effect beneath the Aegis's (707.9b): Saheeli's, and
/// the one that made `host` when it is a token. The Aegis's newer copy
/// overwrites it with the rest of those values (613.7), so `host` is a plain
/// Llanowar Elves, which Disenchant cannot target. Returns the Aegis, the
/// exiled Elves and the form Saheeli's copy gave `host`.
fn elves_copy_above_saheelis_copy(
    state: &mut GameState,
    host: ObjectId,
) -> (ObjectId, ObjectId, Form) {
    let angler = put(state, P0, "Gurmag Angler", Zone::Battlefield);
    let elves = put(state, P1, "Llanowar Elves", Zone::Battlefield);
    let aegis = aegis_exiling(state, elves);
    let saheeli = cast_saheeli(state);
    let as_angler = copy_angler(state, saheeli, host, angler);
    equip(state, aegis, host);
    assert_eq!(zone(state, elves), Zone::Exile);
    let when = "as the Aegis's copy";
    assert_form(state, host, "Llanowar Elves", false, when);
    let targets = disenchant_targets(state);
    assert!(targets.contains(&Target::Object(aegis)), "{targets:?}");
    assert!(!targets.contains(&Target::Object(host)), "{targets:?}");
    (aegis, elves, as_angler)
}

/// That position with P0's Baleful Strix, an artifact by its own card, as the
/// host. Returns the state, the Strix, the Aegis, the exiled Elves, the
/// Strix's own form and the form Saheeli's copy gave it.
fn strix_as_elves_above_saheelis_copy() -> (GameState, ObjectId, ObjectId, ObjectId, Form, Form) {
    let (mut state, strix) = with_creature("Baleful Strix");
    let own = stored_form(&state, strix);
    let (aegis, elves, as_angler) = elves_copy_above_saheelis_copy(&mut state, strix);
    (state, strix, aegis, elves, own, as_angler)
}

/// Destroying that Aegis ends its copy only. Saheeli's copy shows again with
/// its own exception, so the Strix is the artifact Gurmag Angler until
/// cleanup and Baleful Strix from then on.
#[test]
fn aegis_copy_of_a_nonartifact_above_saheelis_copy_is_no_artifact_while_it_lasts() {
    let (mut state, strix, aegis, elves, own, as_angler) = strix_as_elves_above_saheelis_copy();
    disenchant(&mut state, aegis);
    let when = "after the Aegis left";
    assert_eq!(named(&state, P1, "Llanowar Elves"), vec![elves], "{when}");
    assert_form(&state, strix, "Gurmag Angler", true, when);
    assert_eq!(stored_form(&state, strix), as_angler, "{when}");
    through_cleanup(&mut state);
    assert_form(&state, strix, "Baleful Strix", true, "after cleanup");
    assert_eq!(stored_form(&state, strix), own, "after cleanup");
}

/// Cleanup ends Saheeli's copy beneath that Aegis. The Strix stays the plain
/// Llanowar Elves for as long as the Aegis stays attached and is Baleful
/// Strix, an artifact by its own card, once the Aegis leaves.
#[test]
fn aegis_copy_of_a_nonartifact_stays_no_artifact_when_saheelis_copy_ends_beneath_it() {
    let (mut state, strix, aegis, elves, own, _) = strix_as_elves_above_saheelis_copy();
    through_cleanup(&mut state);
    let when = "after cleanup";
    assert_eq!(equipped_creature(&state, aegis), Some(strix), "{when}");
    assert_eq!(zone(&state, elves), Zone::Exile, "{when}");
    assert_form(&state, strix, "Llanowar Elves", false, when);
    to_next_main(&mut state, P0);
    disenchant(&mut state, aegis);
    let when = "after the Aegis left";
    assert_eq!(named(&state, P1, "Llanowar Elves"), vec![elves], "{when}");
    assert_form(&state, strix, "Baleful Strix", true, when);
    assert_eq!(stored_form(&state, strix), own, "{when}");
}

/// A genuine Vaultborn Tyrant token is an artifact only through the copy
/// effect that made it. As Saheeli's copy of Gurmag Angler and then the
/// Aegis's copy of Llanowar Elves it is a plain Llanowar Elves, no artifact,
/// for as long as the Aegis stays attached: while Saheeli's copy lasts
/// beneath the Aegis's, and after cleanup has ended that copy. It has its own
/// token form again, an artifact, once the Aegis leaves. It is the same token
/// of P0's throughout.
#[test]
fn vaultborn_token_under_a_newer_aegis_copy_of_a_nonartifact_is_no_artifact_while_it_lasts() {
    let (mut state, token) = vaultborn_artifact_token();
    let who = identity(&state, token);
    let own = stored_form(&state, token);
    let (aegis, elves, _) = elves_copy_above_saheelis_copy(&mut state, token);
    assert_eq!(identity(&state, token), who, "under both copies");
    through_cleanup(&mut state);
    let when = "after cleanup";
    assert_eq!(equipped_creature(&state, aegis), Some(token), "{when}");
    assert_eq!(zone(&state, elves), Zone::Exile, "{when}");
    assert_form(&state, token, "Llanowar Elves", false, when);
    assert_eq!(identity(&state, token), who, "{when}");
    to_next_main(&mut state, P0);
    disenchant(&mut state, aegis);
    let when = "after the Aegis left";
    assert_eq!(named(&state, P1, "Llanowar Elves"), vec![elves], "{when}");
    assert_eq!(stored_form(&state, token), own, "{when}");
    assert_eq!(identity(&state, token), who, "{when}");
    assert_vaultborn_token(&state, token, when);
}

/// P0 casts Phantasmal Image and has it enter as a copy of `creature`. The
/// Image's choice numbers the creatures on the battlefield from 1, P0's
/// first and each side's in battlefield order, after option 0, which
/// declines the copy. Returns the Image.
fn image_copying(state: &mut GameState, creature: ObjectId) -> ObjectId {
    let image = put(state, P0, "Phantasmal Image", Zone::Hand);
    pool(state, P0, &[ManaColor::U], 1);
    cast(state, image, &[]);
    let mut choices = 0;
    settle_with(state, |state, decision| match decision {
        Decision::ChooseEffectOption {
            source,
            option_count,
            ..
        } if source == image => {
            let creatures: Vec<ObjectId> = [P0, P1]
                .into_iter()
                .flat_map(|seat| state.players[seat.index()].battlefield.iter().copied())
                .filter(|&object| object != image && has_type(state, object, CardType::Creature))
                .collect();
            assert_eq!(usize::from(option_count), creatures.len() + 1);
            let place = creatures.iter().position(|&object| object == creature);
            let place = place.expect("the creature to copy is on the battlefield");
            choices += 1;
            Action::ChooseEffectOption(u16::try_from(place + 1).unwrap())
        }
        other => panic!("unexpected choice: {other:?}"),
    });
    assert_eq!(choices, 1);
    assert_eq!(zone(state, image), Zone::Battlefield);
    image
}

/// A copy made of the Strix while the Aegis's copy shows has the values of
/// that copy alone (707.2). Phantasmal Image entering as a copy of the Strix
/// is a Llanowar Elves and an Illusion, and no artifact: Saheeli's "an
/// artifact in addition" lies beneath the Aegis's copy. The Image stays that
/// when the Aegis leaves and the Strix is Saheeli's artifact Gurmag Angler
/// again. Neither permanent changes owner, controller or incarnation.
#[test]
fn phantasmal_image_copying_an_aegis_copy_above_saheelis_copy_is_no_artifact() {
    let (mut state, strix, aegis, elves, _, as_angler) = strix_as_elves_above_saheelis_copy();
    let strix_is = identity(&state, strix);
    let image = image_copying(&mut state, strix);
    let image_is = identity(&state, image);
    assert_eq!((image_is.0, image_is.1, image_is.2), (P0, P0, false));
    let check_image = |state: &GameState, when: &str| {
        assert_form(state, image, "Llanowar Elves", false, when);
        assert!(has_subtype(state, image, Subtype::Elf), "{when}");
        assert!(has_subtype(state, image, Subtype::Illusion), "{when}");
        assert_eq!(identity(state, image), image_is, "{when}");
        assert_eq!(identity(state, strix), strix_is, "{when}");
    };
    let when = "as Phantasmal Image's copy";
    check_image(&state, when);
    assert_eq!(equipped_creature(&state, aegis), Some(strix), "{when}");
    assert_form(&state, strix, "Llanowar Elves", false, when);
    disenchant(&mut state, aegis);
    let when = "after the Aegis left";
    assert_eq!(named(&state, P1, "Llanowar Elves"), vec![elves], "{when}");
    assert_form(&state, strix, "Gurmag Angler", true, when);
    assert_eq!(stored_form(&state, strix), as_angler, "{when}");
    check_image(&state, when);
}
