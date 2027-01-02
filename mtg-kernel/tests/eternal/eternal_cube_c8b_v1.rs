//! Vintage Cube wave C8b: native rules and public-session tests for the
//! Wave C8B Vintage Cube cards.
#![cfg(feature = "eternal-fixtures")]
#![allow(dead_code, unused_imports)]

#[path = "eternal_cube_c8b_v1/animation.rs"]
mod animation;
#[path = "eternal_cube_c8b_v1/metamorph_copy.rs"]
mod metamorph_copy;

use crate::eternal_catalog_v1::{play_observed, Policy};
use mtg_kernel::card_def::{
    card_id_by_name, mana_color_mask, mana_colors_mask, CardCapability, CardDef, CardType,
    Keywords, Subtype, Supertype, TargetSpec, CARD_DEFS,
};
use mtg_kernel::engine::{self, Action, Decision, OptionalCostChoice};
use mtg_kernel::eternal_cards_v1::EternalStateV1;
use mtg_kernel::eternal_cube_c8b_v1::C8bStateV1;
use mtg_kernel::event::{self, CommittedEvent, ProposedEvent};
use mtg_kernel::ids::{ObjectId, PlayerId};
use mtg_kernel::limited_session_v1::{CustomCardCountV1, CustomDeckV1};
use mtg_kernel::mana::ManaColor;
use mtg_kernel::planeswalker_v1::loyalty;
use mtg_kernel::state::{GameObject, GameState, ObjectStateV4, Step, Target, Zone};
use serde_json::Value;
use std::hash::{Hash, Hasher};

#[path = "eternal_cube_c8b_v1/saga_return.rs"]
mod saga_return;

const P0: PlayerId = PlayerId::P0;
const P1: PlayerId = PlayerId::P1;

#[path = "eternal_cube_c8b_v1/moon_land_sides.rs"]
mod moon_land_sides;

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

#[path = "eternal_cube_c8b_v1/image_entry.rs"]
mod image_entry;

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

/// `actor` controls Summon: Bahamut at two lore counters with Springheart
/// Nantuko attached, and pays for a copy of it as a land enters. Chapter I of
/// the token can destroy the opponent's Sol Ring. Stop before choosing to pay.
fn nantuko_landfall(state: &mut GameState, actor: PlayerId) -> (ObjectId, ObjectId) {
    let bahamut = put(state, actor, "Summon: Bahamut", Zone::Battlefield);
    state.objects.get_mut(bahamut).counters.lore = 2;
    let ring = put(state, actor.opponent(), "Sol Ring", Zone::Battlefield);
    let nantuko = put(state, actor, "Springheart Nantuko", Zone::Hand);
    pool(state, actor, &[ManaColor::G], 1);
    cast_mode(state, nantuko, 1, &[Target::Object(bahamut)]);
    settled(state);
    pool(state, actor, &[ManaColor::G], 1);
    let forest = put(state, actor, "Forest", Zone::Hand);
    next(state);
    act(state, Action::PlayLand(forest));
    (bahamut, ring)
}

fn pay_for_bahamut_copy(state: &mut GameState, actor: PlayerId, ring: ObjectId) -> ObjectId {
    let mut chapter_prompts = 0;
    settle_with(state, |_, decision| match decision {
        Decision::ChooseEffectOption { .. } => Action::ChooseEffectOption(0),
        Decision::ChooseTargets { legal_targets, .. } => {
            assert!(legal_targets.contains(&Target::Object(ring)));
            chapter_prompts += 1;
            Action::ChooseTarget(Target::Object(ring))
        }
        other => first_answer(other),
    });
    assert_eq!(chapter_prompts, 1, "the token's chapter I");
    assert_eq!(zone(state, ring), Zone::Graveyard);
    let tokens = named(state, actor, "Summon: Bahamut")
        .into_iter()
        .filter(|&object| state.objects.get(object).v4.is_token)
        .collect::<Vec<_>>();
    assert_eq!(tokens.len(), 1);
    tokens[0]
}

/// Fails on `main`: Springheart Nantuko creates its copy on a path of its
/// own, and the token has no counter. With it, chapters I to IV come on four
/// turns of its controller in a row (715.3a, 715.3c). Then the token is
/// sacrificed and stays gone (715.4).
#[test]
fn issue1725_nantukos_copy_of_bahamut_plays_its_chapters_turn_after_turn_and_is_gone() {
    for actor in [P0, P1] {
        let mut state = plains();
        state.active_player = actor;
        state.priority_player = actor;
        let (bahamut, ring) = nantuko_landfall(&mut state, actor);
        let saved = reload(&state);
        for mut state in [state, saved] {
            let token = pay_for_bahamut_copy(&mut state, actor, ring);
            let lore =
                |state: &GameState, object: ObjectId| state.objects.get(object).counters.lore;
            let chapters = |state: &GameState| {
                state
                    .engine
                    .event_history
                    .iter()
                    .filter_map(|event| match event {
                        event::CommittedEvent::SagaChapter {
                            source, chapter, ..
                        } if *source == token => Some(*chapter),
                        _ => None,
                    })
                    .collect::<Vec<_>>()
            };
            assert_eq!(lore(&state, token), 1);
            assert_eq!(lore(&state, bahamut), 2, "the counters aren't copied");
            for chapter in 2..=4u8 {
                for player in [actor.opponent(), actor] {
                    run_until(
                        &mut state,
                        |state| {
                            state.active_player == player
                                && state.step == Step::Main1
                                && state.stack.is_empty()
                                && state.engine.pending_triggers.is_empty()
                        },
                        |_, decision| {
                            // Chapter II names no target.
                            matches!(decision, Decision::ChooseTargets { .. })
                                .then_some(Action::FinishEffectSelection)
                        },
                    );
                }
                assert_eq!(chapters(&state), (1..=chapter).collect::<Vec<_>>());
                let in_play = state.players[actor.index()].battlefield.contains(&token);
                assert_eq!(in_play, chapter < 4);
                if in_play {
                    assert_eq!(lore(&state, token), i16::from(chapter));
                }
            }
            to_next_main(&mut state, actor);
            assert!(named(&state, actor, "Summon: Bahamut").is_empty());
            assert_eq!(chapters(&state), [1, 2, 3, 4]);
        }
    }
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

// ---- The ward players see on a copy ----------------------------------------------------

/// The same game after a save and a load.
fn reload(state: &GameState) -> GameState {
    serde_json::from_slice(&serde_json::to_vec(state).unwrap()).unwrap()
}

/// The generic ward both players see on battlefield permanent `object`. The
/// game and its reloaded save must agree.
fn shown_ward(state: &GameState, object: ObjectId) -> u16 {
    use mtg_kernel::rl::observe_v2;
    use mtg_kernel::surface_v2::HarnessSurfaceV2;
    let loaded = reload(state);
    let mut shown = Vec::new();
    for state in [state, &loaded] {
        for viewer in [P0, P1] {
            let seen = observe_v2(state, &HarnessSurfaceV2::new(), viewer, 0).unwrap();
            let card = seen
                .projection
                .battlefield
                .iter()
                .flatten()
                .find(|card| card.stable.arena_id == object.0)
                .expect("on the battlefield");
            shown.push(card.characteristics.effective_keywords.ward_generic);
        }
    }
    assert!(shown.iter().all(|&ward| ward == shown[0]), "{shown:?}");
    shown[0]
}

fn main_phase_of(actor: PlayerId) -> GameState {
    let mut state = plains();
    state.active_player = actor;
    state.priority_player = actor;
    state
}

/// Saheeli's copy shows the ward of the card it copies, and at cleanup the
/// permanent shows its own again.
#[test]
fn cube_copies_saheeli_copy_shows_the_ward_of_its_card() {
    for actor in [P0, P1] {
        for (host, model, copied, own) in [
            ("Mind Stone", "Kappa Cannoneer", 4, 0),
            ("Kappa Cannoneer", "Llanowar Elves", 0, 4),
        ] {
            let mut state = main_phase_of(actor);
            let saheeli = put(&mut state, actor, "Saheeli, Sublime Artificer", Zone::Hand);
            pool(&mut state, actor, &[ManaColor::U, ManaColor::R], 1);
            cast(&mut state, saheeli, &[]);
            settled(&mut state);
            let host_id = put(&mut state, actor, host, Zone::Battlefield);
            let model_id = put(&mut state, actor, model, Zone::Battlefield);
            assert_eq!(shown_ward(&state, host_id), own, "{actor:?} {host}");
            saheeli_copies(&mut state, saheeli, host_id, model_id);
            assert_eq!(shown_ward(&state, host_id), copied, "{actor:?} {host}");
            pass_until(&mut state, |s| s.active_player != actor);
            assert_eq!(state.objects.get(host_id).card_def, id(host));
            assert_eq!(shown_ward(&state, host_id), own, "{actor:?} {host}");
        }
    }
}

/// Shifting Woodland shows Kappa Cannoneer's ward until end of turn.
#[test]
fn cube_copies_woodland_copy_shows_the_ward_of_its_card() {
    for actor in [P0, P1] {
        let mut state = main_phase_of(actor);
        let woodland = put(&mut state, actor, "Shifting Woodland", Zone::Battlefield);
        let kappa = put(&mut state, actor, "Kappa Cannoneer", Zone::Graveyard);
        put(&mut state, actor, "Lightning Bolt", Zone::Graveyard);
        put(&mut state, actor, "Island", Zone::Graveyard);
        assert_eq!(shown_ward(&state, woodland), 0);
        pool(&mut state, actor, &[ManaColor::G, ManaColor::G], 2);
        activate(&mut state, woodland, 0, &[Target::Object(kappa)]);
        settled(&mut state);
        assert_eq!(state.objects.get(woodland).card_def, id("Kappa Cannoneer"));
        assert_eq!(shown_ward(&state, woodland), 4, "{actor:?}");
        pass_until(&mut state, |s| s.active_player != actor);
        assert_eq!(
            state.objects.get(woodland).card_def,
            id("Shifting Woodland")
        );
        assert_eq!(shown_ward(&state, woodland), 0, "{actor:?}");
    }
}

/// Phantasmal Image and Phyrexian Metamorph, cast or returned from the
/// graveyard by Metamorphosis Fanatic, show the ward of the opponent's Kappa
/// Cannoneer. Back in hand, the card has none.
#[test]
fn cube_copies_entering_copy_shows_the_ward_of_its_card() {
    for actor in [P0, P1] {
        for (name, spell, color, colorless) in [
            ("Phantasmal Image", "Phantasmal Image", ManaColor::U, 0),
            (
                "Phyrexian Metamorph",
                "Phyrexian Metamorph",
                ManaColor::U,
                2,
            ),
            (
                "Phyrexian Metamorph",
                "Metamorphosis Fanatic",
                ManaColor::B,
                4,
            ),
        ] {
            let mut state = main_phase_of(actor);
            let kappa = put(
                &mut state,
                actor.opponent(),
                "Kappa Cannoneer",
                Zone::Battlefield,
            );
            let cast_card = put(&mut state, actor, spell, Zone::Hand);
            let copy = if spell == name {
                cast_card
            } else {
                put(&mut state, actor, name, Zone::Graveyard)
            };
            pool(&mut state, actor, &[color; 2], colorless);
            cast(&mut state, cast_card, &[]);
            settle_with(&mut state, |_, decision| match decision {
                // Option 0 of Phantasmal Image declines.
                Decision::ChooseEffectOption { .. } => Action::ChooseEffectOption(1),
                Decision::ChooseEffectTargets { legal_targets, .. } => {
                    assert!(legal_targets.contains(&Target::Object(kappa)));
                    Action::ChooseEffectTarget(Target::Object(kappa))
                }
                other => first_answer(other),
            });
            assert_eq!(
                zone(&state, copy),
                Zone::Battlefield,
                "{actor:?} {name} by {spell}"
            );
            assert_eq!(state.objects.get(copy).card_def, id("Kappa Cannoneer"));
            assert_eq!(shown_ward(&state, copy), 4, "{actor:?} {name} by {spell}");
            event::propose_and_commit(&mut state, ProposedEvent::zone_change(copy, Zone::Hand));
            assert_eq!(zone(&state, copy), Zone::Hand);
            assert_eq!(state.objects.get(copy).card_def, id(name));
            assert_eq!(state.objects.get(copy).v4.ward_generic, 0);
        }
    }
}

/// `actor`'s Abhorrent Oculus manifested a Kappa Cannoneer in the opponent's
/// upkeep. It is now the opponent's main phase.
fn manifested_kappa(actor: PlayerId) -> (GameState, ObjectId) {
    let mut state = main_phase_of(actor);
    put(&mut state, actor, "Abhorrent Oculus", Zone::Battlefield);
    for _ in 0..2 {
        put(&mut state, actor, "Kappa Cannoneer", Zone::Library);
    }
    pass_until(&mut state, |s| {
        s.active_player != actor && s.step == Step::Main1
    });
    let hidden: Vec<ObjectId> = state.players[actor.index()]
        .battlefield
        .iter()
        .copied()
        .filter(|&object| state.objects.get(object).v4.face_down_v1.is_some())
        .collect();
    assert_eq!(hidden.len(), 1, "{actor:?}");
    let live = state.objects.get(hidden[0]);
    assert_eq!(live.card_def, id("Kappa Cannoneer"));
    assert_eq!(live.v4.ward_generic, 0, "a face-down permanent has no ward");
    (state, hidden[0])
}

/// A manifested Kappa Cannoneer turned face up shows its ward.
#[test]
fn cube_copies_manifested_card_shows_its_ward_once_face_up() {
    for actor in [P0, P1] {
        let (mut state, kappa) = manifested_kappa(actor);
        next(&mut state);
        act(&mut state, Action::Pass);
        next(&mut state);
        assert_eq!(state.priority_player, actor);
        pool(&mut state, actor, &[ManaColor::U], 5);
        act(&mut state, Action::ActivateAbility(kappa, 255));
        next(&mut state);
        assert!(state.objects.get(kappa).v4.face_down_v1.is_none());
        assert_eq!(shown_ward(&state, kappa), 4, "{actor:?}");
    }
}

/// Mycosynth Lattice makes a manifested Kappa Cannoneer an artifact, and
/// Saheeli makes it a copy of another Kappa Cannoneer. Face down, it has no
/// ward while the copy lasts or after it ends.
#[test]
fn cube_copies_face_down_permanent_shows_no_ward_from_a_copy() {
    for actor in [P0, P1] {
        let (mut state, hidden) = manifested_kappa(actor);
        pass_until(&mut state, |s| {
            s.active_player == actor && s.step == Step::Main1
        });
        let saheeli = put(&mut state, actor, "Saheeli, Sublime Artificer", Zone::Hand);
        pool(&mut state, actor, &[ManaColor::U, ManaColor::R], 1);
        cast(&mut state, saheeli, &[]);
        settled(&mut state);
        put(&mut state, actor, "Mycosynth Lattice", Zone::Battlefield);
        let model = put(&mut state, actor, "Kappa Cannoneer", Zone::Battlefield);
        saheeli_copies(&mut state, saheeli, hidden, model);
        let no_ward = |state: &GameState| {
            let live = state.objects.get(hidden);
            assert!(live.v4.face_down_v1.is_some());
            assert_eq!(live.v4.ward_generic, 0, "{actor:?}");
        };
        no_ward(&state);
        assert_eq!(state.objects.get(model).v4.ward_generic, 4);
        pass_until(&mut state, |s| s.active_player != actor);
        no_ward(&state);
    }
}

// ---- Two copy effects on one permanent -------------------------------------------------

/// The saved copy orders: each permanent and the names of its copy effects,
/// oldest first.
fn saved_orders(state: &GameState) -> Vec<(ObjectId, Vec<String>)> {
    let save = serde_json::to_value(state).unwrap();
    let Some(rows) = save["eternal_v1"].get("copy_order") else {
        return Vec::new();
    };
    let rows = rows.as_array().unwrap();
    assert!(!rows.is_empty(), "an empty order is left out");
    rows.iter()
        .map(|row| {
            let host = row["host"]["object"].as_u64().unwrap();
            let copies = row["copies"].as_array().unwrap();
            (
                ObjectId(u32::try_from(host).unwrap()),
                copies
                    .iter()
                    // Aegis's row also names the Aegis: {"Aegis": {..}}.
                    .map(|copy| match copy {
                        Value::Object(aegis) => aegis.keys().next().unwrap().clone(),
                        name => name.as_str().unwrap().to_owned(),
                    })
                    .collect(),
            )
        })
        .collect()
}

/// Uses `woodland`'s delirium ability on graveyard card `card`.
fn woodland_becomes(state: &mut GameState, actor: PlayerId, woodland: ObjectId, card: ObjectId) {
    pool(state, actor, &[ManaColor::G, ManaColor::G], 2);
    activate(state, woodland, 0, &[Target::Object(card)]);
    settled(state);
    assert_eq!(
        state.objects.get(woodland).card_def,
        state.objects.get(card).card_def
    );
}

/// `actor`'s main phase with Saheeli in play. This turn their Shifting
/// Woodland became the Baleful Strix in their graveyard, so it is an artifact
/// that Saheeli's -2 can change. Returns Saheeli and the Woodland.
fn woodland_as_strix(actor: PlayerId) -> (GameState, ObjectId, ObjectId) {
    let mut state = main_phase_of(actor);
    let saheeli = put(&mut state, actor, "Saheeli, Sublime Artificer", Zone::Hand);
    pool(&mut state, actor, &[ManaColor::U, ManaColor::R], 1);
    cast(&mut state, saheeli, &[]);
    settled(&mut state);
    let woodland = put(&mut state, actor, "Shifting Woodland", Zone::Battlefield);
    let strix = put(&mut state, actor, "Baleful Strix", Zone::Graveyard);
    put(&mut state, actor, "Lightning Bolt", Zone::Graveyard);
    put(&mut state, actor, "Island", Zone::Graveyard);
    woodland_becomes(&mut state, actor, woodland, strix);
    assert!(saved_orders(&state).is_empty(), "one copy needs no order");
    (state, saheeli, woodland)
}

/// `woodland_as_strix`, and then Saheeli made it a copy of `actor`'s Llanowar
/// Elves.
fn woodland_as_strix_as_elves(actor: PlayerId) -> (GameState, ObjectId) {
    let (mut state, saheeli, woodland) = woodland_as_strix(actor);
    let elves = put(&mut state, actor, "Llanowar Elves", Zone::Battlefield);
    saheeli_copies(&mut state, saheeli, woodland, elves);
    (state, woodland)
}

/// Runs `check` on the game and on the same game loaded from a save. Both must
/// end in the same state.
fn live_and_reloaded(mut state: GameState, check: impl Fn(&mut GameState)) {
    let mut loaded = reload(&state);
    check(&mut state);
    check(&mut loaded);
    assert_eq!(
        serde_json::to_vec(&state).unwrap(),
        serde_json::to_vec(&loaded).unwrap()
    );
}

/// `woodland` is only itself, on the battlefield and in the graveyard.
fn is_only_a_woodland(state: &mut GameState, woodland: ObjectId) {
    let own = id("Shifting Woodland");
    assert_eq!(zone(state, woodland), Zone::Battlefield);
    assert_eq!(state.objects.get(woodland).card_def, own);
    assert_eq!(engine::effective_name(state, woodland), "Shifting Woodland");
    assert!(has_type(state, woodland, CardType::Land));
    assert!(!has_type(state, woodland, CardType::Artifact));
    assert!(!has_type(state, woodland, CardType::Creature));
    assert!(saved_orders(state).is_empty());
    event::propose_and_commit(state, ProposedEvent::zone_change(woodland, Zone::Graveyard));
    assert_eq!(zone(state, woodland), Zone::Graveyard);
    assert_eq!(state.objects.get(woodland).card_def, own);
}

/// Woodland's copy and Saheeli's copy both last until end of turn. At cleanup
/// both are gone.
#[test]
fn cube_copies_saheeli_over_woodland_both_end_at_cleanup() {
    for actor in [P0, P1] {
        let (state, woodland) = woodland_as_strix_as_elves(actor);
        assert_eq!(
            saved_orders(&state),
            [(woodland, vec!["Woodland".to_owned(), "Saheeli".to_owned()])]
        );
        live_and_reloaded(state, |state| {
            pass_until(state, |s| s.active_player != actor);
            is_only_a_woodland(state, woodland);
        });
    }
}

/// The permanent leaves the battlefield while it has both copies.
#[test]
fn cube_copies_permanent_with_two_copies_leaves_as_its_own_card() {
    for actor in [P0, P1] {
        for place in [Zone::Graveyard, Zone::Hand, Zone::Exile] {
            let (state, woodland) = woodland_as_strix_as_elves(actor);
            live_and_reloaded(state, |state| {
                next(state);
                event::propose_and_commit(state, ProposedEvent::zone_change(woodland, place));
                assert_eq!(zone(state, woodland), place);
                assert_eq!(
                    state.objects.get(woodland).card_def,
                    id("Shifting Woodland")
                );
                assert!(saved_orders(state).is_empty());
                settled(state);
                pass_until(state, |s| s.active_player != actor);
                assert_eq!(
                    state.objects.get(woodland).card_def,
                    id("Shifting Woodland")
                );
            });
        }
    }
}

/// Both copies end while the permanent is phased out. It phases in as itself.
#[test]
fn cube_copies_end_together_while_phased_out() {
    for actor in [P0, P1] {
        let (mut state, woodland) = woodland_as_strix_as_elves(actor);
        let gates = put(&mut state, actor, "Talon Gates of Madara", Zone::Hand);
        next(&mut state);
        act(&mut state, Action::PlayLand(gates));
        settle_choosing(&mut state, woodland);
        assert_eq!(zone(&state, woodland), Zone::Command);
        assert_eq!(state.objects.get(woodland).card_def, id("Llanowar Elves"));
        assert_eq!(
            saved_orders(&state).len(),
            1,
            "phased out, it keeps its row"
        );
        live_and_reloaded(state, |state| {
            pass_until(state, |s| s.active_player != actor);
            assert_eq!(zone(state, woodland), Zone::Command);
            assert_eq!(
                state.objects.get(woodland).card_def,
                id("Shifting Woodland")
            );
            assert!(saved_orders(state).is_empty());
            pass_until(state, |s| s.active_player == actor && s.step == Step::Main1);
            is_only_a_woodland(state, woodland);
        });
    }
}

/// A save from before the order was kept has both copies without a row. It
/// loads and plays on as it did then: Woodland's copy ends first and Saheeli's
/// brings back the Strix.
#[test]
fn cube_copies_old_save_without_the_order_plays_as_before() {
    for actor in [P0, P1] {
        let (state, woodland) = woodland_as_strix_as_elves(actor);
        let mut save = serde_json::to_value(&state).unwrap();
        let eternal = save["eternal_v1"].as_object_mut().unwrap();
        assert!(eternal.remove("copy_order").is_some());
        let mut old: GameState = serde_json::from_value(save).unwrap();
        next(&mut old);
        assert!(saved_orders(&old).is_empty(), "loading adds no row");
        pass_until(&mut old, |s| s.active_player != actor);
        assert_eq!(old.objects.get(woodland).card_def, id("Baleful Strix"));
        assert!(saved_orders(&old).is_empty());
    }
}

/// A row must fit its permanent and that permanent's copy records.
#[test]
fn cube_copies_load_refuses_a_row_that_does_not_fit() {
    let (state, woodland) = woodland_as_strix_as_elves(P0);
    let save = serde_json::to_value(&state).unwrap();
    let load = |save: &Value| {
        let mut loaded: GameState = serde_json::from_value(save.clone()).unwrap();
        engine::advance_until_decision(&mut loaded)
    };
    assert!(matches!(load(&save), Decision::CastSpellOrPass { .. }));
    for copies in [
        serde_json::json!([]),
        serde_json::json!(["Woodland"]),
        serde_json::json!(["Woodland", "Woodland"]),
        serde_json::json!(["Woodland", "Stage"]),
        serde_json::json!(["Woodland", "AbsorbingMan"]),
        serde_json::json!(["Woodland", "Saheeli", "AbsorbingMan"]),
        serde_json::json!(["Curie", "Saheeli"]),
    ] {
        let mut changed = save.clone();
        changed["eternal_v1"]["copy_order"][0]["copies"] = copies.clone();
        let decision = load(&changed);
        assert!(
            matches!(decision, Decision::Halted { source, .. } if source == woodland),
            "{copies}: {decision:?}"
        );
    }
    let mut later = save.clone();
    let host = &mut later["eternal_v1"]["copy_order"][0]["host"];
    let count = host["zone_change_count"].as_u64().unwrap();
    host["zone_change_count"] = (count + 1).into();
    let mut twice = save.clone();
    let rows = twice["eternal_v1"]["copy_order"].as_array_mut().unwrap();
    rows.push(rows[0].clone());
    for changed in [later, twice] {
        let decision = load(&changed);
        assert!(
            matches!(decision, Decision::Halted { source, .. } if source == woodland),
            "{decision:?}"
        );
    }
}

/// Without a permanent that has two copies, nothing is saved or hashed.
#[test]
fn cube_copies_order_is_absent_from_other_saves_and_hashes() {
    use mtg_kernel::copy_order_v1::CopyOrderV1;

    let empty = EternalStateV1::default();
    let json = serde_json::to_value(&empty).unwrap();
    assert!(json.get("copy_order").is_none());
    assert_eq!(
        serde_json::from_value::<EternalStateV1>(json).unwrap(),
        empty
    );
    let mut hashed = std::collections::hash_map::DefaultHasher::new();
    CopyOrderV1::default().hash(&mut hashed);
    let nothing = std::collections::hash_map::DefaultHasher::new();
    assert_eq!(hashed.finish(), nothing.finish());

    // The order of the same two copies is part of the state.
    let (state, _) = woodland_as_strix_as_elves(P0);
    let mut save = serde_json::to_value(&state).unwrap();
    let copies = &mut save["eternal_v1"]["copy_order"][0]["copies"];
    copies.as_array_mut().unwrap().reverse();
    let reversed: GameState = serde_json::from_value(save).unwrap();
    assert_ne!(state.state_hash(), reversed.state_hash());
}

/// Attacks the opponent with `attacker`, unblocked, and plays on to `actor`'s
/// second main phase. Returns how many cards `actor` drew.
fn cards_drawn_attacking(state: &mut GameState, actor: PlayerId, attacker: ObjectId) -> usize {
    let hand = state.players[actor.index()].hand.len();
    let before = life(state, actor.opponent());
    let power = engine::effective_power(state, attacker);
    attack_with(state, vec![attacker], |_, _| None);
    assert_eq!(state.active_player, actor);
    assert_eq!(life(state, actor.opponent()), before - power);
    state.players[actor.index()].hand.len() - hand
}

/// Saheeli makes Mind Stone a copy of Curie, or a Shifting Woodland becomes the
/// Curie card in the graveyard. The permanent uses Curie's ability. That copy
/// has no end, so it stays the Baleful Strix when the older copy would have
/// ended, and it keeps Curie's combat draw.
#[test]
fn cube_copies_curie_ability_from_a_temporary_copy_does_not_end_at_cleanup() {
    for actor in [P0, P1] {
        for own in ["Mind Stone", "Shifting Woodland"] {
            let mut state = main_phase_of(actor);
            let host = put(&mut state, actor, own, Zone::Battlefield);
            let strix = put(&mut state, actor, "Baleful Strix", Zone::Battlefield);
            let curie = "Curie, Emergent Intelligence";
            if own == "Mind Stone" {
                let saheeli = put(&mut state, actor, "Saheeli, Sublime Artificer", Zone::Hand);
                pool(&mut state, actor, &[ManaColor::U, ManaColor::R], 1);
                cast(&mut state, saheeli, &[]);
                settled(&mut state);
                let curie = put(&mut state, actor, curie, Zone::Battlefield);
                saheeli_copies_keeping(&mut state, saheeli, host, curie, host);
            } else {
                let curie = put(&mut state, actor, curie, Zone::Graveyard);
                put(&mut state, actor, "Lightning Bolt", Zone::Graveyard);
                put(&mut state, actor, "Island", Zone::Graveyard);
                woodland_becomes(&mut state, actor, host, curie);
            }
            pool(&mut state, actor, &[ManaColor::U], 1);
            assert!(activatable(&mut state, host, 0));
            act(&mut state, Action::ActivateAbility(host, 0));
            settle_choosing(&mut state, strix);
            assert_eq!(zone(&state, strix), Zone::Exile);
            live_and_reloaded(state, |state| {
                next(state);
                assert_eq!(state.objects.get(host).card_def, id("Baleful Strix"));
                assert!(saved_orders(state).is_empty());
                to_next_main(state, actor);
                assert_eq!(state.objects.get(host).card_def, id("Baleful Strix"));
                assert_eq!(power_toughness(state, host), (1, 1));
                assert_eq!(cards_drawn_attacking(state, actor, host), 1, "{own}");
                event::propose_and_commit(state, ProposedEvent::zone_change(host, Zone::Graveyard));
                assert_eq!(state.objects.get(host).card_def, id(own));
            });
        }
    }
}

/// Shifting Woodland as Curie has all her abilities, so it draws cards equal
/// to its base power of 1.
#[test]
fn cube_copies_woodland_as_curie_draws_on_combat_damage() {
    for actor in [P0, P1] {
        let mut state = main_phase_of(actor);
        let woodland = put(&mut state, actor, "Shifting Woodland", Zone::Battlefield);
        let curie = "Curie, Emergent Intelligence";
        let curie = put(&mut state, actor, curie, Zone::Graveyard);
        put(&mut state, actor, "Lightning Bolt", Zone::Graveyard);
        put(&mut state, actor, "Island", Zone::Graveyard);
        woodland_becomes(&mut state, actor, woodland, curie);
        live_and_reloaded(state, |state| {
            next(state);
            assert_eq!(cards_drawn_attacking(state, actor, woodland), 1);
            pass_until(state, |s| s.active_player != actor);
            is_only_a_woodland(state, woodland);
        });
    }
}

/// Curie is a Baleful Strix through her own ability when Saheeli makes her a
/// copy of Llanowar Elves. The newer copy has no combat draw. After it ends
/// she is the Strix again and draws.
#[test]
fn cube_copies_saheeli_copy_hides_curies_draw_until_cleanup() {
    for actor in [P0, P1] {
        let mut state = main_phase_of(actor);
        let saheeli = put(&mut state, actor, "Saheeli, Sublime Artificer", Zone::Hand);
        pool(&mut state, actor, &[ManaColor::U, ManaColor::R], 1);
        cast(&mut state, saheeli, &[]);
        settled(&mut state);
        let curie = "Curie, Emergent Intelligence";
        let curie = put(&mut state, actor, curie, Zone::Battlefield);
        let strix = put(&mut state, actor, "Baleful Strix", Zone::Battlefield);
        pool(&mut state, actor, &[ManaColor::U], 1);
        assert!(activatable(&mut state, curie, 0));
        act(&mut state, Action::ActivateAbility(curie, 0));
        settle_choosing(&mut state, strix);
        assert_eq!(state.objects.get(curie).card_def, id("Baleful Strix"));
        let elves = put(&mut state, actor, "Llanowar Elves", Zone::Battlefield);
        saheeli_copies(&mut state, saheeli, curie, elves);
        assert_eq!(
            saved_orders(&state),
            [(curie, vec!["Curie".to_owned(), "Saheeli".to_owned()])]
        );
        live_and_reloaded(state, |state| {
            next(state);
            assert_eq!(cards_drawn_attacking(state, actor, curie), 0, "{actor:?}");
            to_next_main(state, actor);
            assert_eq!(state.objects.get(curie).card_def, id("Baleful Strix"));
            assert_eq!(cards_drawn_attacking(state, actor, curie), 1, "{actor:?}");
        });
    }
}

/// Llanowar Elves are the opponent's Curie through Assimilation Aegis and use
/// her ability on Myr Enforcer. In response Disenchant destroys the Aegis, so
/// they are the Elves again when they become the Enforcer. The copy still has
/// Curie's combat draw.
#[test]
fn cube_copies_curie_ability_keeps_its_draw_after_the_aegis_leaves() {
    for actor in [P0, P1] {
        let mut state = main_phase_of(actor);
        let elves = put(&mut state, actor, "Llanowar Elves", Zone::Battlefield);
        let enforcer = put(&mut state, actor, "Myr Enforcer", Zone::Battlefield);
        let curie = put(
            &mut state,
            actor.opponent(),
            "Curie, Emergent Intelligence",
            Zone::Battlefield,
        );
        let aegis = put(&mut state, actor, "Assimilation Aegis", Zone::Hand);
        pool(&mut state, actor, &[ManaColor::U, ManaColor::W], 1);
        cast(&mut state, aegis, &[]);
        settle_choosing(&mut state, curie);
        assert_eq!(zone(&state, curie), Zone::Exile);
        pool(&mut state, actor, &[ManaColor::W; 2], 0);
        activate(&mut state, aegis, 0, &[Target::Object(elves)]);
        settled(&mut state);
        assert_eq!(
            state.objects.get(elves).card_def,
            id("Curie, Emergent Intelligence")
        );

        pool(&mut state, actor, &[ManaColor::U], 1);
        assert!(activatable(&mut state, elves, 0));
        act(&mut state, Action::ActivateAbility(elves, 0));
        // The Enforcer is the only card that can pay.
        assert!(matches!(next(&mut state), Decision::CastSpellOrPass { .. }));
        assert_eq!(zone(&state, enforcer), Zone::Exile);
        let disenchant = put(&mut state, actor, "Disenchant", Zone::Hand);
        pool(&mut state, actor, &[ManaColor::W], 1);
        cast(&mut state, disenchant, &[Target::Object(aegis)]);
        pass_until(&mut state, |s| zone(s, aegis) == Zone::Graveyard);
        assert_eq!(state.stack.len(), 1, "Curie's ability is still waiting");
        assert_eq!(zone(&state, curie), Zone::Battlefield);
        assert_eq!(state.objects.get(elves).card_def, id("Llanowar Elves"));
        settled(&mut state);
        assert_eq!(state.objects.get(elves).card_def, id("Myr Enforcer"));
        live_and_reloaded(state, |state| {
            next(state);
            assert_eq!(cards_drawn_attacking(state, actor, elves), 4, "{actor:?}");
            event::propose_and_commit(state, ProposedEvent::zone_change(elves, Zone::Graveyard));
            assert_eq!(state.objects.get(elves).card_def, id("Llanowar Elves"));
        });
    }
}

/// The abilities of `source` its controller could use now with {2} more.
fn offered_with_two_mana(state: &GameState, source: ObjectId) -> Vec<u8> {
    let mut probe = state.clone();
    let player = probe.objects.get(source).controller;
    pool(&mut probe, player, &[], 2);
    priority(&mut probe)
        .1
        .into_iter()
        .filter(|&(object, _)| object == source)
        .map(|(_, index)| index)
        .collect()
}

/// Thespian's Stage has been a Seat of the Synod since last turn when Saheeli
/// makes it a copy of Llanowar Elves. Her copy lacks Stage's ability, so it is
/// gone until cleanup. Then the Stage is the Seat again and offers it.
#[test]
fn cube_copies_saheeli_copy_hides_stages_kept_ability_until_cleanup() {
    for actor in [P0, P1] {
        let mut state = main_phase_of(actor);
        let stage = put(&mut state, actor, "Thespian's Stage", Zone::Battlefield);
        let other = actor.opponent();
        let seat = put(&mut state, other, "Seat of the Synod", Zone::Battlefield);
        pool(&mut state, actor, &[], 2);
        activate(&mut state, stage, 0, &[Target::Object(seat)]);
        settled(&mut state);
        to_next_main(&mut state, actor);
        let seat = &CARD_DEFS[id("Seat of the Synod") as usize];
        let kept = [u8::try_from(seat.activated_abilities.len()).unwrap()];
        assert_eq!(offered_with_two_mana(&state, stage), kept, "{actor:?}");

        let saheeli = put(&mut state, actor, "Saheeli, Sublime Artificer", Zone::Hand);
        pool(&mut state, actor, &[ManaColor::U, ManaColor::R], 1);
        cast(&mut state, saheeli, &[]);
        settled(&mut state);
        let elves = put(&mut state, actor, "Llanowar Elves", Zone::Battlefield);
        saheeli_copies(&mut state, saheeli, stage, elves);
        assert_eq!(
            saved_orders(&state),
            [(stage, vec!["Stage".to_owned(), "Saheeli".to_owned()])]
        );
        live_and_reloaded(state, |state| {
            next(state);
            assert!(!state.objects.get(stage).tapped);
            let offered = offered_with_two_mana(state, stage);
            assert!(offered.is_empty(), "{actor:?}: {offered:?}");
            pass_until(state, |s| s.active_player != actor);
            assert_eq!(
                state.objects.get(stage).card_def,
                id("Seat of the Synod"),
                "{actor:?}"
            );
            assert!(saved_orders(state).is_empty());
            to_next_main(state, actor);
            assert_eq!(offered_with_two_mana(state, stage), kept, "{actor:?}");
        });
    }
}

/// A Shifting Woodland is a copy through its own ability, then Saheeli's, then
/// its own again. The older Woodland copy ends and the new one goes on top, so
/// Saheeli's exception does not apply to it. Both end at cleanup.
#[test]
fn cube_copies_second_woodland_copy_goes_over_saheelis() {
    for actor in [P0, P1] {
        let (mut state, saheeli, woodland) = woodland_as_strix(actor);
        let second = put(&mut state, actor, "Shifting Woodland", Zone::Battlefield);
        let coating = put(&mut state, actor, "Liquimetal Coating", Zone::Battlefield);
        let elves = put(&mut state, actor, "Llanowar Elves", Zone::Graveyard);
        activate(&mut state, coating, 0, &[Target::Object(second)]);
        settled(&mut state);
        saheeli_copies(&mut state, saheeli, woodland, second);
        assert!(has_type(&state, woodland, CardType::Artifact));
        assert_eq!(
            saved_orders(&state),
            [(woodland, vec!["Woodland".to_owned(), "Saheeli".to_owned()])]
        );
        woodland_becomes(&mut state, actor, woodland, elves);
        assert_eq!(
            saved_orders(&state),
            [(woodland, vec!["Saheeli".to_owned(), "Woodland".to_owned()])]
        );
        live_and_reloaded(state, |state| {
            next(state);
            assert_eq!(state.objects.get(woodland).card_def, id("Llanowar Elves"));
            assert!(has_type(state, woodland, CardType::Creature));
            assert!(!has_type(state, woodland, CardType::Artifact));
            pass_until(state, |s| s.active_player != actor);
            is_only_a_woodland(state, woodland);
        });
    }
}

// ---- What a covering copy effect hides -----------------------------------------------

fn is_golem(state: &GameState, object: ObjectId, size: (i32, i32), value: u16, colors: u8) {
    let live = state.objects.get(object);
    assert_eq!(live.card_def, id("Boulderbranch Golem"));
    assert_eq!(power_toughness(state, object), size);
    assert_eq!(engine::object_mana_value(state, object), value);
    assert_eq!(engine::object_color_mask(state, object), colors);
}

fn is_prototyped_golem(state: &GameState, object: ObjectId) {
    is_golem(state, object, (3, 3), 4, mana_color_mask(ManaColor::G));
}

fn is_full_golem(state: &GameState, object: ObjectId) {
    is_golem(state, object, (6, 5), 7, 0);
}

/// `actor` casts a Boulderbranch Golem for its prototype cost.
fn cast_prototyped_golem(state: &mut GameState, actor: PlayerId) -> ObjectId {
    let golem = put(state, actor, "Boulderbranch Golem", Zone::Hand);
    pool(state, actor, &[ManaColor::G], 3);
    assert!(castable(state, golem));
    act(state, Action::CastSpell(golem));
    if let Decision::ChooseCastMode { .. } = next(state) {
        act(state, Action::ChooseCastMode(engine::CastMode::Alternative));
    }
    settled(state);
    assert_eq!(zone(state, golem), Zone::Battlefield);
    is_prototyped_golem(state, golem);
    golem
}

/// `actor`'s main phase with Saheeli cast this turn.
fn with_saheeli(actor: PlayerId) -> (GameState, ObjectId) {
    let mut state = main_phase_of(actor);
    let saheeli = put(&mut state, actor, "Saheeli, Sublime Artificer", Zone::Hand);
    pool(&mut state, actor, &[ManaColor::U, ManaColor::R], 1);
    cast(&mut state, saheeli, &[]);
    settled(&mut state);
    (state, saheeli)
}

/// `actor` casts Assimilation Aegis, which exiles the opponent's `card`.
fn aegis_exiling(state: &mut GameState, actor: PlayerId, card: ObjectId) -> ObjectId {
    let aegis = put(state, actor, "Assimilation Aegis", Zone::Hand);
    pool(state, actor, &[ManaColor::U, ManaColor::W], 1);
    cast(state, aegis, &[]);
    settle_choosing(state, card);
    assert_eq!(zone(state, card), Zone::Exile);
    aegis
}

/// `actor` equips `host` with `aegis`, so it becomes the exiled `card`.
fn equip_aegis(
    state: &mut GameState,
    actor: PlayerId,
    aegis: ObjectId,
    host: ObjectId,
    card: ObjectId,
) {
    pool(state, actor, &[ManaColor::W; 2], 0);
    activate(state, aegis, 0, &[Target::Object(host)]);
    settled(state);
    assert_eq!(
        state.objects.get(host).card_def,
        state.objects.get(card).card_def
    );
}

/// `actor` destroys `target` with Disenchant.
fn disenchant_by(state: &mut GameState, actor: PlayerId, target: ObjectId) {
    let spell = put(state, actor, "Disenchant", Zone::Hand);
    pool(state, actor, &[ManaColor::W], 1);
    cast(state, spell, &[Target::Object(target)]);
    settled(state);
    assert_eq!(zone(state, target), Zone::Graveyard);
}

/// Plays on to the next first main phase of `player`, with nothing waiting.
fn to_main_of(state: &mut GameState, player: PlayerId) {
    pass_until(state, |s| {
        s.active_player == player
            && s.step == Step::Main1
            && s.stack.is_empty()
            && s.engine.pending_triggers.is_empty()
    });
}

/// `player` plays Talon Gates of Madara, and `object` phases out.
fn phase_out(state: &mut GameState, player: PlayerId, object: ObjectId) {
    let gates = put(state, player, "Talon Gates of Madara", Zone::Hand);
    next(state);
    act(state, Action::PlayLand(gates));
    settle_choosing(state, object);
    assert_eq!(zone(state, object), Zone::Command);
}

/// Assimilation Aegis makes a prototyped Golem a copy of a Golem card, which
/// is not prototyped. Then Saheeli makes it a copy of another prototyped one.
/// As each copy ends, the values beneath it show again.
#[test]
fn cube_copies_prototype_values_belong_to_the_copy_that_shows() {
    for actor in [P0, P1] {
        let (mut state, saheeli) = with_saheeli(actor);
        let golem = cast_prototyped_golem(&mut state, actor);
        let other = cast_prototyped_golem(&mut state, actor);
        let opponent = actor.opponent();
        let full = put(
            &mut state,
            opponent,
            "Boulderbranch Golem",
            Zone::Battlefield,
        );
        is_full_golem(&state, full);
        let aegis = aegis_exiling(&mut state, actor, full);
        equip_aegis(&mut state, actor, aegis, golem, full);
        is_full_golem(&state, golem);
        is_full_golem(&reload(&state), golem);
        saheeli_copies(&mut state, saheeli, golem, other);
        live_and_reloaded(state, |state| {
            next(state);
            is_prototyped_golem(state, golem);
            to_next_main(state, actor);
            is_full_golem(state, golem);
            disenchant_by(state, actor, aegis);
            is_prototyped_golem(state, golem);
            is_prototyped_golem(state, other);
        });
    }
}

/// Saheeli's copy ends beneath an Assimilation Aegis copy. The Golem's own
/// prototype values wait there and show once the Aegis is gone.
#[test]
fn cube_copies_prototype_values_return_from_beneath_an_aegis_copy() {
    for actor in [P0, P1] {
        let (mut state, saheeli) = with_saheeli(actor);
        let golem = cast_prototyped_golem(&mut state, actor);
        let elves = put(&mut state, actor, "Llanowar Elves", Zone::Battlefield);
        let opponent = actor.opponent();
        let enforcer = put(&mut state, opponent, "Myr Enforcer", Zone::Battlefield);
        saheeli_copies(&mut state, saheeli, golem, elves);
        let aegis = aegis_exiling(&mut state, actor, enforcer);
        equip_aegis(&mut state, actor, aegis, golem, enforcer);
        live_and_reloaded(state, |state| {
            to_next_main(state, actor);
            assert_eq!(state.objects.get(golem).card_def, id("Myr Enforcer"));
            assert_eq!(power_toughness(state, golem), (4, 4));
            disenchant_by(state, actor, aegis);
            is_prototyped_golem(state, golem);
        });
    }
}

/// Reanimate returns Phyrexian Metamorph as a copy of a prototyped Golem.
/// While an Assimilation Aegis copy hides the prototype values, the Metamorph
/// is a full Golem and stays one after the Aegis is gone. If the Aegis comes
/// later, the Metamorph is and stays prototyped.
#[test]
fn cube_copies_metamorph_keeps_the_golem_values_it_copied() {
    for actor in [P0, P1] {
        for covered in [true, false] {
            let mut state = main_phase_of(actor);
            let golem = cast_prototyped_golem(&mut state, actor);
            let opponent = actor.opponent();
            let full = "Boulderbranch Golem";
            let full = put(&mut state, opponent, full, Zone::Battlefield);
            let aegis = aegis_exiling(&mut state, actor, full);
            if covered {
                equip_aegis(&mut state, actor, aegis, golem, full);
                is_full_golem(&state, golem);
            }
            let metamorph = put(&mut state, actor, "Phyrexian Metamorph", Zone::Graveyard);
            let reanimate = put(&mut state, actor, "Reanimate", Zone::Hand);
            pool(&mut state, actor, &[ManaColor::B], 0);
            cast(&mut state, reanimate, &[Target::Object(metamorph)]);
            settle_choosing(&mut state, golem);
            if !covered {
                equip_aegis(&mut state, actor, aegis, golem, full);
                is_full_golem(&state, golem);
            }
            let is_as_copied = |state: &GameState| {
                if covered {
                    is_full_golem(state, metamorph);
                } else {
                    is_prototyped_golem(state, metamorph);
                }
            };
            live_and_reloaded(state, |state| {
                next(state);
                is_as_copied(state);
                disenchant_by(state, actor, aegis);
                live_and_reloaded(state.clone(), |state| {
                    to_next_main(state, actor);
                    is_prototyped_golem(state, golem);
                    is_as_copied(state);
                });
            });
        }
    }
}

/// Saheeli makes Myr Enforcer a copy of a creature, and in the same turn an
/// Assimilation Aegis covers that with a card of the same name. Reanimate
/// returns Phyrexian Metamorph as a copy of it, without anything Saheeli's copy
/// added and as a full Golem. The save loads, also after both copies ended.
#[test]
fn cube_copies_metamorph_copies_a_covered_saheeli_copy() {
    for actor in [P0, P1] {
        for name in ["Llanowar Elves", "Boulderbranch Golem"] {
            let (mut state, saheeli) = with_saheeli(actor);
            let enforcer = put(&mut state, actor, "Myr Enforcer", Zone::Battlefield);
            let golem = name == "Boulderbranch Golem";
            let model = if golem {
                cast_prototyped_golem(&mut state, actor)
            } else {
                put(&mut state, actor, name, Zone::Battlefield)
            };
            let exiled = put(&mut state, actor.opponent(), name, Zone::Battlefield);
            let aegis = aegis_exiling(&mut state, actor, exiled);
            saheeli_copies(&mut state, saheeli, enforcer, model);
            equip_aegis(&mut state, actor, aegis, enforcer, exiled);
            let metamorph = put(&mut state, actor, "Phyrexian Metamorph", Zone::Graveyard);
            let reanimate = put(&mut state, actor, "Reanimate", Zone::Hand);
            pool(&mut state, actor, &[ManaColor::B], 0);
            cast(&mut state, reanimate, &[Target::Object(metamorph)]);
            settle_choosing(&mut state, enforcer);
            let is_as_copied = |state: &GameState| {
                assert_eq!(zone(state, metamorph), Zone::Battlefield);
                assert_eq!(state.objects.get(metamorph).card_def, id(name));
                if golem {
                    is_full_golem(state, metamorph);
                }
            };
            live_and_reloaded(state, |state| {
                next(state);
                is_as_copied(state);
                disenchant_by(state, actor, aegis);
                live_and_reloaded(state.clone(), |state| {
                    to_next_main(state, actor);
                    let own = state.objects.get(enforcer).card_def;
                    assert_eq!(own, id("Myr Enforcer"));
                    is_as_copied(state);
                });
            });
        }
    }
}

/// Reanimate returns `actor`'s Phyrexian Metamorph as a copy of `model`.
fn metamorph_returns_as(state: &mut GameState, actor: PlayerId, model: ObjectId) -> ObjectId {
    let metamorph = put(state, actor, "Phyrexian Metamorph", Zone::Graveyard);
    let reanimate = put(state, actor, "Reanimate", Zone::Hand);
    pool(state, actor, &[ManaColor::B], 0);
    cast(state, reanimate, &[Target::Object(metamorph)]);
    settle_choosing(state, model);
    assert_eq!(zone(state, metamorph), Zone::Battlefield);
    assert_eq!(
        state.objects.get(metamorph).card_def,
        state.objects.get(model).card_def
    );
    metamorph
}

/// `actor`'s main phase. Saheeli made their Myr Enforcer a copy of a prototyped
/// Golem. Returns Saheeli, the Enforcer and the Golem.
fn enforcer_as_prototyped_golem(actor: PlayerId) -> (GameState, ObjectId, ObjectId, ObjectId) {
    let (mut state, saheeli) = with_saheeli(actor);
    let enforcer = put(&mut state, actor, "Myr Enforcer", Zone::Battlefield);
    let golem = cast_prototyped_golem(&mut state, actor);
    saheeli_copies(&mut state, saheeli, enforcer, golem);
    is_prototyped_golem(&state, enforcer);
    (state, saheeli, enforcer, golem)
}

/// An Assimilation Aegis covers Saheeli's copy with a full Golem, and Metamorph
/// copies that. On the next turn Saheeli makes the Aegis itself a Myr Enforcer,
/// so no permanent shows an Aegis. The save still loads.
#[test]
fn cube_copies_metamorph_stays_a_golem_after_the_aegis_became_a_copy() {
    for actor in [P0, P1] {
        let (mut state, saheeli, enforcer, _) = enforcer_as_prototyped_golem(actor);
        let full = "Boulderbranch Golem";
        let full = put(&mut state, actor.opponent(), full, Zone::Battlefield);
        let aegis = aegis_exiling(&mut state, actor, full);
        equip_aegis(&mut state, actor, aegis, enforcer, full);
        is_full_golem(&state, enforcer);
        let metamorph = metamorph_returns_as(&mut state, actor, enforcer);
        to_next_main(&mut state, actor);
        let model = put(&mut state, actor, "Myr Enforcer", Zone::Battlefield);
        saheeli_copies(&mut state, saheeli, aegis, model);
        live_and_reloaded(state, |state| {
            next(state);
            assert_eq!(state.objects.get(aegis).card_def, id("Myr Enforcer"));
            assert_eq!(state.objects.get(enforcer).card_def, id("Myr Enforcer"));
            is_full_golem(state, metamorph);
        });
    }
}

/// Agatha's Soul Cauldron exiled a Curie and lends her ability to the Myr
/// Enforcer that Saheeli made a prototyped Golem. With it the Enforcer exiles
/// that Golem and becomes a full one, which Metamorph copies. The Enforcer
/// itself was never Curie. The save loads.
#[test]
fn cube_copies_metamorph_copies_what_curies_lent_ability_made() {
    for actor in [P0, P1] {
        let (mut state, _, enforcer, golem) = enforcer_as_prototyped_golem(actor);
        let cauldron = "Agatha's Soul Cauldron";
        let cauldron = put(&mut state, actor, cauldron, Zone::Battlefield);
        let curie = "Curie, Emergent Intelligence";
        let curie = put(&mut state, actor.opponent(), curie, Zone::Graveyard);
        activate(&mut state, cauldron, 0, &[Target::Object(curie)]);
        settle_choosing(&mut state, enforcer);
        assert_eq!(zone(&state, curie), Zone::Exile);
        assert_eq!(state.objects.get(enforcer).counters.plus1_plus1, 1);

        pool(&mut state, actor, &[ManaColor::U], 1);
        let mut lent = priority(&mut state).1;
        lent.retain(|&(object, _)| object == enforcer);
        assert_eq!(lent.len(), 1, "{lent:?}");
        act(&mut state, Action::ActivateAbility(enforcer, lent[0].1));
        settle_choosing(&mut state, golem);
        assert_eq!(zone(&state, golem), Zone::Exile);
        is_golem(&state, enforcer, (7, 6), 7, 0);
        let metamorph = metamorph_returns_as(&mut state, actor, enforcer);
        live_and_reloaded(state, |state| {
            next(state);
            is_full_golem(state, metamorph);
            to_next_main(state, actor);
            is_golem(state, enforcer, (7, 6), 7, 0);
            is_full_golem(state, metamorph);
        });
    }
}

/// Saheeli makes Mind Stone a copy of a Thespian's Stage that is an artifact
/// this turn. The Stone uses the Stage's ability on another Stage, so it is one
/// without Saheeli's exception, and Metamorph copies it. The save loads, also
/// after the turn.
#[test]
fn cube_copies_metamorph_copies_a_stage_copy_over_saheelis() {
    for actor in [P0, P1] {
        let stage = "Thespian's Stage";
        let (mut state, saheeli) = with_saheeli(actor);
        let stone = put(&mut state, actor, "Mind Stone", Zone::Battlefield);
        let model = put(&mut state, actor, stage, Zone::Battlefield);
        coating_targets(&mut state, actor, model);
        saheeli_copies(&mut state, saheeli, stone, model);
        assert!(has_type(&state, stone, CardType::Artifact));
        let other = put(&mut state, actor.opponent(), stage, Zone::Battlefield);
        pool(&mut state, actor, &[], 2);
        activate(&mut state, stone, 0, &[Target::Object(other)]);
        settled(&mut state);
        assert_eq!(state.objects.get(stone).card_def, id(stage));
        assert!(!has_type(&state, stone, CardType::Artifact));
        coating_targets(&mut state, actor, stone);
        let metamorph = metamorph_returns_as(&mut state, actor, stone);
        live_and_reloaded(state, |state| {
            next(state);
            shows(state, actor, metamorph, stage);
            to_next_main(state, actor);
            shows(state, actor, metamorph, stage);
            assert_eq!(state.objects.get(stone).card_def, id(stage));
            assert!(!has_type(state, stone, CardType::Artifact));
        });
    }
}

/// The same with Shifting Woodland, whose ability makes the Stone a copy of a
/// Woodland card in the graveyard. After the turn the Stone is itself again.
#[test]
fn cube_copies_metamorph_copies_a_woodland_copy_over_saheelis() {
    for actor in [P0, P1] {
        let woodland = "Shifting Woodland";
        let (mut state, saheeli) = with_saheeli(actor);
        let stone = put(&mut state, actor, "Mind Stone", Zone::Battlefield);
        let model = put(&mut state, actor, woodland, Zone::Battlefield);
        coating_targets(&mut state, actor, model);
        saheeli_copies(&mut state, saheeli, stone, model);
        assert!(has_type(&state, stone, CardType::Artifact));
        let card = put(&mut state, actor, woodland, Zone::Graveyard);
        put(&mut state, actor, "Baleful Strix", Zone::Graveyard);
        put(&mut state, actor, "Lightning Bolt", Zone::Graveyard);
        woodland_becomes(&mut state, actor, stone, card);
        assert!(!has_type(&state, stone, CardType::Artifact));
        coating_targets(&mut state, actor, stone);
        let metamorph = metamorph_returns_as(&mut state, actor, stone);
        live_and_reloaded(state, |state| {
            next(state);
            shows(state, actor, metamorph, woodland);
            to_next_main(state, actor);
            shows(state, actor, metamorph, woodland);
            shows(state, actor, stone, "Mind Stone");
        });
    }
}

/// Metamorph copies the Enforcer that Saheeli made Llanowar Elves, with her
/// exception. A save changed to say that it had none is refused if no copy
/// effect can have covered hers. With an Aegis anywhere in the game it loads.
#[test]
fn cube_copies_load_refuses_a_metamorph_without_saheelis_exception() {
    for (actor, aegis) in [P0, P1]
        .into_iter()
        .flat_map(|actor| [false, true].map(|aegis| (actor, aegis)))
    {
        let (mut state, saheeli) = with_saheeli(actor);
        if aegis {
            put(&mut state, actor, "Assimilation Aegis", Zone::Library);
        }
        let enforcer = put(&mut state, actor, "Myr Enforcer", Zone::Battlefield);
        let elves = put(&mut state, actor, "Llanowar Elves", Zone::Battlefield);
        saheeli_copies(&mut state, saheeli, enforcer, elves);
        let metamorph = metamorph_returns_as(&mut state, actor, enforcer);
        next(&mut state);
        let mut save = serde_json::to_value(&state).unwrap();
        let load = |save: &Value| {
            let mut loaded: GameState = serde_json::from_value(save.clone()).unwrap();
            engine::advance_until_decision(&mut loaded)
        };
        assert!(matches!(load(&save), Decision::CastSpellOrPass { .. }));

        let mut receipts = 0;
        for event in save["engine"]["event_history"].as_array_mut().unwrap() {
            let Some(entry) = event.get_mut("MeddlingMageEntryV1") else {
                continue;
            };
            for row in ["NoncastCopyPrepared", "MetamorphCopied"] {
                if let Some(row) = entry["journal"].get_mut(row) {
                    let copy = row["copy"].as_object_mut().unwrap();
                    let values = copy.remove("values").unwrap();
                    assert_eq!(values["mods"]["added_artifact"], true);
                    receipts += 1;
                }
            }
        }
        assert_eq!(receipts, 2);
        let mods = &mut save["eternal_v1"]["c8b"]["copy_mods"];
        let mods = mods.as_array_mut().unwrap();
        let rows = mods.len();
        mods.retain(|row| row[0]["object"] != metamorph.0);
        assert_eq!(mods.len() + 1, rows);
        let decision = load(&save);
        let loads = matches!(decision, Decision::CastSpellOrPass { .. });
        let refused = matches!(decision, Decision::Halted { .. });
        assert_eq!((loads, refused), (aegis, !aegis), "{actor:?}: {decision:?}");
    }
}

/// A prototyped Golem that was phased out for a turn is still prototyped, also
/// if Saheeli's copy ended while it was away.
#[test]
fn cube_copies_prototyped_golem_phases_in_prototyped() {
    for actor in [P0, P1] {
        for copied in [false, true] {
            let (mut state, saheeli) = with_saheeli(actor);
            let golem = cast_prototyped_golem(&mut state, actor);
            if copied {
                let elves = put(&mut state, actor, "Llanowar Elves", Zone::Battlefield);
                saheeli_copies(&mut state, saheeli, golem, elves);
            }
            phase_out(&mut state, actor, golem);
            live_and_reloaded(state, |state| {
                to_main_of(state, actor.opponent());
                assert_eq!(zone(state, golem), Zone::Command);
                to_main_of(state, actor);
                assert_eq!(zone(state, golem), Zone::Battlefield);
                is_prototyped_golem(state, golem);
            });
        }
    }
}

/// `actor`'s Myr Enforcer is the opponent's Curie through Assimilation Aegis
/// and has hit the opponent. Her draw is on the stack. Returns the Enforcer
/// and the Aegis.
fn enforcer_hits_as_curie(actor: PlayerId) -> (GameState, ObjectId, ObjectId) {
    let mut state = main_phase_of(actor);
    let enforcer = put(&mut state, actor, "Myr Enforcer", Zone::Battlefield);
    let curie = "Curie, Emergent Intelligence";
    let curie = put(&mut state, actor.opponent(), curie, Zone::Battlefield);
    let aegis = aegis_exiling(&mut state, actor, curie);
    equip_aegis(&mut state, actor, aegis, enforcer, curie);
    pass_until(&mut state, |s| s.step == Step::DeclareAttackers);
    act(&mut state, Action::DeclareAttackers(vec![enforcer]));
    pass_until(&mut state, |s| {
        s.stack.last().is_some_and(|item| item.source == enforcer)
    });
    assert_eq!(state.priority_player, actor);
    (state, enforcer, aegis)
}

/// Myr Enforcer is the opponent's Curie through Assimilation Aegis and has hit
/// the opponent. While her draw waits, Disenchant destroys the Aegis and the
/// Enforcer returns to its owner's hand, in either order. The draw counts the
/// base power it left with: 4 as the Enforcer, 1 as Curie. Cards its player
/// drew in between don't finish it.
#[test]
fn cube_copies_curies_waiting_draw_counts_the_power_her_creature_left_with() {
    for actor in [P0, P1] {
        for aegis_first in [true, false] {
            let (state, enforcer, aegis) = enforcer_hits_as_curie(actor);
            live_and_reloaded(state, |state| {
                let recall = put(state, actor, "Ancestral Recall", Zone::Hand);
                pool(state, actor, &[ManaColor::U], 0);
                cast(state, recall, &[Target::Player(actor)]);
                pass_until(state, |s| zone(s, recall) == Zone::Graveyard);
                assert_eq!(state.stack.len(), 1, "Curie's draw still waits");
                let leave = |state: &mut GameState, object: ObjectId, spell: &str| {
                    let spell = put(state, actor, spell, Zone::Hand);
                    pool(state, actor, &[ManaColor::W, ManaColor::U], 1);
                    cast(state, spell, &[Target::Object(object)]);
                    pass_until(state, |s| zone(s, object) != Zone::Battlefield);
                    assert_eq!(state.stack.len(), 1, "Curie's draw still waits");
                };
                if aegis_first {
                    leave(state, aegis, "Disenchant");
                    assert_eq!(state.objects.get(enforcer).card_def, id("Myr Enforcer"));
                    leave(state, enforcer, "Echoing Truth");
                } else {
                    leave(state, enforcer, "Echoing Truth");
                    leave(state, aegis, "Disenchant");
                }
                assert_eq!(zone(state, enforcer), Zone::Hand);
                let hand = state.players[actor.index()].hand.len();
                settled(state);
                let drawn = state.players[actor.index()].hand.len() - hand;
                assert_eq!(drawn, if aegis_first { 4 } else { 1 }, "{actor:?}");
            });
        }
    }
}

/// The base power a former Curie leaves with is recorded only for a draw that
/// still waits. Once her draw has counted its cards, the Enforcer leaves like
/// any other creature.
#[test]
fn cube_copies_curies_finished_draw_records_nothing_when_her_creature_leaves() {
    for actor in [P0, P1] {
        for waits in [true, false] {
            let (mut state, enforcer, aegis) = enforcer_hits_as_curie(actor);
            if !waits {
                let hand = state.players[actor.index()].hand.len();
                settled(&mut state);
                assert_eq!(state.players[actor.index()].hand.len(), hand + 1);
            }
            live_and_reloaded(state, |state| {
                for (object, spell) in [(aegis, "Disenchant"), (enforcer, "Echoing Truth")] {
                    let spell = put(state, actor, spell, Zone::Hand);
                    pool(state, actor, &[ManaColor::W, ManaColor::U], 1);
                    cast(state, spell, &[Target::Object(object)]);
                    pass_until(state, |s| zone(s, object) != Zone::Battlefield);
                }
                assert_eq!(state.stack.len(), usize::from(waits));
                let save = serde_json::to_string(state).unwrap();
                assert!(save.contains("CurieCombat"));
                assert_eq!(save.contains("CurieDeparture"), waits, "{actor:?}");
                settled(state);
            });
        }
    }
}

/// `cauldron`, an Agatha's Soul Cauldron by itself or through a copy, exiles a
/// Knight of Stromgald card from the opponent's graveyard, and its counter
/// goes on `host`.
fn cauldron_exiles_knight(
    state: &mut GameState,
    actor: PlayerId,
    cauldron: ObjectId,
    host: ObjectId,
) -> ObjectId {
    let knight = "Knight of Stromgald";
    let knight = put(state, actor.opponent(), knight, Zone::Graveyard);
    activate(state, cauldron, 0, &[Target::Object(knight)]);
    settle_choosing(state, host);
    assert_eq!(zone(state, knight), Zone::Exile);
    assert_eq!(state.objects.get(host).counters.plus1_plus1, 1);
    knight
}

/// How many abilities of `object` can be activated with three black mana.
fn abilities_with_black_mana(state: &GameState, actor: PlayerId, object: ObjectId) -> usize {
    let mut state = state.clone();
    pool(&mut state, actor, &[ManaColor::B; 3], 0);
    let offered = priority(&mut state).1;
    offered.iter().filter(|entry| entry.0 == object).count()
}

/// Assimilation Aegis exiles Mogg Fanatic and is then Agatha's Soul Cauldron
/// until end of turn, which exiles Knight of Stromgald. The Cauldron lends
/// only the Knight's two abilities, and the Aegis later offers only the
/// Fanatic (CR 607.2a). When the Aegis leaves, the Fanatic returns, and both
/// seats can still be shown the game.
#[test]
fn cube_copies_aegis_as_cauldron_keeps_each_abilitys_exiled_cards_apart() {
    for actor in [P0, P1] {
        let (mut state, saheeli) = with_saheeli(actor);
        let enforcer = put(&mut state, actor, "Myr Enforcer", Zone::Battlefield);
        let opponent = actor.opponent();
        let fanatic = put(&mut state, opponent, "Mogg Fanatic", Zone::Battlefield);
        let aegis = aegis_exiling(&mut state, actor, fanatic);
        let model = "Agatha's Soul Cauldron";
        let model = put(&mut state, actor, model, Zone::Battlefield);
        saheeli_copies_keeping(&mut state, saheeli, aegis, model, aegis);
        let knight = cauldron_exiles_knight(&mut state, actor, aegis, enforcer);
        live_and_reloaded(state, |state| {
            assert_eq!(abilities_with_black_mana(state, actor, enforcer), 2);
            to_next_main(state, actor);
            assert_eq!(state.objects.get(aegis).card_def, id("Assimilation Aegis"));
            assert_eq!(abilities_with_black_mana(state, actor, enforcer), 0);
            equip_aegis(state, actor, aegis, enforcer, fanatic);
            disenchant_by(state, actor, aegis);
            assert_eq!(state.objects.get(enforcer).card_def, id("Myr Enforcer"));
            assert_eq!(zone(state, fanatic), Zone::Battlefield);
            assert_eq!(zone(state, knight), Zone::Exile);
            if let Err(refusal) = linked_exile_views(state) {
                panic!("observation refused: {refusal}");
            }
        });
    }
}

/// Agatha's Soul Cauldron exiles Knight of Stromgald and is then Assimilation
/// Aegis until end of turn. That Aegis has exiled nothing, so the creature it
/// is attached to stays itself. Afterwards the Cauldron lends the Knight's
/// abilities again.
#[test]
fn cube_copies_cauldron_as_aegis_does_not_offer_the_cauldrons_card() {
    for actor in [P0, P1] {
        let (mut state, saheeli) = with_saheeli(actor);
        let enforcer = put(&mut state, actor, "Myr Enforcer", Zone::Battlefield);
        let cauldron = "Agatha's Soul Cauldron";
        let cauldron = put(&mut state, actor, cauldron, Zone::Battlefield);
        cauldron_exiles_knight(&mut state, actor, cauldron, enforcer);
        assert_eq!(abilities_with_black_mana(&state, actor, enforcer), 2);
        let model = put(&mut state, actor, "Assimilation Aegis", Zone::Battlefield);
        saheeli_copies(&mut state, saheeli, cauldron, model);
        live_and_reloaded(state, |state| {
            assert_eq!(abilities_with_black_mana(state, actor, enforcer), 0);
            equip_aegis(state, actor, cauldron, enforcer, enforcer);
            assert_eq!(state.objects.get(enforcer).card_def, id("Myr Enforcer"));
            to_next_main(state, actor);
            assert_eq!(
                state.objects.get(cauldron).card_def,
                id("Agatha's Soul Cauldron")
            );
            assert_eq!(abilities_with_black_mana(state, actor, enforcer), 2);
        });
    }
}

/// Portable Hole exiles Llanowar Elves and is then Assimilation Aegis until
/// end of turn. The Hole's own ability exiled the Elves, not the Aegis's, so
/// the creature it is attached to stays itself (CR 607.2a).
#[test]
fn cube_copies_portable_hole_as_aegis_does_not_offer_the_holes_card() {
    for actor in [P0, P1] {
        let (mut state, saheeli) = with_saheeli(actor);
        let enforcer = put(&mut state, actor, "Myr Enforcer", Zone::Battlefield);
        let opponent = actor.opponent();
        let elves = put(&mut state, opponent, "Llanowar Elves", Zone::Battlefield);
        let hole = put(&mut state, actor, "Portable Hole", Zone::Hand);
        pool(&mut state, actor, &[ManaColor::W], 0);
        cast(&mut state, hole, &[]);
        settle_choosing(&mut state, elves);
        assert_eq!(zone(&state, elves), Zone::Exile);
        let model = put(&mut state, actor, "Assimilation Aegis", Zone::Battlefield);
        saheeli_copies(&mut state, saheeli, hole, model);
        live_and_reloaded(state, |state| {
            equip_aegis(state, actor, hole, enforcer, enforcer);
            assert_eq!(state.objects.get(enforcer).card_def, id("Myr Enforcer"));
            to_next_main(state, actor);
            assert_eq!(state.objects.get(hole).card_def, id("Portable Hole"));
            disenchant_by(state, actor, hole);
            assert_eq!(zone(state, elves), Zone::Battlefield);
        });
    }
}

/// Every `creature_options` menu in `view`, an observed projection.
fn creature_menus(view: &Value) -> Vec<&Value> {
    match view {
        Value::Object(fields) => fields
            .iter()
            .flat_map(|(name, value)| {
                if name == "creature_options" {
                    vec![value]
                } else {
                    creature_menus(value)
                }
            })
            .collect(),
        Value::Array(values) => values.iter().flat_map(creature_menus).collect(),
        _ => Vec::new(),
    }
}

/// Assimilation Aegis has exiled Mogg Fanatic and Llanowar Elves. In between
/// it was Agatha's Soul Cauldron and exiled Knight of Stromgald. The choice of
/// what its creature becomes has two answers, and both seats see exactly the
/// cards those answers stand for.
#[test]
fn cube_copies_aegis_choice_shows_only_the_cards_the_aegis_exiled() {
    use mtg_kernel::effect::{execute, EffectOp, ExecCtx, ObjectRef};
    use mtg_kernel::state::{AbilitySourceContractV4, StackTargetContractV4};

    for actor in [P0, P1] {
        let (mut state, saheeli) = with_saheeli(actor);
        let enforcer = put(&mut state, actor, "Myr Enforcer", Zone::Battlefield);
        let opponent = actor.opponent();
        let fanatic = put(&mut state, opponent, "Mogg Fanatic", Zone::Battlefield);
        let aegis = aegis_exiling(&mut state, actor, fanatic);
        let model = "Agatha's Soul Cauldron";
        let model = put(&mut state, actor, model, Zone::Battlefield);
        saheeli_copies_keeping(&mut state, saheeli, aegis, model, aegis);
        let knight = cauldron_exiles_knight(&mut state, actor, aegis, enforcer);
        to_next_main(&mut state, actor);
        // The Aegis's own exile once more, as a second trigger would do it.
        let elves = put(&mut state, opponent, "Llanowar Elves", Zone::Battlefield);
        let mut exile = ExecCtx::no_targets(aegis, actor);
        exile.ability_source_contract = Some(AbilitySourceContractV4::capture(&state, aegis));
        exile.targets = vec![Target::Object(elves)];
        let target = StackTargetContractV4::try_capture(&state, Target::Object(elves));
        exile.target_contracts = vec![target.unwrap()];
        let op = EffectOp::ExileTargetLinkedToSource {
            object: ObjectRef::Target(0),
        };
        execute(&op, &exile, &mut state);
        assert!(state.engine.halted.is_none());
        assert_eq!(state.exile, [fanatic, knight, elves]);
        pool(&mut state, actor, &[ManaColor::W; 2], 0);
        activate(&mut state, aegis, 0, &[Target::Object(enforcer)]);
        match settle(&mut state) {
            Some(Decision::ChooseEffectOption { option_count, .. }) => assert_eq!(option_count, 2),
            other => panic!("expected the Aegis's choice, got {other:?}"),
        }
        live_and_reloaded(state, |state| {
            let shown = serde_json::json!([
                { "CopyExiledCreature": { "card_def": id("Mogg Fanatic") } },
                { "CopyExiledCreature": { "card_def": id("Llanowar Elves") } },
            ]);
            for view in linked_exile_views(state).expect("the choice is observable") {
                let menus = creature_menus(&view);
                assert!(!menus.is_empty(), "{actor:?}: no menu shown");
                assert!(menus.iter().all(|&menu| *menu == shown), "{menus:?}");
            }
            act(state, Action::ChooseEffectOption(1));
            settled(state);
            assert_eq!(state.objects.get(enforcer).card_def, id("Llanowar Elves"));
        });
    }
}

/// Whether `object` has haste.
fn hasty(state: &GameState, object: ObjectId) -> bool {
    engine::has_effective_keyword(state, object, Keywords::HASTE)
}

/// `actor` casts Stifle on the ability on top of the stack.
fn stifle_top(state: &mut GameState, actor: PlayerId) {
    let stifle = put(state, actor, "Stifle", Zone::Hand);
    pool(state, actor, &[ManaColor::U], 0);
    next(state);
    let ability = state.stack.last().unwrap().v4.stack_item_id;
    cast(state, stifle, &[Target::StackItem(ability)]);
}

/// Whether `object` has what Phantasmal Image's copy adds. A changeling is an
/// Illusion without that.
fn is_sacrificed_as_a_target(state: &GameState, object: ObjectId) -> bool {
    has_subtype(state, object, Subtype::Illusion)
        && state.eternal_v1.as_ref().is_some_and(|eternal| {
            let mut rows = eternal.c8b.copy_mods.iter();
            rows.any(|(host, mods)| host.object == object && mods.illusion_sacrifice)
        })
}

/// Reflection of Kiki-Jiki (the back of Fable of the Mirror-Breaker) copies
/// `model`, and `count` hasty tokens of it are created.
fn reflection_copies(
    state: &mut GameState,
    actor: PlayerId,
    model: ObjectId,
    count: usize,
) -> Vec<ObjectId> {
    let fable = "Fable of the Mirror-Breaker";
    let fable = put(state, actor, fable, Zone::Battlefield);
    event::propose_and_commit(state, ProposedEvent::transform_in_place(fable, 1));
    settled(state);
    let before = state.players[actor.index()].battlefield.clone();
    pool(state, actor, &[], 1);
    activate(state, fable, 0, &[Target::Object(model)]);
    if is_sacrificed_as_a_target(state, model) {
        // Phantasmal Image would be sacrificed before the token is created.
        stifle_top(state, actor);
    }
    settled(state);
    // Only the copies: Saheeli makes a Servo for the Stifle.
    let model_card = state.objects.get(model).card_def;
    let mut tokens = state.players[actor.index()].battlefield.clone();
    tokens.retain(|object| {
        !before.contains(object) && state.objects.get(*object).card_def == model_card
    });
    assert_eq!(tokens.len(), count);
    for &token in &tokens {
        assert!(state.objects.get(token).v4.is_token);
        assert!(hasty(state, token));
    }
    tokens
}

/// "Except it has haste" belongs to the token's own copiable values, so a
/// later Saheeli or Aegis copy hides the haste, and it is back when that copy
/// ends (CR 707.9). "Sacrifice it at the beginning of the next end step" is a
/// delayed trigger and applies whatever the token is by then. With Elspeth,
/// Storm Slayer the same holds for each of the two tokens.
#[test]
fn cube_copies_later_copy_hides_a_reflection_tokens_haste_but_not_its_sacrifice() {
    for actor in [P0, P1] {
        for count in [1, 2] {
            for through_aegis in [false, true] {
                let (mut state, saheeli) = with_saheeli(actor);
                if count == 2 {
                    let elspeth = put(&mut state, actor, "Elspeth, Storm Slayer", Zone::Hand);
                    pool(&mut state, actor, &[ManaColor::W; 2], 3);
                    cast(&mut state, elspeth, &[]);
                    settled(&mut state);
                }
                let enforcer = put(&mut state, actor, "Myr Enforcer", Zone::Battlefield);
                let tokens = reflection_copies(&mut state, actor, enforcer, count);
                let token = tokens[0];
                assert!(!hasty(&state, enforcer));
                if through_aegis {
                    let opponent = actor.opponent();
                    let fanatic = put(&mut state, opponent, "Mogg Fanatic", Zone::Battlefield);
                    let aegis = aegis_exiling(&mut state, actor, fanatic);
                    equip_aegis(&mut state, actor, aegis, token, fanatic);
                    assert!(!hasty(&state, token));
                    let mut ended = state.clone();
                    disenchant_by(&mut ended, actor, aegis);
                    assert_eq!(ended.objects.get(token).card_def, id("Myr Enforcer"));
                    assert!(hasty(&ended, token));
                } else {
                    let elves = put(&mut state, actor, "Llanowar Elves", Zone::Battlefield);
                    saheeli_copies(&mut state, saheeli, token, elves);
                }
                live_and_reloaded(state, |state| {
                    assert!(!hasty(state, token));
                    assert!(tokens[1..].iter().all(|&other| hasty(state, other)));
                    pass_until(state, |s| s.active_player != actor);
                    let battlefield = &state.players[actor.index()].battlefield;
                    assert!(tokens.iter().all(|token| !battlefield.contains(token)));
                    assert!(battlefield.contains(&enforcer));
                });
            }
        }
    }
}

/// Sneak Attack's creature gains haste. That is no part of a copy, so a later
/// copy doesn't hide it.
#[test]
fn cube_copies_sneak_attacks_creature_keeps_its_haste_as_a_copy() {
    for actor in [P0, P1] {
        let (mut state, saheeli) = with_saheeli(actor);
        let sneak = put(&mut state, actor, "Sneak Attack", Zone::Battlefield);
        let enforcer = put(&mut state, actor, "Myr Enforcer", Zone::Hand);
        let elves = put(&mut state, actor, "Llanowar Elves", Zone::Battlefield);
        pool(&mut state, actor, &[ManaColor::R], 0);
        activate(&mut state, sneak, 0, &[]);
        settle_choosing(&mut state, enforcer);
        assert_eq!(zone(&state, enforcer), Zone::Battlefield);
        assert!(hasty(&state, enforcer));
        saheeli_copies(&mut state, saheeli, enforcer, elves);
        live_and_reloaded(state, |state| {
            assert!(hasty(state, enforcer));
            pass_until(state, |s| s.active_player != actor);
            assert_eq!(zone(state, enforcer), Zone::Graveyard);
        });
    }
}

/// Phyrexian Metamorph is the actor's own creature card while it is a copy of
/// the opponent's Bonder's Ornament or Mogg Fanatic, also beneath a Saheeli
/// copy. A new Cavern of Souls, Secluded Courtyard or Shared Triumph offers
/// the same types as before the copy, and no type of the opponent's card. The
/// chosen type then applies to the Metamorph after it returns to hand (#1310).
#[test]
fn cube_copies_creature_type_choice_still_offers_a_copying_metamorphs_types() {
    use mtg_kernel::eternal_cards_v1::e3::cavern_type_options;

    for (actor, donor, covered) in [P0, P1].into_iter().flat_map(|actor| {
        ["Bonder's Ornament", "Mogg Fanatic"]
            .into_iter()
            .flat_map(move |donor| [false, true].map(|covered| (actor, donor, covered)))
    }) {
        for chooser in ["Cavern of Souls", "Secluded Courtyard", "Shared Triumph"] {
            let (mut state, saheeli) = with_saheeli(actor);
            let donor = put(&mut state, actor.opponent(), donor, Zone::Battlefield);
            let elves = put(&mut state, actor, "Llanowar Elves", Zone::Battlefield);
            let metamorph = put(&mut state, actor, "Phyrexian Metamorph", Zone::Hand);
            let own = cavern_type_options(&state, actor);
            assert!(own.contains(&Subtype::Phyrexian));
            assert!(own.contains(&Subtype::Elf));
            assert!(!own.contains(&Subtype::Goblin));
            let shapeshifter = own.iter().position(|ty| *ty == Subtype::Shapeshifter);
            let shapeshifter = u16::try_from(shapeshifter.unwrap()).unwrap();
            pool(&mut state, actor, &[ManaColor::U], 3);
            cast(&mut state, metamorph, &[]);
            settle_choosing(&mut state, donor);
            assert_eq!(
                state.objects.get(metamorph).card_def,
                state.objects.get(donor).card_def
            );
            if covered {
                saheeli_copies(&mut state, saheeli, metamorph, elves);
            }
            live_and_reloaded(state, |state| {
                assert_eq!(cavern_type_options(state, actor), own);
                let permanent = put(state, actor, chooser, Zone::Hand);
                if chooser == "Shared Triumph" {
                    pool(state, actor, &[ManaColor::W], 1);
                    cast(state, permanent, &[]);
                } else {
                    next(state);
                    act(state, Action::PlayLand(permanent));
                }
                settle_option(state, shapeshifter);
                assert_eq!(zone(state, permanent), Zone::Battlefield);
                event::propose_and_commit(state, ProposedEvent::zone_change(metamorph, Zone::Hand));
                assert_eq!(
                    state.objects.get(metamorph).card_def,
                    id("Phyrexian Metamorph")
                );
                assert_eq!(cavern_type_options(state, actor), own);
                if chooser == "Shared Triumph" {
                    // Not copying anything, it is a 0/0 Shapeshifter.
                    pool(state, actor, &[ManaColor::U], 3);
                    cast(state, metamorph, &[]);
                    settle_first(state);
                    assert_eq!(zone(state, metamorph), Zone::Battlefield);
                    assert_eq!(power_toughness(state, metamorph), (1, 1));
                } else {
                    // At 1 life only the land's blue mana can pay {U/P}.
                    state.players[actor.index()].life = 1;
                    pool(state, actor, &[], 3);
                    cast(state, metamorph, &[]);
                    settle_choosing(state, donor);
                    assert_eq!(zone(state, metamorph), Zone::Battlefield);
                    assert!(state.objects.get(permanent).tapped);
                }
            });
        }
    }
}

/// `object` is an artifact on the battlefield under `actor`'s control and
/// shows the card `name`.
fn shows(state: &GameState, actor: PlayerId, object: ObjectId, name: &str) {
    assert_eq!(zone(state, object), Zone::Battlefield);
    assert_eq!(state.objects.get(object).card_def, id(name));
    assert_eq!(engine::effective_name(state, object), name);
    assert_eq!(state.objects.get(object).controller, actor);
    assert!(has_type(state, object, CardType::Artifact));
}

/// The artifact creature the copies go on: `actor`'s Baleful Strix, or the
/// artifact token that `actor`'s Vaultborn Tyrant leaves when it dies.
fn copy_host(state: &mut GameState, actor: PlayerId, token: bool) -> (ObjectId, &'static str) {
    let host = if token {
        put(state, actor, "Vaultborn Tyrant", Zone::Battlefield);
        let wrath = put(state, actor, "Wrath of God", Zone::Hand);
        pool(state, actor, &[ManaColor::W; 2], 2);
        cast(state, wrath, &[]);
        settled(state);
        let tokens = named(state, actor, "Vaultborn Tyrant");
        assert_eq!(tokens.len(), 1);
        (tokens[0], "Vaultborn Tyrant")
    } else {
        let strix = put(state, actor, "Baleful Strix", Zone::Battlefield);
        (strix, "Baleful Strix")
    };
    assert_eq!(state.objects.get(host.0).v4.is_token, token);
    shows(state, actor, host.0, host.1);
    host
}

/// The game of #1211, for a card and for a token. An artifact creature is Myr
/// Enforcer through Assimilation Aegis and Gurmag Angler through Saheeli, in
/// either order. Whichever copy ends first, the other one goes on, and after
/// both the creature is itself. If it leaves before that, it leaves as itself.
#[test]
fn cube_copies_aegis_and_saheeli_copies_end_in_either_order() {
    for (actor, token, aegis_first) in [P0, P1].into_iter().flat_map(|actor| {
        [(false, false), (false, true), (true, false), (true, true)]
            .map(|(token, aegis_first)| (actor, token, aegis_first))
    }) {
        for first_to_end in ["Aegis", "Saheeli", "host"] {
            let (mut state, saheeli) = with_saheeli(actor);
            let (host, own) = copy_host(&mut state, actor, token);
            let opponent = actor.opponent();
            let angler = put(&mut state, actor, "Gurmag Angler", Zone::Battlefield);
            let enforcer = put(&mut state, opponent, "Myr Enforcer", Zone::Battlefield);
            let aegis = aegis_exiling(&mut state, actor, enforcer);
            if aegis_first {
                equip_aegis(&mut state, actor, aegis, host, enforcer);
                saheeli_copies(&mut state, saheeli, host, angler);
                shows(&state, actor, host, "Gurmag Angler");
            } else {
                saheeli_copies(&mut state, saheeli, host, angler);
                equip_aegis(&mut state, actor, aegis, host, enforcer);
                shows(&state, actor, host, "Myr Enforcer");
            }
            live_and_reloaded(state, |state| {
                match first_to_end {
                    "Aegis" => {
                        disenchant_by(state, actor, aegis);
                        shows(state, actor, host, "Gurmag Angler");
                        to_next_main(state, actor);
                    }
                    "Saheeli" => {
                        to_next_main(state, actor);
                        shows(state, actor, host, "Myr Enforcer");
                        assert_eq!(zone(state, enforcer), Zone::Exile);
                        disenchant_by(state, actor, aegis);
                    }
                    _ => {
                        event::propose_and_commit(
                            state,
                            ProposedEvent::zone_change(host, Zone::Graveyard),
                        );
                        assert_eq!(state.objects.get(host).card_def, id(own));
                        disenchant_by(state, actor, aegis);
                    }
                }
                shows(state, opponent, enforcer, "Myr Enforcer");
                assert!(saved_orders(state).is_empty());
                if first_to_end != "host" {
                    shows(state, actor, host, own);
                    assert_eq!(state.objects.get(host).v4.is_token, token);
                }
            });
        }
    }
}

/// Shifting Woodland is a Baleful Strix from the graveyard and then a Myr
/// Enforcer through Assimilation Aegis. At cleanup Woodland's older copy ends,
/// and the Aegis copy stays. Without the Aegis it is only a Woodland.
#[test]
fn cube_copies_woodland_copy_ends_beneath_an_aegis_copy() {
    for actor in [P0, P1] {
        let (mut state, _, woodland) = woodland_as_strix(actor);
        let opponent = actor.opponent();
        let enforcer = put(&mut state, opponent, "Myr Enforcer", Zone::Battlefield);
        let aegis = aegis_exiling(&mut state, actor, enforcer);
        equip_aegis(&mut state, actor, aegis, woodland, enforcer);
        assert_eq!(
            saved_orders(&state),
            [(woodland, vec!["Woodland".to_owned(), "Aegis".to_owned()])]
        );
        live_and_reloaded(state, |state| {
            to_next_main(state, actor);
            shows(state, actor, woodland, "Myr Enforcer");
            assert!(saved_orders(state).is_empty());
            assert!(state.objects.get(woodland).attachments.contains(&aegis));
            disenchant_by(state, actor, aegis);
            is_only_a_woodland(state, woodland);
        });
    }
}

/// Baleful Strix is a Myr Enforcer through Assimilation Aegis, and Saheeli
/// makes it a Sol Ring. That is no creature, so the Aegis falls off and its
/// older copy ends. The Strix stays a Sol Ring until cleanup.
#[test]
fn cube_copies_aegis_falls_off_beneath_a_saheeli_copy() {
    for actor in [P0, P1] {
        let (mut state, saheeli) = with_saheeli(actor);
        let (host, own) = copy_host(&mut state, actor, false);
        let opponent = actor.opponent();
        let enforcer = put(&mut state, opponent, "Myr Enforcer", Zone::Battlefield);
        let aegis = aegis_exiling(&mut state, actor, enforcer);
        equip_aegis(&mut state, actor, aegis, host, enforcer);
        let ring = put(&mut state, actor, "Sol Ring", Zone::Battlefield);
        saheeli_copies(&mut state, saheeli, host, ring);
        assert!(state.objects.get(host).attachments.is_empty());
        assert_eq!(zone(&state, aegis), Zone::Battlefield);
        live_and_reloaded(state, |state| {
            shows(state, actor, host, "Sol Ring");
            assert!(saved_orders(state).is_empty());
            to_next_main(state, actor);
            shows(state, actor, host, own);
        });
    }
}

/// Saheeli makes Baleful Strix a Gurmag Angler, Assimilation Aegis makes it a
/// Myr Enforcer, and a second Saheeli makes it Llanowar Elves. The new Saheeli
/// copy is the newest one, so the Aegis copy shows after cleanup.
#[test]
fn cube_copies_second_saheeli_copy_goes_over_the_aegis_copy() {
    for actor in [P0, P1] {
        for aegis_ends_first in [true, false] {
            let (mut state, first) = with_saheeli(actor);
            let (host, own) = copy_host(&mut state, actor, false);
            let opponent = actor.opponent();
            let angler = put(&mut state, actor, "Gurmag Angler", Zone::Battlefield);
            let elves = put(&mut state, actor, "Llanowar Elves", Zone::Battlefield);
            let enforcer = put(&mut state, opponent, "Myr Enforcer", Zone::Battlefield);
            let aegis = aegis_exiling(&mut state, actor, enforcer);
            saheeli_copies(&mut state, first, host, angler);
            equip_aegis(&mut state, actor, aegis, host, enforcer);
            let second = "Saheeli, Sublime Artificer";
            let second = put(&mut state, actor, second, Zone::Hand);
            pool(&mut state, actor, &[ManaColor::U, ManaColor::R], 1);
            cast(&mut state, second, &[]);
            settle_with(&mut state, |_, decision| match decision {
                Decision::ChooseLegendPermanent { .. } => Action::ChooseLegendPermanent(second),
                other => panic!("unexpected choice: {other:?}"),
            });
            assert_eq!(zone(&state, first), Zone::Graveyard);
            saheeli_copies(&mut state, second, host, elves);
            live_and_reloaded(state, |state| {
                shows(state, actor, host, "Llanowar Elves");
                if aegis_ends_first {
                    disenchant_by(state, actor, aegis);
                    shows(state, actor, host, "Llanowar Elves");
                    to_next_main(state, actor);
                } else {
                    to_next_main(state, actor);
                    shows(state, actor, host, "Myr Enforcer");
                    disenchant_by(state, actor, aegis);
                }
                shows(state, actor, host, own);
                assert!(saved_orders(state).is_empty());
            });
        }
    }
}

/// Baleful Strix is Gurmag Angler through Saheeli and then the opponent's
/// Curie through Assimilation Aegis. It uses Curie's ability on Myr Enforcer.
/// That copy has no end and is the newest, so the Strix stays the Enforcer
/// after cleanup and without the Aegis, and it draws.
#[test]
fn cube_copies_curie_copy_replaces_a_saheeli_and_an_aegis_copy() {
    for actor in [P0, P1] {
        let (mut state, saheeli) = with_saheeli(actor);
        let (host, own) = copy_host(&mut state, actor, false);
        let curie = "Curie, Emergent Intelligence";
        let curie = put(&mut state, actor.opponent(), curie, Zone::Battlefield);
        let aegis = aegis_exiling(&mut state, actor, curie);
        let angler = put(&mut state, actor, "Gurmag Angler", Zone::Battlefield);
        saheeli_copies(&mut state, saheeli, host, angler);
        equip_aegis(&mut state, actor, aegis, host, curie);
        let enforcer = put(&mut state, actor, "Myr Enforcer", Zone::Battlefield);
        pool(&mut state, actor, &[ManaColor::U], 1);
        activate(&mut state, host, 0, &[]);
        settle_choosing(&mut state, enforcer);
        assert_eq!(zone(&state, enforcer), Zone::Exile);
        live_and_reloaded(state, |state| {
            shows(state, actor, host, "Myr Enforcer");
            assert!(saved_orders(state).is_empty());
            to_next_main(state, actor);
            shows(state, actor, host, "Myr Enforcer");
            disenchant_by(state, actor, aegis);
            shows(state, actor, host, "Myr Enforcer");
            assert_eq!(cards_drawn_attacking(state, actor, host), 4, "{actor:?}");
            event::propose_and_commit(state, ProposedEvent::zone_change(host, Zone::Graveyard));
            assert_eq!(state.objects.get(host).card_def, id(own));
        });
    }
}

/// Curie is Baleful Strix through her own ability, then Llanowar Elves through
/// Saheeli and Myr Enforcer through Assimilation Aegis. When both have ended,
/// in either order, she is the Strix again and draws.
#[test]
fn cube_copies_curie_copy_stays_beneath_a_saheeli_and_an_aegis_copy() {
    for actor in [P0, P1] {
        for aegis_ends_first in [true, false] {
            let (mut state, saheeli) = with_saheeli(actor);
            let curie = "Curie, Emergent Intelligence";
            let curie = put(&mut state, actor, curie, Zone::Battlefield);
            let strix = put(&mut state, actor, "Baleful Strix", Zone::Battlefield);
            pool(&mut state, actor, &[ManaColor::U], 1);
            activate(&mut state, curie, 0, &[]);
            settle_choosing(&mut state, strix);
            shows(&state, actor, curie, "Baleful Strix");
            let elves = put(&mut state, actor, "Llanowar Elves", Zone::Battlefield);
            saheeli_copies(&mut state, saheeli, curie, elves);
            let opponent = actor.opponent();
            let enforcer = put(&mut state, opponent, "Myr Enforcer", Zone::Battlefield);
            let aegis = aegis_exiling(&mut state, actor, enforcer);
            equip_aegis(&mut state, actor, aegis, curie, enforcer);
            live_and_reloaded(state, |state| {
                shows(state, actor, curie, "Myr Enforcer");
                if aegis_ends_first {
                    disenchant_by(state, actor, aegis);
                    shows(state, actor, curie, "Llanowar Elves");
                    to_next_main(state, actor);
                } else {
                    to_next_main(state, actor);
                    shows(state, actor, curie, "Myr Enforcer");
                    disenchant_by(state, actor, aegis);
                }
                shows(state, actor, curie, "Baleful Strix");
                assert!(saved_orders(state).is_empty());
                assert_eq!(cards_drawn_attacking(state, actor, curie), 1, "{actor:?}");
            });
        }
    }
}

/// `player`'s planeswalker `name` enters with its loyalty counters.
fn planeswalker_enters(state: &mut GameState, player: PlayerId, name: &str) -> ObjectId {
    let card = put(state, player, name, Zone::Hand);
    event::propose_and_commit(state, ProposedEvent::zone_change(card, Zone::Battlefield));
    assert!(loyalty(state, card).is_some());
    card
}

/// `actor` activates a new Liquimetal Coating, so `object` is an artifact until
/// end of turn.
fn coating_targets(state: &mut GameState, actor: PlayerId, object: ObjectId) {
    let coating = put(state, actor, "Liquimetal Coating", Zone::Battlefield);
    activate(state, coating, 0, &[Target::Object(object)]);
    settled(state);
}

/// Avatar of Burgeoning Echoes gives a planeswalker "[-10]: Put a +1/+1
/// counter on target creature for each land you control" at the index where a
/// Thespian's Stage copy keeps Stage's ability. Through Saheeli, Grist was a
/// Thespian's Stage last turn. Now that copy has ended. Or Grist used Stage's
/// ability then and stayed an Island, and Saheeli makes it a Dack Fayden this
/// turn. On the stack the ability is still the Avatar's.
#[test]
fn cube_copies_avatars_ability_is_not_taken_for_stages() {
    for actor in [P0, P1] {
        for uses_stage in [false, true] {
            let (mut state, saheeli) = with_saheeli(actor);
            let grist = "Grist, the Hunger Tide";
            let host = planeswalker_enters(&mut state, actor, grist);
            mtg_kernel::planeswalker_v1::change_loyalty(&mut state, host, 9);
            let stage = put(&mut state, actor, "Thespian's Stage", Zone::Battlefield);
            coating_targets(&mut state, actor, host);
            coating_targets(&mut state, actor, stage);
            saheeli_copies(&mut state, saheeli, host, stage);
            if uses_stage {
                let island = put(&mut state, actor.opponent(), "Island", Zone::Battlefield);
                pool(&mut state, actor, &[], 2);
                activate(&mut state, host, 0, &[Target::Object(island)]);
                settled(&mut state);
            }

            to_next_main(&mut state, actor);
            let shown = if uses_stage {
                assert_eq!(state.objects.get(host).card_def, id("Island"));
                let dack = planeswalker_enters(&mut state, actor, "Dack Fayden");
                coating_targets(&mut state, actor, host);
                coating_targets(&mut state, actor, dack);
                saheeli_copies(&mut state, saheeli, host, dack);
                "Dack Fayden"
            } else {
                grist
            };
            assert_eq!(state.objects.get(host).card_def, id(shown));
            assert_eq!(loyalty(&state, host), Some(12), "{uses_stage}");
            let avatar = "Avatar of Burgeoning Echoes";
            let avatar = put(&mut state, actor, avatar, Zone::Battlefield);
            put(&mut state, actor, "Island", Zone::Battlefield);
            let granted = u8::try_from(def(shown).activated_abilities.len()).unwrap();
            activate(&mut state, host, granted, &[Target::Object(avatar)]);
            next(&mut state);
            assert_eq!(state.stack.len(), 1);
            live_and_reloaded(state, |state| {
                settled(state);
                assert_eq!(state.objects.get(host).card_def, id(shown));
                assert_eq!(loyalty(state, host), Some(2), "{uses_stage}");
                // One for the Island and one for the Stage.
                assert_eq!(state.objects.get(avatar).counters.plus1_plus1, 2);
            });
        }
    }
}

/// Kaito, Bane of Nightmares has used Thespian's Stage's ability and shows Kaito
/// through it. This position is set up by hand: Stage copies a land, and no card
/// in this build makes a planeswalker one. Kaito is a creature on `actor`'s
/// turn. Returns him and an Island of the opponent's.
fn kaito_with_stages_ability(actor: PlayerId) -> (GameState, ObjectId, ObjectId) {
    let (mut state, saheeli) = with_saheeli(actor);
    let kaito = "Kaito, Bane of Nightmares";
    let host = planeswalker_enters(&mut state, actor, kaito);
    let stage = put(&mut state, actor, "Thespian's Stage", Zone::Battlefield);
    coating_targets(&mut state, actor, host);
    coating_targets(&mut state, actor, stage);
    saheeli_copies(&mut state, saheeli, host, stage);
    let island = put(&mut state, actor.opponent(), "Island", Zone::Battlefield);
    pool(&mut state, actor, &[], 2);
    activate(&mut state, host, 0, &[Target::Object(island)]);
    settled(&mut state);
    to_next_main(&mut state, actor);
    assert_eq!(state.objects.get(host).card_def, id("Island"));

    let shown = ObjectStateV4::from_card_def(id(kaito));
    let live = state.objects.get_mut(host);
    live.card_def = id(kaito);
    live.name = def(kaito).object_name.into();
    live.v4.effective_color_mask = shown.effective_color_mask;
    live.v4.effective_subtype_ids = shown.effective_subtype_ids;
    assert!(has_type(&state, host, CardType::Creature));
    (state, host, island)
}

/// A Stage copy that shows a planeswalker keeps Stage's ability one index past
/// the planeswalker's own, and an Equipment's ability comes after it. Both
/// resolve, also after a save and a load.
#[test]
fn cube_copies_planeswalker_uses_stages_and_an_equipments_ability() {
    for (actor, equipped) in [P0, P1]
        .into_iter()
        .flat_map(|actor| [false, true].map(|equipped| (actor, equipped)))
    {
        let (mut state, host, island) = kaito_with_stages_ability(actor);
        let kaito = state.objects.get(host).card_def;
        let own = CARD_DEFS[usize::from(kaito)].activated_abilities.len();
        let stages = u8::try_from(own).unwrap();
        let opponent = actor.opponent();
        if equipped {
            let longbow = put(&mut state, actor, "Viridian Longbow", Zone::Battlefield);
            pool(&mut state, actor, &[], 3);
            activate(&mut state, longbow, 0, &[Target::Object(host)]);
            settled(&mut state);
            let target = Target::Player(opponent);
            activate(&mut state, host, stages + 1, &[target]);
        } else {
            pool(&mut state, actor, &[], 2);
            activate(&mut state, host, stages, &[Target::Object(island)]);
        }
        next(&mut state);
        assert_eq!(state.stack.len(), 1);
        let before = life(&state, opponent);
        live_and_reloaded(state, |state| {
            settled(state);
            let (shown, damage) = if equipped {
                (kaito, 1)
            } else {
                (id("Island"), 0)
            };
            assert_eq!(state.objects.get(host).card_def, shown, "{actor:?}");
            assert_eq!(life(state, opponent), before - damage, "{actor:?}");
        });
    }
}

#[path = "eternal_cube_c8b_v1/stage_exceptions.rs"]
mod stage_exceptions;

// ---- A newer copy over a permanent that entered as a copy -------------------------------

/// `actor`'s main phase. Nissa, Who Shakes the World has made their `land` a
/// 3/3 creature. Returns Nissa and the land.
fn with_animated_land(actor: PlayerId, land: &str) -> (GameState, ObjectId, ObjectId) {
    let mut state = main_phase_of(actor);
    let nissa = put(&mut state, actor, "Nissa, Who Shakes the World", Zone::Hand);
    pool(&mut state, actor, &[ManaColor::G, ManaColor::G], 3);
    cast(&mut state, nissa, &[]);
    settled(&mut state);
    let land = put(&mut state, actor, land, Zone::Battlefield);
    nissa_animates(&mut state, nissa, land);
    (state, nissa, land)
}

/// Nissa's +1 on `land`, which has no counters yet.
fn nissa_animates(state: &mut GameState, nissa: ObjectId, land: ObjectId) {
    activate(state, nissa, 0, &[Target::Object(land)]);
    settled(state);
    assert_eq!(zone(state, land), Zone::Battlefield);
    assert_eq!(state.objects.get(land).counters.plus1_plus1, 3);
    assert_eq!(power_toughness(state, land), (3, 3));
    assert!(has_type(state, land, CardType::Creature));
    assert!(has_subtype(state, land, Subtype::Elemental));
}

/// `host` shows Thespian's Stage or Shifting Woodland, and its ability makes
/// it a Volcanic Island.
fn becomes_volcanic_island(state: &mut GameState, actor: PlayerId, host: ObjectId) {
    let island = "Volcanic Island";
    if state.objects.get(host).card_def == id("Thespian's Stage") {
        let island = put(state, actor.opponent(), island, Zone::Battlefield);
        pool(state, actor, &[], 2);
        activate(state, host, 0, &[Target::Object(island)]);
        settled(state);
    } else {
        for card in ["Lightning Bolt", "Baleful Strix"] {
            put(state, actor, card, Zone::Graveyard);
        }
        let island = put(state, actor, island, Zone::Graveyard);
        woodland_becomes(state, actor, host, island);
    }
    is_plain_volcanic_island(state, host);
}

fn is_plain_volcanic_island(state: &GameState, object: ObjectId) {
    assert_eq!(zone(state, object), Zone::Battlefield);
    assert_eq!(state.objects.get(object).card_def, id("Volcanic Island"));
    assert_eq!(engine::effective_name(state, object), "Volcanic Island");
    assert!(!has_type(state, object, CardType::Artifact));
    assert!(!has_type(state, object, CardType::Creature));
}

/// The games of #1576. Phantasmal Image copies a land that Nissa animated and
/// uses its ability to become a Volcanic Island. That copy doesn't have
/// Image's sacrifice ability, and neither has a copy of it. Stage's copy has
/// no end. After Woodland's copy ends, Image's ability is back.
#[test]
fn cube_copies_newer_copy_hides_phantasmal_images_sacrifice() {
    for (actor, model) in [P0, P1]
        .into_iter()
        .flat_map(|actor| ["Thespian's Stage", "Shifting Woodland"].map(|model| (actor, model)))
    {
        let (mut state, nissa, land) = with_animated_land(actor, model);
        let image = put(&mut state, actor, "Phantasmal Image", Zone::Hand);
        pool(&mut state, actor, &[ManaColor::U], 1);
        cast(&mut state, image, &[]);
        settle_option(&mut state, 1);
        assert_eq!(state.objects.get(image).card_def, id(model));
        assert!(!has_type(&state, image, CardType::Creature));
        let is_sacrificed = |state: &mut GameState| {
            coating_targets(state, actor, image);
            assert_eq!(zone(state, image), Zone::Graveyard, "{actor:?} {model}");
            assert_eq!(state.objects.get(image).card_def, id("Phantasmal Image"));
        };
        // Only Image's own copy.
        is_sacrificed(&mut state.clone());

        becomes_volcanic_island(&mut state, actor, image);
        live_and_reloaded(state, |state| {
            coating_targets(state, actor, image);
            assert_eq!(zone(state, image), Zone::Battlefield, "{actor:?} {model}");
            to_next_main(state, actor);
            if model == "Shifting Woodland" {
                assert_eq!(state.objects.get(image).card_def, id(model));
                is_sacrificed(state);
                return;
            }
            is_plain_volcanic_island(state, image);
            state.objects.get_mut(image).tapped = true;
            nissa_animates(state, nissa, image);
            assert!(!state.objects.get(image).tapped);
            assert!(!has_subtype(state, image, Subtype::Illusion));

            // Saheeli's copy of the land has only what the land has now.
            let saheeli = put(state, actor, "Saheeli, Sublime Artificer", Zone::Hand);
            pool(state, actor, &[ManaColor::U, ManaColor::R], 1);
            cast(state, saheeli, &[]);
            settled(state);
            let stone = put(state, actor, "Mind Stone", Zone::Battlefield);
            saheeli_copies(state, saheeli, stone, image);
            coating_targets(state, actor, stone);
            assert_eq!(zone(state, stone), Zone::Battlefield, "{actor:?}");

            event::propose_and_commit(state, ProposedEvent::zone_change(image, Zone::Graveyard));
            assert_eq!(state.objects.get(image).card_def, id("Phantasmal Image"));
            assert_eq!(state.objects.get(land).card_def, id(model));
        });
    }
}

/// Phyrexian Metamorph is an artifact while it shows the land it entered as.
/// Once that land's ability makes it a Volcanic Island, it is no artifact,
/// until Woodland's copy ends.
#[test]
fn cube_copies_newer_copy_hides_that_metamorph_is_an_artifact() {
    for (actor, model) in [P0, P1]
        .into_iter()
        .flat_map(|actor| ["Thespian's Stage", "Shifting Woodland"].map(|model| (actor, model)))
    {
        let (mut state, _, land) = with_animated_land(actor, model);
        let metamorph = put(&mut state, actor, "Phyrexian Metamorph", Zone::Hand);
        pool(&mut state, actor, &[ManaColor::U], 3);
        cast(&mut state, metamorph, &[]);
        settle_choosing(&mut state, land);
        shows(&state, actor, metamorph, model);
        becomes_volcanic_island(&mut state, actor, metamorph);
        live_and_reloaded(state, |state| {
            is_plain_volcanic_island(state, metamorph);
            to_next_main(state, actor);
            if model == "Shifting Woodland" {
                shows(state, actor, metamorph, model);
            } else {
                is_plain_volcanic_island(state, metamorph);
            }
            let dies = ProposedEvent::zone_change(metamorph, Zone::Graveyard);
            event::propose_and_commit(state, dies);
            assert_eq!(
                state.objects.get(metamorph).card_def,
                id("Phyrexian Metamorph")
            );
        });
    }
}

/// Phantasmal Image or Phyrexian Metamorph entered as Thespian's Stage and used
/// its ability to become a Volcanic Island. Reanimate returns a Metamorph that
/// copies this land after Nissa animated it, or Absorbing Man after he copied
/// it. The new copy has nothing of Image's, and the save is accepted.
#[test]
fn cube_copies_load_accepts_a_metamorph_that_copied_a_covered_entry_copy() {
    for actor in [P0, P1] {
        for (own, through_man) in [
            ("Phantasmal Image", false),
            ("Phantasmal Image", true),
            ("Phyrexian Metamorph", false),
            ("Phyrexian Metamorph", true),
        ] {
            let (mut state, nissa, stage) = with_animated_land(actor, "Thespian's Stage");
            let land = put(&mut state, actor, own, Zone::Hand);
            pool(&mut state, actor, &[ManaColor::U], 3);
            cast(&mut state, land, &[]);
            if own == "Phantasmal Image" {
                settle_option(&mut state, 1);
            } else {
                settle_choosing(&mut state, stage);
            }
            becomes_volcanic_island(&mut state, actor, land);
            let man = put(&mut state, actor, "Absorbing Man", Zone::Battlefield);
            pass_until(&mut state, |s| s.active_player != actor);
            pass_until(&mut state, |s| {
                s.active_player == actor && s.step == Step::Main1
            });
            let donor = if through_man {
                settle_choosing(&mut state, land);
                assert_eq!(engine::effective_name(&state, man), "Absorbing Man");
                assert!(!has_type(&state, man, CardType::Artifact));
                man
            } else {
                settle_choosing(&mut state, stage);
                nissa_animates(&mut state, nissa, land);
                land
            };
            assert_eq!(state.objects.get(donor).card_def, id("Volcanic Island"));
            let opponent = actor.opponent();
            to_main_of(&mut state, opponent);
            let metamorph = put(&mut state, opponent, "Phyrexian Metamorph", Zone::Graveyard);
            let reanimate = put(&mut state, opponent, "Reanimate", Zone::Hand);
            pool(&mut state, opponent, &[ManaColor::B], 0);
            cast(&mut state, reanimate, &[Target::Object(metamorph)]);
            settle_choosing(&mut state, donor);
            assert_eq!(zone(&state, land), Zone::Battlefield, "{own}");
            live_and_reloaded(state, |state| {
                pass_until(state, |s| s.active_player == actor);
                assert_eq!(zone(state, metamorph), Zone::Battlefield, "{own}");
                let shown = state.objects.get(metamorph).card_def;
                assert_eq!(shown, id("Volcanic Island"));
                assert!(has_type(state, metamorph, CardType::Artifact));
                assert!(!has_subtype(state, metamorph, Subtype::Illusion));
            });
        }
    }
}

/// Runs `targets`, in which something targets `actor`'s Phantasmal Image. Dress
/// Down is there meanwhile, so Image has no ability and isn't sacrificed.
fn under_dress_down(state: &mut GameState, actor: PlayerId, targets: impl FnOnce(&mut GameState)) {
    let dress_down = put(state, actor, "Dress Down", Zone::Hand);
    pool(state, actor, &[ManaColor::U], 1);
    cast(state, dress_down, &[]);
    settled(state);
    targets(state);
    let leaves = ProposedEvent::zone_change(dress_down, Zone::Graveyard);
    event::propose_and_commit(state, leaves);
    settled(state);
}

/// `actor` casts Phantasmal Image, which enters as a copy of `model`. No other
/// permanent shows that card.
fn image_enters_as(state: &mut GameState, actor: PlayerId, model: ObjectId) -> ObjectId {
    let shown = state.objects.get(model).card_def;
    let image = put(state, actor, "Phantasmal Image", Zone::Hand);
    pool(state, actor, &[ManaColor::U], 1);
    cast(state, image, &[]);
    settle_with(state, |state, decision| match decision {
        Decision::ChooseEffectOption {
            source,
            option_count,
            ..
        } if source == image => {
            let copies_the_model = |option: &u16| {
                let mut copied = state.clone();
                act(&mut copied, Action::ChooseEffectOption(*option));
                next(&mut copied);
                copied.objects.get(image).card_def == shown
            };
            let option = (1..option_count).find(copies_the_model);
            Action::ChooseEffectOption(option.expect("a copy of the model"))
        }
        other => first_answer(other),
    });
    shows_card(state, image, shown);
    image
}

fn shows_card(state: &GameState, object: ObjectId, card: u16) {
    assert_eq!(zone(state, object), Zone::Battlefield);
    assert_eq!(state.objects.get(object).card_def, card);
}

/// `actor`'s `own` entered as a copy of the opponent's `model`: Phantasmal Image
/// or Phyrexian Metamorph, cast, or a Metamorph that Reanimate returned.
fn entered_as(
    state: &mut GameState,
    actor: PlayerId,
    own: &str,
    returned: bool,
    model: ObjectId,
) -> ObjectId {
    if own == "Phantasmal Image" {
        return image_enters_as(state, actor, model);
    }
    assert_eq!(own, "Phyrexian Metamorph");
    if returned {
        return metamorph_returns_as(state, actor, model);
    }
    let metamorph = put(state, actor, own, Zone::Hand);
    pool(state, actor, &[ManaColor::U], 3);
    cast(state, metamorph, &[]);
    settle_choosing(state, model);
    shows_card(state, metamorph, state.objects.get(model).card_def);
    metamorph
}

/// The permanents that entered as a copy, for the tests below, and whether
/// Reanimate returned them.
const ENTERED_AS_COPIES: [(&str, bool); 3] = [
    ("Phantasmal Image", false),
    ("Phyrexian Metamorph", false),
    ("Phyrexian Metamorph", true),
];

/// Phantasmal Image or Phyrexian Metamorph entered as Myr Enforcer and is
/// Llanowar Elves through an Assimilation Aegis. Image, a Springheart Nantuko
/// token or Saheeli's target copies that. Or the Aegis made it a Vaultborn
/// Tyrant, which dies and leaves a token. None of them has what lies beneath the
/// Aegis copy. A returned Metamorph copies that one, and the save loads, also once
/// the Aegis or the first copy is gone.
#[test]
fn cube_copies_load_accepts_a_copy_of_a_copy_of_a_covered_entry_copy() {
    for (actor, (own, returned)) in [P0, P1]
        .into_iter()
        .flat_map(|actor| ENTERED_AS_COPIES.map(|entered| (actor, entered)))
    {
        for copier in [
            "Phantasmal Image",
            "Springheart Nantuko",
            "Saheeli",
            "Tyrant",
        ] {
            let card = if copier == "Tyrant" {
                "Vaultborn Tyrant"
            } else {
                "Llanowar Elves"
            };
            let opponent = actor.opponent();
            let (mut state, saheeli) = with_saheeli(actor);
            let model = put(&mut state, opponent, "Myr Enforcer", Zone::Battlefield);
            let covered = entered_as(&mut state, actor, own, returned, model);
            let exiled = put(&mut state, opponent, card, Zone::Battlefield);
            let aegis = aegis_exiling(&mut state, actor, exiled);
            under_dress_down(&mut state, actor, |state| {
                equip_aegis(state, actor, aegis, covered, exiled);
            });
            let copy = match copier {
                "Phantasmal Image" => image_enters_as(&mut state, actor, covered),
                "Springheart Nantuko" => {
                    let nantuko = put(&mut state, actor, copier, Zone::Hand);
                    under_dress_down(&mut state, actor, |state| {
                        pool(state, actor, &[ManaColor::G], 1);
                        cast_mode(state, nantuko, 1, &[Target::Object(covered)]);
                        settled(state);
                    });
                    pool(&mut state, actor, &[ManaColor::G], 1);
                    let forest = put(&mut state, actor, "Forest", Zone::Hand);
                    next(&mut state);
                    act(&mut state, Action::PlayLand(forest));
                    settle_option(&mut state, 0);
                    let mut elves = named(&state, actor, card);
                    elves.retain(|&object| object != covered);
                    assert_eq!(elves.len(), 1);
                    elves[0]
                }
                "Saheeli" => {
                    let stone = put(&mut state, actor, "Mind Stone", Zone::Battlefield);
                    under_dress_down(&mut state, actor, |state| {
                        saheeli_copies(state, saheeli, stone, covered);
                    });
                    stone
                }
                _ => {
                    let dies = ProposedEvent::zone_change(covered, Zone::Graveyard);
                    event::propose_and_commit(&mut state, dies);
                    settled(&mut state);
                    let tokens = named(&state, actor, card);
                    assert_eq!(tokens.len(), 1);
                    tokens[0]
                }
            };
            let is_as_copied = |state: &GameState, object: ObjectId, artifact: bool| {
                let case = format!("{actor:?} {own} {returned} {copier}");
                shows_card(state, object, id(card));
                assert_eq!(
                    has_type(state, object, CardType::Artifact),
                    artifact,
                    "{case}"
                );
                let illusion = copier == "Phantasmal Image";
                assert_eq!(
                    has_subtype(state, object, Subtype::Illusion),
                    illusion,
                    "{case}"
                );
            };
            is_as_copied(&state, copy, ["Saheeli", "Tyrant"].contains(&copier));
            let metamorph = metamorph_returns_as(&mut state, actor, copy);
            live_and_reloaded(state, |state| {
                next(state);
                is_as_copied(state, metamorph, true);
                for first in [aegis, covered] {
                    live_and_reloaded(state.clone(), |state| {
                        for object in [first, aegis, covered] {
                            if zone(state, object) == Zone::Battlefield {
                                let leaves = ProposedEvent::zone_change(object, Zone::Graveyard);
                                event::propose_and_commit(state, leaves);
                                settled(state);
                                next(state);
                            }
                            *state = reload(state);
                            next(state);
                            is_as_copied(state, metamorph, true);
                        }
                    });
                }
                to_next_main(state, actor);
                is_as_copied(state, metamorph, true);
            });
        }
    }
}

/// Myr Enforcer is Llanowar Elves through Saheeli, and then through an
/// Assimilation Aegis that exiled the opponent's. Only Saheeli's copy adds the
/// artifact type, so Phantasmal Image copies plain Elves, and a returned
/// Metamorph copies Image. The save loads.
#[test]
fn cube_copies_load_accepts_a_copy_of_the_same_card_over_saheelis_copy() {
    for actor in [P0, P1] {
        let (mut state, saheeli) = with_saheeli(actor);
        let enforcer = put(&mut state, actor, "Myr Enforcer", Zone::Battlefield);
        let name = "Llanowar Elves";
        let own = put(&mut state, actor, name, Zone::Battlefield);
        saheeli_copies(&mut state, saheeli, enforcer, own);
        assert!(has_type(&state, enforcer, CardType::Artifact));
        let leaves = ProposedEvent::zone_change(own, Zone::Graveyard);
        event::propose_and_commit(&mut state, leaves);
        settled(&mut state);
        let elves = put(&mut state, actor.opponent(), name, Zone::Battlefield);
        let aegis = aegis_exiling(&mut state, actor, elves);
        equip_aegis(&mut state, actor, aegis, enforcer, elves);
        assert!(!has_type(&state, enforcer, CardType::Artifact));
        let image = image_enters_as(&mut state, actor, enforcer);
        assert!(!has_type(&state, image, CardType::Artifact));
        let metamorph = metamorph_returns_as(&mut state, actor, image);
        live_and_reloaded(state, |state| {
            next(state);
            shows(state, actor, metamorph, name);
            to_next_main(state, actor);
            shows(state, actor, metamorph, name);
            assert!(has_subtype(state, metamorph, Subtype::Illusion));
        });
    }
}

/// Myr Enforcer is Llanowar Elves only through an Assimilation Aegis, and a
/// returned Metamorph copies it. The save also loads once the Aegis is gone, and
/// once Saheeli makes Myr Enforcer another card after that.
#[test]
fn cube_copies_load_accepts_a_copy_of_a_card_that_only_the_aegis_gave() {
    for actor in [P0, P1] {
        let (mut state, saheeli) = with_saheeli(actor);
        let enforcer = put(&mut state, actor, "Myr Enforcer", Zone::Battlefield);
        let name = "Llanowar Elves";
        let elves = put(&mut state, actor.opponent(), name, Zone::Battlefield);
        let aegis = aegis_exiling(&mut state, actor, elves);
        equip_aegis(&mut state, actor, aegis, enforcer, elves);
        let metamorph = metamorph_returns_as(&mut state, actor, enforcer);
        disenchant_by(&mut state, actor, aegis);
        live_and_reloaded(state, |state| {
            next(state);
            shows_card(state, enforcer, id("Myr Enforcer"));
            shows(state, actor, metamorph, name);
            let strix = put(state, actor, "Baleful Strix", Zone::Battlefield);
            saheeli_copies(state, saheeli, enforcer, strix);
            live_and_reloaded(state.clone(), |state| {
                next(state);
                shows(state, actor, metamorph, name);
                to_next_main(state, actor);
                shows_card(state, enforcer, id("Myr Enforcer"));
                shows(state, actor, metamorph, name);
            });
        });
    }
}

/// The Assimilation Aegis exiles the Llanowar Elves that Phantasmal Image or
/// Phyrexian Metamorph entered as, and covers it with that same card. So a
/// returned Metamorph copies nothing of Image's. The save loads, also once the
/// Aegis is gone and Saheeli makes the first copy a Myr Enforcer.
#[test]
fn cube_copies_load_accepts_a_copy_of_the_same_card_over_an_entry_copy() {
    for (actor, (own, returned)) in [P0, P1]
        .into_iter()
        .flat_map(|actor| ENTERED_AS_COPIES.map(|entered| (actor, entered)))
    {
        let (mut state, saheeli) = with_saheeli(actor);
        let elves = put(
            &mut state,
            actor.opponent(),
            "Llanowar Elves",
            Zone::Battlefield,
        );
        let covered = entered_as(&mut state, actor, own, returned, elves);
        let aegis = aegis_exiling(&mut state, actor, elves);
        under_dress_down(&mut state, actor, |state| {
            equip_aegis(state, actor, aegis, covered, elves);
        });
        assert!(!has_type(&state, covered, CardType::Artifact));
        assert!(!has_subtype(&state, covered, Subtype::Illusion));
        let metamorph = metamorph_returns_as(&mut state, actor, covered);
        let is_elves = |state: &GameState| {
            shows(state, actor, metamorph, "Llanowar Elves");
            assert!(!has_subtype(state, metamorph, Subtype::Illusion));
        };
        live_and_reloaded(state, |state| {
            next(state);
            is_elves(state);
            disenchant_by(state, actor, aegis);
            live_and_reloaded(state.clone(), |state| {
                next(state);
                is_elves(state);
                shows_card(state, covered, id("Llanowar Elves"));
                let image = own == "Phantasmal Image";
                assert_eq!(has_type(state, covered, CardType::Artifact), !image);
                assert_eq!(has_subtype(state, covered, Subtype::Illusion), image);
                if image {
                    return;
                }
                let enforcer = put(state, actor, "Myr Enforcer", Zone::Battlefield);
                saheeli_copies(state, saheeli, covered, enforcer);
                live_and_reloaded(state.clone(), |state| {
                    next(state);
                    is_elves(state);
                    to_next_main(state, actor);
                    shows_card(state, covered, id("Llanowar Elves"));
                    is_elves(state);
                });
            });
        });
    }
}

/// Cosmium Kiln keeps a Phyrexian Metamorph alive that copied nothing. A second
/// Metamorph enters as a copy of it, and an Assimilation Aegis makes that one
/// Llanowar Elves. A returned Metamorph copies those Elves. The save loads, also
/// after the Aegis left.
#[test]
fn cube_copies_load_accepts_a_covered_copy_of_an_uncopied_metamorph() {
    for actor in [P0, P1] {
        let mut state = main_phase_of(actor);
        let kiln = put(&mut state, actor, "Clay-Fired Bricks", Zone::Battlefield);
        event::propose_and_commit(&mut state, ProposedEvent::transform_in_place(kiln, 1));
        settle_first(&mut state);
        let name = "Phyrexian Metamorph";
        let uncopied = put(&mut state, actor, name, Zone::Battlefield);
        assert_eq!(power_toughness(&state, uncopied), (1, 1));
        let second = entered_as(&mut state, actor, name, false, uncopied);
        let opponent = actor.opponent();
        let elves = put(&mut state, opponent, "Llanowar Elves", Zone::Battlefield);
        let aegis = aegis_exiling(&mut state, actor, elves);
        equip_aegis(&mut state, actor, aegis, second, elves);
        assert!(!has_type(&state, second, CardType::Artifact));
        let metamorph = metamorph_returns_as(&mut state, actor, second);
        live_and_reloaded(state, |state| {
            next(state);
            shows(state, actor, metamorph, "Llanowar Elves");
            disenchant_by(state, actor, aegis);
            live_and_reloaded(state.clone(), |state| {
                to_next_main(state, actor);
                shows(state, actor, second, name);
                shows(state, actor, metamorph, "Llanowar Elves");
            });
        });
    }
}

#[path = "eternal_cube_c8b_v1/plain_metamorph.rs"]
mod plain_metamorph;

/// Superior Spider-Man entered as Myr Enforcer and was Llanowar Elves through
/// Saheeli until last turn. A returned Metamorph copies him. A save changed to
/// say that it copied plain Elves is refused, because no copy without a receipt
/// can have hidden what he adds. With an Aegis in the game it loads.
#[test]
fn cube_copies_load_refuses_a_hidden_entry_copy_without_a_copy_that_hides_it() {
    for actor in [P0, P1] {
        let (mut state, saheeli) = with_saheeli(actor);
        put(&mut state, actor, "Myr Enforcer", Zone::Graveyard);
        let spider_man = put(&mut state, actor, "Superior Spider-Man", Zone::Hand);
        pool(&mut state, actor, &[ManaColor::U, ManaColor::B], 2);
        cast(&mut state, spider_man, &[]);
        settle_option(&mut state, 1);
        let elves = put(&mut state, actor, "Llanowar Elves", Zone::Battlefield);
        saheeli_copies(&mut state, saheeli, spider_man, elves);
        to_next_main(&mut state, actor);
        shows_card(&state, spider_man, id("Myr Enforcer"));
        let metamorph = metamorph_returns_as(&mut state, actor, spider_man);
        next(&mut state);
        assert!(loads(&serde_json::to_value(&state).unwrap()));

        let enforcer = id("Myr Enforcer");
        let elves = id("Llanowar Elves");
        let generation = state.objects.get(metamorph).zone_change_count;
        let shown = ObjectStateV4::from_card_def(elves);
        let live = state.objects.get_mut(metamorph);
        live.card_def = elves;
        live.name = "Llanowar Elves".into();
        live.v4.effective_color_mask = shown.effective_color_mask;
        live.v4.effective_subtype_ids = shown.effective_subtype_ids;
        let changed = |state: &GameState| {
            let mut save = serde_json::to_value(state).unwrap();
            change_metamorph_receipts(&mut save, |receipt| {
                assert_eq!(receipt["copy"]["copied"]["card_def"], enforcer);
                receipt["copy"]["copied"]["card_def"] = elves.into();
                let copy = receipt["copy"].as_object_mut().unwrap();
                assert!(copy.remove("values").is_some());
                if let Some(entrant) = receipt.get_mut("entrant") {
                    entrant["card_def"] = elves.into();
                }
            });
            let link = serde_json::json!({
                "object": metamorph.0,
                "zone_change_count": generation,
            });
            let mods = &mut save["eternal_v1"]["c8b"]["copy_mods"];
            mods.as_array_mut().unwrap().retain(|row| row[0] != link);
            let had = &mut save["standard_v1"]["copied_card_defs"];
            let mut had = had.as_array_mut().unwrap().iter_mut();
            let row = |card: u16| serde_json::json!([metamorph.0, generation, card]);
            *had.find(|had| **had == row(enforcer)).unwrap() = row(elves);
            save
        };
        assert!(!loads(&changed(&state)), "{actor:?}");
        // Curie's copy would still be there.
        let curie = "Curie, Emergent Intelligence";
        put(&mut state, actor, curie, Zone::Hand);
        assert!(!loads(&changed(&state)), "{actor:?}");
        put(&mut state, actor, "Assimilation Aegis", Zone::Hand);
        assert!(loads(&changed(&state)), "{actor:?}");
    }
}

/// The save of `state`, changed to say that `metamorph` copied `face` of `claimed`
/// and that the copied permanent had no exception.
fn save_with_another_copy(
    state: &GameState,
    metamorph: ObjectId,
    claimed: &str,
    face: u8,
) -> Value {
    let mut state = state.clone();
    let claimed = id(claimed);
    let card = &CARD_DEFS[usize::from(claimed)];
    let shown = ObjectStateV4::from_card_def(claimed);
    let live = state.objects.get_mut(metamorph);
    let (generation, copied) = (live.zone_change_count, live.card_def);
    live.card_def = claimed;
    live.name = card.object_name.into();
    live.v4.effective_color_mask = shown.effective_color_mask;
    live.v4.effective_subtype_ids = shown.effective_subtype_ids;
    if face == 1 {
        let back = card.transform_face.as_ref().unwrap();
        live.name = back.name.into();
        live.v4.face_index = 1;
        live.v4.effective_color_mask = mana_colors_mask(back.colors);
        live.v4.effective_subtype_ids = back.subtypes.iter().map(|ty| ty.stable_id()).collect();
        live.v4.effective_subtype_ids.sort_unstable();
    }
    let mut save = serde_json::to_value(&state).unwrap();
    change_metamorph_receipts(&mut save, |receipt| {
        assert_eq!(receipt["copy"]["copied"]["card_def"], copied);
        receipt["copy"]["copied"]["card_def"] = claimed.into();
        let copy = receipt["copy"].as_object_mut().unwrap();
        copy.remove("values");
        if face == 1 {
            let values = serde_json::json!({
                "card_def": claimed,
                "face_index": 1,
                "mods": {},
                "copied_end_step_sacrifices_v1": 0,
                "copied_nightmare_v1": false,
                "prototyped": false,
            });
            copy.insert("values".to_owned(), values);
        }
        if let Some(entrant) = receipt.get_mut("entrant") {
            entrant["card_def"] = claimed.into();
        }
    });
    let link = serde_json::json!({
        "object": metamorph.0,
        "zone_change_count": generation,
    });
    let mods = &mut save["eternal_v1"]["c8b"]["copy_mods"];
    mods.as_array_mut().unwrap().retain(|row| row[0] != link);
    let had = &mut save["standard_v1"]["copied_card_defs"];
    let mut had = had.as_array_mut().unwrap().iter_mut();
    let row = |card: u16| serde_json::json!([metamorph.0, generation, card]);
    *had.find(|had| **had == row(copied)).unwrap() = row(claimed);
    save
}

/// A Metamorph that Reanimate returned as a copy of a permanent which is `model`
/// through a newer copy: `actor`'s Absorbing Man in the turn of their opponent,
/// who has the Metamorph, or `actor`'s Myr Enforcer through Saheeli. Returns the
/// permanent and the Metamorph.
fn metamorph_of_a_newer_copy(
    actor: PlayerId,
    through_man: bool,
    model: &str,
) -> (GameState, ObjectId, ObjectId) {
    if through_man {
        let mut state = main_phase_of(actor);
        let man = put(&mut state, actor, "Absorbing Man", Zone::Battlefield);
        let model = put(&mut state, actor, model, Zone::Battlefield);
        pass_until(&mut state, |s| s.active_player != actor);
        pass_until(&mut state, |s| {
            s.active_player == actor && s.step == Step::Main1
        });
        settle_choosing(&mut state, model);
        shows_card(&state, man, state.objects.get(model).card_def);
        to_main_of(&mut state, actor.opponent());
        let metamorph = metamorph_returns_as(&mut state, actor.opponent(), man);
        return (state, man, metamorph);
    }
    let (mut state, saheeli) = with_saheeli(actor);
    let enforcer = put(&mut state, actor, "Myr Enforcer", Zone::Battlefield);
    let model = put(&mut state, actor, model, Zone::Battlefield);
    saheeli_copies(&mut state, saheeli, enforcer, model);
    let metamorph = metamorph_returns_as(&mut state, actor, enforcer);
    (state, enforcer, metamorph)
}

/// Agatha's Soul Cauldron lends `host` the ability of the Curie it exiles, and
/// `actor` makes `host` a copy of a Baleful Strix with that.
fn becomes_a_strix_like_curie(state: &mut GameState, actor: PlayerId, host: ObjectId) {
    let gets_priority = |state: &mut GameState| {
        next(state);
        if state.priority_player != actor {
            act(state, Action::Pass);
            next(state);
        }
        assert_eq!(state.priority_player, actor);
    };
    let strix = put(state, actor, "Baleful Strix", Zone::Battlefield);
    let cauldron = "Agatha's Soul Cauldron";
    let cauldron = put(state, actor, cauldron, Zone::Battlefield);
    let curie = "Curie, Emergent Intelligence";
    let curie = put(state, actor.opponent(), curie, Zone::Graveyard);
    gets_priority(state);
    activate(state, cauldron, 0, &[Target::Object(curie)]);
    settle_choosing(state, host);
    assert_eq!(state.objects.get(host).counters.plus1_plus1, 1);
    gets_priority(state);
    pool(state, actor, &[ManaColor::U], 1);
    let mut abilities = priority(state).1;
    abilities.retain(|&(object, _)| object == host);
    // The lent ability comes after the host's own.
    let lent = abilities.iter().map(|&(_, index)| index).max().unwrap();
    act(state, Action::ActivateAbility(host, lent));
    settle_choosing(state, strix);
    assert_eq!(zone(state, strix), Zone::Exile);
    shows_card(state, host, id("Baleful Strix"));
}

/// A returned Metamorph copied a permanent that Absorbing Man's ability or
/// Saheeli made a Mind Stone, Llanowar Elves or Clay-Fired Bricks. A save changed
/// to say that it copied the permanent's own card, or the other face of the
/// Bricks, is refused although a Curie is in the game, because the permanent has
/// no copy of Curie's. Such a save loads if it has one, or if it has left.
#[test]
fn cube_copies_load_refuses_another_copy_where_curies_never_was() {
    let mut loaded = Vec::new();
    for case in [P0, P1].into_iter().flat_map(|actor| {
        [(true, false), (true, true), (false, false), (false, true)]
            .map(|(through_man, other_face)| (actor, through_man, other_face))
    }) {
        let (actor, through_man, other_face) = case;
        let bricks = "Clay-Fired Bricks";
        let (model, claimed) = match (through_man, other_face) {
            (_, true) => (bricks, bricks),
            (true, false) => ("Mind Stone", "Absorbing Man"),
            (false, false) => ("Llanowar Elves", "Myr Enforcer"),
        };
        let (mut state, host, metamorph) = metamorph_of_a_newer_copy(actor, through_man, model);
        let face = u8::from(other_face);
        let changed = |state: &GameState| save_with_another_copy(state, metamorph, claimed, face);
        next(&mut state);
        assert!(loads(&serde_json::to_value(&state).unwrap()), "{case:?}");
        assert!(!loads(&changed(&state)), "{case:?}");

        let curie = "Curie, Emergent Intelligence";
        put(&mut state, actor, curie, Zone::Library);
        assert!(loads(&serde_json::to_value(&state).unwrap()), "{case:?}");
        if loads(&changed(&state)) {
            loaded.push(case);
        }

        let mut left = state.clone();
        let active = left.active_player;
        disenchant_by(&mut left, active, host);
        assert!(loads(&changed(&left)), "{case:?}");

        if !other_face {
            becomes_a_strix_like_curie(&mut state, actor, host);
            assert!(loads(&serde_json::to_value(&state).unwrap()), "{case:?}");
            assert!(loads(&changed(&state)), "{case:?}");
        }
    }
    assert!(loaded.is_empty(), "{loaded:?}");
}

/// `actor` casts Superior Spider-Man, who enters as a copy of the Baleful
/// Strix in their graveyard.
fn spider_man_as_strix(state: &mut GameState, actor: PlayerId) -> ObjectId {
    put(state, actor, "Baleful Strix", Zone::Graveyard);
    let spider_man = put(state, actor, "Superior Spider-Man", Zone::Hand);
    pool(state, actor, &[ManaColor::U, ManaColor::B], 2);
    cast(state, spider_man, &[]);
    settle_option(state, 1);
    is_spider_man(state, spider_man);
    spider_man
}

fn is_spider_man(state: &GameState, object: ObjectId) {
    assert_eq!(state.objects.get(object).card_def, id("Baleful Strix"));
    let name = engine::effective_name(state, object);
    assert_eq!(name, "Superior Spider-Man");
    assert_eq!(power_toughness(state, object), (4, 4));
    assert!(has_subtype(state, object, Subtype::Hero));
}

/// Superior Spider-Man entered as Baleful Strix. Saheeli makes him the Stage
/// that Nissa animated, and he uses its ability. He stays that land, and when
/// Nissa animates it, it is a 0/0 and not his 4/4.
#[test]
fn cube_copies_stage_copy_hides_spider_mans_size_and_name() {
    for actor in [P0, P1] {
        let (mut state, nissa, stage) = with_animated_land(actor, "Thespian's Stage");
        let saheeli = put(&mut state, actor, "Saheeli, Sublime Artificer", Zone::Hand);
        pool(&mut state, actor, &[ManaColor::U, ManaColor::R], 1);
        cast(&mut state, saheeli, &[]);
        settled(&mut state);
        let spider_man = spider_man_as_strix(&mut state, actor);
        saheeli_copies(&mut state, saheeli, spider_man, stage);
        shows(&state, actor, spider_man, "Thespian's Stage");
        becomes_volcanic_island(&mut state, actor, spider_man);
        live_and_reloaded(state, |state| {
            to_next_main(state, actor);
            is_plain_volcanic_island(state, spider_man);
            nissa_animates(state, nissa, spider_man);
            assert_eq!(engine::effective_name(state, spider_man), "Volcanic Island");
            assert!(!has_subtype(state, spider_man, Subtype::Hero));
            let dies = ProposedEvent::zone_change(spider_man, Zone::Graveyard);
            event::propose_and_commit(state, dies);
            assert_eq!(
                state.objects.get(spider_man).card_def,
                id("Superior Spider-Man")
            );
        });
    }
}

/// Superior Spider-Man is Gurmag Angler through Saheeli and then Llanowar
/// Elves through Assimilation Aegis. A Metamorph that copies him then is the
/// Elves too. He stays the 1/1 Elves after Saheeli's copy ends beneath, and is
/// himself again without the Aegis.
#[test]
fn cube_copies_aegis_copy_hides_spider_mans_size_after_cleanup() {
    for actor in [P0, P1] {
        let (mut state, saheeli) = with_saheeli(actor);
        let spider_man = spider_man_as_strix(&mut state, actor);
        let angler = put(&mut state, actor, "Gurmag Angler", Zone::Battlefield);
        saheeli_copies(&mut state, saheeli, spider_man, angler);
        let opponent = actor.opponent();
        let elves = put(&mut state, opponent, "Llanowar Elves", Zone::Battlefield);
        let aegis = aegis_exiling(&mut state, actor, elves);
        equip_aegis(&mut state, actor, aegis, spider_man, elves);
        let metamorph = put(&mut state, actor, "Phyrexian Metamorph", Zone::Hand);
        pool(&mut state, actor, &[ManaColor::U], 3);
        cast(&mut state, metamorph, &[]);
        settle_choosing(&mut state, spider_man);
        let is_elves = |state: &GameState, object: ObjectId| {
            assert_eq!(state.objects.get(object).card_def, id("Llanowar Elves"));
            assert_eq!(engine::effective_name(state, object), "Llanowar Elves");
            assert_eq!(power_toughness(state, object), (1, 1), "{actor:?}");
            assert!(!has_subtype(state, object, Subtype::Hero));
        };
        live_and_reloaded(state, |state| {
            is_elves(state, metamorph);
            is_elves(state, spider_man);
            to_next_main(state, actor);
            is_elves(state, spider_man);
            assert!(!has_type(state, spider_man, CardType::Artifact));
            disenchant_by(state, actor, aegis);
            is_spider_man(state, spider_man);
        });
    }
}

/// The token that Vaultborn Tyrant leaves is an artifact. As a copy of
/// Llanowar Elves through Assimilation Aegis it is not.
#[test]
fn cube_copies_aegis_copy_hides_that_the_tyrants_token_is_an_artifact() {
    for actor in [P0, P1] {
        let mut state = main_phase_of(actor);
        let (token, own) = copy_host(&mut state, actor, true);
        let opponent = actor.opponent();
        let elves = put(&mut state, opponent, "Llanowar Elves", Zone::Battlefield);
        let aegis = aegis_exiling(&mut state, actor, elves);
        equip_aegis(&mut state, actor, aegis, token, elves);
        live_and_reloaded(state, |state| {
            next(state);
            assert!(has_type(state, token, CardType::Creature));
            assert!(!has_type(state, token, CardType::Artifact), "{actor:?}");
            disenchant_by(state, actor, aegis);
            shows(state, actor, token, own);
        });
    }
}

/// Saheeli makes `actor`'s Mind Stone, their Superior Spider-Man or the artifact token
/// that Vaultborn Tyrant left a Thespian's Stage. Its ability then makes it a Volcanic
/// Island for good. Metamorph returns as a copy of that land, in the same turn or in a
/// later one, after Saheeli's copy has ended. Returns the land and the Metamorph.
fn metamorph_of_a_covered_saheeli_copy(
    actor: PlayerId,
    beneath: &str,
    later: bool,
) -> (GameState, ObjectId, ObjectId) {
    let (mut state, saheeli) = with_saheeli(actor);
    let host = match beneath {
        "Mind Stone" => put(&mut state, actor, beneath, Zone::Battlefield),
        "Superior Spider-Man" => spider_man_as_strix(&mut state, actor),
        "Vaultborn Tyrant" => copy_host(&mut state, actor, true).0,
        other => panic!("unexpected permanent: {other}"),
    };
    let stage = put(&mut state, actor, "Thespian's Stage", Zone::Battlefield);
    coating_targets(&mut state, actor, stage);
    saheeli_copies(&mut state, saheeli, host, stage);
    becomes_volcanic_island(&mut state, actor, host);
    if later {
        to_next_main(&mut state, actor);
        is_plain_volcanic_island(&state, host);
    }
    coating_targets(&mut state, actor, host);
    let metamorph = metamorph_returns_as(&mut state, actor, host);
    (state, host, metamorph)
}

/// The Metamorph has nothing of what lies beneath the Stage's copy, and the save loads.
fn metamorph_copies_what_a_stage_copy_covers(beneath: &str, later: bool) {
    for actor in [P0, P1] {
        let (state, host, metamorph) = metamorph_of_a_covered_saheeli_copy(actor, beneath, later);
        live_and_reloaded(state, |state| {
            assert!(matches!(next(state), Decision::CastSpellOrPass { .. }));
            shows(state, actor, metamorph, "Volcanic Island");
            assert!(!has_type(state, metamorph, CardType::Creature));
            assert!(!has_subtype(state, metamorph, Subtype::Hero));
            to_next_main(state, actor);
            shows(state, actor, metamorph, "Volcanic Island");
            is_plain_volcanic_island(state, host);
        });
    }
}

#[test]
fn cube_copies_metamorph_copies_a_mind_stone_under_a_stage_copy() {
    metamorph_copies_what_a_stage_copy_covers("Mind Stone", false);
}

#[test]
fn cube_copies_metamorph_copies_spider_man_under_a_stage_copy() {
    metamorph_copies_what_a_stage_copy_covers("Superior Spider-Man", false);
}

#[test]
fn cube_copies_metamorph_copies_spider_man_under_a_stage_copy_next_turn() {
    metamorph_copies_what_a_stage_copy_covers("Superior Spider-Man", true);
}

#[test]
fn cube_copies_metamorph_copies_a_tyrants_token_under_a_stage_copy() {
    metamorph_copies_what_a_stage_copy_covers("Vaultborn Tyrant", false);
}

#[test]
fn cube_copies_metamorph_copies_a_tyrants_token_under_a_stage_copy_next_turn() {
    metamorph_copies_what_a_stage_copy_covers("Vaultborn Tyrant", true);
}

/// The permanent beneath and whether Saheeli's copy has ended, for the two tests below.
const COVERED_SAHEELI_COPIES: [(&str, bool); 2] =
    [("Superior Spider-Man", false), ("Vaultborn Tyrant", true)];

/// Applies `change` to the two receipts that `save` has of Metamorph's copy.
fn change_metamorph_receipts(save: &mut Value, change: impl Fn(&mut Value)) {
    let mut receipts = 0;
    for event in save["engine"]["event_history"].as_array_mut().unwrap() {
        let Some(entry) = event.get_mut("MeddlingMageEntryV1") else {
            continue;
        };
        for row in ["NoncastCopyPrepared", "MetamorphCopied"] {
            if let Some(row) = entry["journal"].get_mut(row) {
                change(row);
                receipts += 1;
            }
        }
    }
    assert_eq!(receipts, 2);
}

/// Whether `save` loads. If not, the game stops.
fn loads(save: &Value) -> bool {
    let mut loaded: GameState = serde_json::from_value(save.clone()).unwrap();
    match engine::advance_until_decision(&mut loaded) {
        Decision::CastSpellOrPass { .. } => true,
        Decision::Halted { .. } => false,
        other => panic!("unexpected decision: {other:?}"),
    }
}

/// A save changed to say that Metamorph copied a Tropical Island is refused, because the
/// permanent never was one. It loads if the save also says that it was.
#[test]
fn cube_copies_load_refuses_a_land_the_stage_copy_never_was() {
    for (actor, (beneath, later)) in [P0, P1]
        .into_iter()
        .flat_map(|actor| COVERED_SAHEELI_COPIES.map(|case| (actor, case)))
    {
        let (mut state, host, metamorph) =
            metamorph_of_a_covered_saheeli_copy(actor, beneath, later);
        next(&mut state);
        let volcanic = id("Volcanic Island");
        let tropical = id("Tropical Island");
        let shown = ObjectStateV4::from_card_def(tropical);
        let live = state.objects.get_mut(metamorph);
        live.card_def = tropical;
        live.name = "Tropical Island".into();
        live.v4.effective_subtype_ids = shown.effective_subtype_ids;
        let row = |object: ObjectId, card: u16| {
            let generation = state.objects.get(object).zone_change_count;
            serde_json::json!([object.0, generation, card])
        };
        let mut save = serde_json::to_value(&state).unwrap();
        change_metamorph_receipts(&mut save, |receipt| {
            assert_eq!(receipt["copy"]["copied"]["card_def"], volcanic);
            receipt["copy"]["copied"]["card_def"] = tropical.into();
            if let Some(entrant) = receipt.get_mut("entrant") {
                entrant["card_def"] = tropical.into();
            }
        });
        let had = &mut save["standard_v1"]["copied_card_defs"];
        let mut had = had.as_array_mut().unwrap().iter_mut();
        *had.find(|had| **had == row(metamorph, volcanic)).unwrap() = row(metamorph, tropical);
        assert!(!loads(&save), "{actor:?} {beneath}");

        let had = &mut save["standard_v1"]["copied_card_defs"];
        had.as_array_mut().unwrap().push(row(host, tropical));
        assert!(loads(&save), "{actor:?} {beneath}");
    }
}

/// A save changed to say that Metamorph has the exception beneath the Stage's copy is
/// refused.
#[test]
fn cube_copies_load_refuses_an_exception_beneath_the_stage_copy() {
    for (actor, (beneath, later)) in [P0, P1]
        .into_iter()
        .flat_map(|actor| COVERED_SAHEELI_COPIES.map(|case| (actor, case)))
    {
        let (mut state, _, metamorph) = metamorph_of_a_covered_saheeli_copy(actor, beneath, later);
        next(&mut state);
        let mut save = serde_json::to_value(&state).unwrap();
        assert!(loads(&save), "{actor:?} {beneath}");
        let exception = serde_json::json!({ "added_artifact": true });
        change_metamorph_receipts(&mut save, |receipt| {
            assert!(receipt["copy"].get("values").is_none());
            receipt["copy"]["values"] = serde_json::json!({
                "card_def": id("Volcanic Island"),
                "face_index": 0,
                "mods": exception,
                "copied_end_step_sacrifices_v1": 0,
                "copied_nightmare_v1": false,
                "prototyped": false,
            });
        });
        let link = serde_json::json!({
            "object": metamorph.0,
            "zone_change_count": state.objects.get(metamorph).zone_change_count,
        });
        let mods = &mut save["eternal_v1"]["c8b"]["copy_mods"];
        let mods = mods.as_array_mut().unwrap();
        mods.push(serde_json::json!([link, exception]));
        assert!(!loads(&save), "{actor:?} {beneath}");
    }
}

// ---- More orders, older saves and load checks -------------------------------------------

/// The save of `state` as it was before the order was kept, loaded.
fn loaded_without_orders(state: &GameState) -> GameState {
    let mut save = serde_json::to_value(state).unwrap();
    let eternal = save["eternal_v1"].as_object_mut().unwrap();
    assert!(eternal.remove("copy_order").is_some());
    let mut old: GameState = serde_json::from_value(save).unwrap();
    assert!(matches!(next(&mut old), Decision::CastSpellOrPass { .. }));
    old
}

/// Casts a second Saheeli for `actor` and keeps it.
fn second_saheeli(state: &mut GameState, actor: PlayerId) -> ObjectId {
    let second = put(state, actor, "Saheeli, Sublime Artificer", Zone::Hand);
    pool(state, actor, &[ManaColor::U, ManaColor::R], 1);
    cast(state, second, &[]);
    settle_with(state, |_, decision| match decision {
        Decision::ChooseLegendPermanent { .. } => Action::ChooseLegendPermanent(second),
        other => panic!("unexpected choice: {other:?}"),
    });
    assert_eq!(zone(state, second), Zone::Battlefield);
    second
}

/// Baleful Strix is Myr Enforcer through one Assimilation Aegis, then Gurmag
/// Angler through Saheeli, then Llanowar Elves through a second Aegis. In
/// every order of ending, the newest copy that is left shows.
#[test]
fn cube_copies_saheeli_copy_between_two_aegis_copies_ends_in_every_order() {
    const LAYERS: [&str; 3] = ["Myr Enforcer", "Gurmag Angler", "Llanowar Elves"];
    for actor in [P0, P1] {
        for order in [
            [0, 1, 2],
            [0, 2, 1],
            [1, 0, 2],
            [1, 2, 0],
            [2, 0, 1],
            [2, 1, 0],
        ] {
            let (mut state, saheeli) = with_saheeli(actor);
            let (host, own) = copy_host(&mut state, actor, false);
            let opponent = actor.opponent();
            let enforcer = put(&mut state, opponent, LAYERS[0], Zone::Battlefield);
            let angler = put(&mut state, actor, LAYERS[1], Zone::Battlefield);
            let elves = put(&mut state, opponent, LAYERS[2], Zone::Battlefield);
            let older = aegis_exiling(&mut state, actor, enforcer);
            let newer = aegis_exiling(&mut state, actor, elves);
            equip_aegis(&mut state, actor, older, host, enforcer);
            saheeli_copies(&mut state, saheeli, host, angler);
            equip_aegis(&mut state, actor, newer, host, elves);
            live_and_reloaded(state, |state| {
                let mut left: Vec<usize> = vec![0, 1, 2];
                for ended in order {
                    let newest = LAYERS[*left.last().unwrap()];
                    assert_eq!(state.objects.get(host).card_def, id(newest), "{order:?}");
                    match ended {
                        0 => disenchant_by(state, actor, older),
                        1 => to_next_main(state, actor),
                        _ => disenchant_by(state, actor, newer),
                    }
                    left.retain(|&layer| layer != ended);
                }
                shows(state, actor, host, own);
                assert!(saved_orders(state).is_empty());
            });
        }
    }
}

/// Saheeli makes Mind Stone a Shifting Woodland, whose ability makes it a
/// Baleful Strix. A second Saheeli makes it Gurmag Angler. Her older copy ends
/// beneath Woodland's, which then hides the Mind Stone itself.
#[test]
fn cube_copies_saheeli_copy_ends_beneath_a_woodland_copy() {
    for actor in [P0, P1] {
        let (mut state, saheeli) = with_saheeli(actor);
        let stone = put(&mut state, actor, "Mind Stone", Zone::Battlefield);
        let woodland = put(&mut state, actor, "Shifting Woodland", Zone::Battlefield);
        coating_targets(&mut state, actor, woodland);
        saheeli_copies(&mut state, saheeli, stone, woodland);
        for card in ["Lightning Bolt", "Island"] {
            put(&mut state, actor, card, Zone::Graveyard);
        }
        let strix = put(&mut state, actor, "Baleful Strix", Zone::Graveyard);
        woodland_becomes(&mut state, actor, stone, strix);
        let angler = put(&mut state, actor, "Gurmag Angler", Zone::Battlefield);
        let second = second_saheeli(&mut state, actor);
        saheeli_copies(&mut state, second, stone, angler);
        assert_eq!(
            saved_orders(&state),
            [(stone, vec!["Woodland".to_owned(), "Saheeli".to_owned()])]
        );
        live_and_reloaded(state, |state| {
            shows(state, actor, stone, "Gurmag Angler");
            to_next_main(state, actor);
            shows(state, actor, stone, "Mind Stone");
            assert!(saved_orders(state).is_empty());
        });
    }
}

/// A permanent with two copy effects counts as its own card for Cavern of
/// Souls, whichever effect made the older copy.
#[test]
fn cube_copies_creature_types_come_from_beneath_two_copies() {
    use mtg_kernel::eternal_cards_v1::e3::cavern_type_options;

    for actor in [P0, P1] {
        for oldest in ["Aegis", "Saheeli", "Curie"] {
            let (mut state, saheeli) = with_saheeli(actor);
            let own = match oldest {
                "Curie" => "Curie, Emergent Intelligence",
                _ => "Harrier Strix",
            };
            let host = put(&mut state, actor, own, Zone::Battlefield);
            if oldest == "Curie" {
                let strix = put(&mut state, actor, "Baleful Strix", Zone::Battlefield);
                pool(&mut state, actor, &[ManaColor::U], 1);
                activate(&mut state, host, 0, &[]);
                settle_choosing(&mut state, strix);
                shows(&state, actor, host, "Baleful Strix");
            } else {
                coating_targets(&mut state, actor, host);
            }
            let angler = put(&mut state, actor, "Gurmag Angler", Zone::Battlefield);
            let opponent = actor.opponent();
            let enforcer = put(&mut state, opponent, "Myr Enforcer", Zone::Battlefield);
            let aegis = aegis_exiling(&mut state, actor, enforcer);
            let types = cavern_type_options(&state, actor);
            let own_type = if oldest == "Curie" {
                Subtype::Robot
            } else {
                Subtype::Bird
            };
            let offers = |wanted: Subtype| types.iter().any(|t| t.same_subtype_as(wanted));
            assert!(offers(own_type), "{oldest}");
            assert!(!offers(Subtype::Myr), "{oldest}");
            if oldest == "Aegis" {
                equip_aegis(&mut state, actor, aegis, host, enforcer);
                saheeli_copies(&mut state, saheeli, host, angler);
            } else {
                saheeli_copies(&mut state, saheeli, host, angler);
                equip_aegis(&mut state, actor, aegis, host, enforcer);
            }
            live_and_reloaded(state, |state| {
                next(state);
                assert_eq!(saved_orders(state).len(), 1);
                assert_eq!(cavern_type_options(state, actor), types, "{oldest}");
            });
        }
    }
}

/// Two Shifting Woodlands are copies this turn. One of them uses the Curie
/// ability it copied and stays the Myr Enforcer. The other one still ends its
/// copy at cleanup.
#[test]
fn cube_copies_a_lasting_copy_ends_only_its_own_woodland_copy() {
    for actor in [P0, P1] {
        let (mut state, _, other) = woodland_as_strix(actor);
        let woodland = put(&mut state, actor, "Shifting Woodland", Zone::Battlefield);
        let curie = "Curie, Emergent Intelligence";
        let curie = put(&mut state, actor, curie, Zone::Graveyard);
        woodland_becomes(&mut state, actor, woodland, curie);
        let enforcer = put(&mut state, actor, "Myr Enforcer", Zone::Battlefield);
        pool(&mut state, actor, &[ManaColor::U], 1);
        activate(&mut state, woodland, 0, &[]);
        settle_choosing(&mut state, enforcer);
        shows(&state, actor, woodland, "Myr Enforcer");
        live_and_reloaded(state, |state| {
            shows(state, actor, other, "Baleful Strix");
            to_next_main(state, actor);
            shows(state, actor, woodland, "Myr Enforcer");
            assert_eq!(state.objects.get(other).card_def, id("Shifting Woodland"));
        });
    }
}

/// Saheeli makes Mind Stone the Stage that Nissa animated. A Phyrexian
/// Metamorph returned with Reanimate copies it, and then the Stone uses
/// Stage's ability. That copy has no end and replaces Saheeli's, so her record
/// is gone when the game is loaded in the same turn.
#[test]
fn cube_copies_load_accepts_a_copied_saheeli_copy_that_was_replaced() {
    for actor in [P0, P1] {
        let (mut state, _, stage) = with_animated_land(actor, "Thespian's Stage");
        let saheeli = put(&mut state, actor, "Saheeli, Sublime Artificer", Zone::Hand);
        pool(&mut state, actor, &[ManaColor::U, ManaColor::R], 1);
        cast(&mut state, saheeli, &[]);
        settled(&mut state);
        let stone = put(&mut state, actor, "Mind Stone", Zone::Battlefield);
        saheeli_copies(&mut state, saheeli, stone, stage);
        let metamorph = put(&mut state, actor, "Phyrexian Metamorph", Zone::Graveyard);
        let reanimate = put(&mut state, actor, "Reanimate", Zone::Hand);
        pool(&mut state, actor, &[ManaColor::B], 0);
        cast(&mut state, reanimate, &[Target::Object(metamorph)]);
        settle_choosing(&mut state, stone);
        shows(&state, actor, metamorph, "Thespian's Stage");
        becomes_volcanic_island(&mut state, actor, stone);
        live_and_reloaded(state, |state| {
            priority(state);
            shows(state, actor, metamorph, "Thespian's Stage");
            to_next_main(state, actor);
            is_plain_volcanic_island(state, stone);
            shows(state, actor, metamorph, "Thespian's Stage");
        });
    }
}

/// In an older save a Shifting Woodland is Baleful Strix and then Llanowar
/// Elves without their order. A second Saheeli's copy keeps the first one's
/// record, as it did then, so the Strix is back at cleanup.
#[test]
fn cube_copies_old_save_keeps_its_record_under_another_saheeli_copy() {
    for actor in [P0, P1] {
        let (state, woodland) = woodland_as_strix_as_elves(actor);
        let mut old = loaded_without_orders(&state);
        let angler = put(&mut old, actor, "Gurmag Angler", Zone::Battlefield);
        let second = second_saheeli(&mut old, actor);
        saheeli_copies(&mut old, second, woodland, angler);
        shows(&old, actor, woodland, "Gurmag Angler");
        assert!(saved_orders(&old).is_empty());
        pass_until(&mut old, |s| s.active_player != actor);
        assert_eq!(old.objects.get(woodland).card_def, id("Baleful Strix"));
    }
}

/// In an older save a Shifting Woodland is Baleful Strix and then Curie
/// through Saheeli, without their order. The copy that Curie's ability makes
/// still ends at cleanup, because Saheeli's record stays.
#[test]
fn cube_copies_old_save_ends_a_curie_copy_with_saheelis() {
    for actor in [P0, P1] {
        let (mut state, saheeli, woodland) = woodland_as_strix(actor);
        let curie = "Curie, Emergent Intelligence";
        let curie = put(&mut state, actor, curie, Zone::Battlefield);
        saheeli_copies(&mut state, saheeli, woodland, curie);
        let mut old = loaded_without_orders(&state);
        let enforcer = put(&mut old, actor, "Myr Enforcer", Zone::Battlefield);
        pool(&mut old, actor, &[ManaColor::U], 1);
        activate(&mut old, woodland, 0, &[]);
        settle_choosing(&mut old, enforcer);
        assert_eq!(old.objects.get(woodland).card_def, id("Myr Enforcer"));
        pass_until(&mut old, |s| s.active_player != actor);
        assert_eq!(old.objects.get(woodland).card_def, id("Baleful Strix"));
        let dies = ProposedEvent::zone_change(woodland, Zone::Graveyard);
        event::propose_and_commit(&mut old, dies);
        assert_eq!(old.objects.get(woodland).card_def, id("Shifting Woodland"));
    }
}

/// In an older save Curie is a Baleful Strix through her own ability and then
/// Llanowar Elves through Saheeli, without their order. She still draws, as
/// she did then.
#[test]
fn cube_copies_old_save_of_a_covered_curie_draws_as_before() {
    for actor in [P0, P1] {
        let (mut state, saheeli) = with_saheeli(actor);
        let curie = "Curie, Emergent Intelligence";
        let curie = put(&mut state, actor, curie, Zone::Battlefield);
        let strix = put(&mut state, actor, "Baleful Strix", Zone::Battlefield);
        pool(&mut state, actor, &[ManaColor::U], 1);
        activate(&mut state, curie, 0, &[]);
        settle_choosing(&mut state, strix);
        let elves = put(&mut state, actor, "Llanowar Elves", Zone::Battlefield);
        saheeli_copies(&mut state, saheeli, curie, elves);
        let mut old = loaded_without_orders(&state);
        assert_eq!(
            cards_drawn_attacking(&mut old, actor, curie),
            1,
            "{actor:?}"
        );
    }
}

/// More rows that don't fit: a copy too many from the list that Stage, Curie
/// and Woodland share, only Aegis copies, another Aegis attachment, and a
/// permanent that doesn't exist.
#[test]
fn cube_copies_load_refuses_more_rows_that_do_not_fit() {
    let halts = |save: &Value| {
        let mut loaded: GameState = serde_json::from_value(save.clone()).unwrap();
        let decision = engine::advance_until_decision(&mut loaded);
        assert!(
            matches!(decision, Decision::Halted { .. }),
            "{}: {decision:?}",
            save["eternal_v1"]["copy_order"]
        );
    };
    let (state, _) = woodland_as_strix_as_elves(P0);
    let save = serde_json::to_value(&state).unwrap();
    let mut extra = save.clone();
    extra["eternal_v1"]["copy_order"][0]["copies"] =
        serde_json::json!(["Stage", "Woodland", "Saheeli"]);
    halts(&extra);
    let mut nowhere = save;
    nowhere["eternal_v1"]["copy_order"][0]["host"]["object"] = 9999.into();
    halts(&nowhere);

    let (mut state, saheeli) = with_saheeli(P0);
    let (host, _) = copy_host(&mut state, P0, false);
    let angler = put(&mut state, P0, "Gurmag Angler", Zone::Battlefield);
    let enforcer = put(&mut state, P1, "Myr Enforcer", Zone::Battlefield);
    let aegis = aegis_exiling(&mut state, P0, enforcer);
    equip_aegis(&mut state, P0, aegis, host, enforcer);
    saheeli_copies(&mut state, saheeli, host, angler);
    let save = serde_json::to_value(&state).unwrap();
    assert!(matches!(
        next(&mut reload(&state)),
        Decision::CastSpellOrPass { .. }
    ));
    let copies = &save["eternal_v1"]["copy_order"][0]["copies"];
    let mut only_aegis = save.clone();
    only_aegis["eternal_v1"]["copy_order"][0]["copies"] = serde_json::json!([copies[0], copies[0]]);
    halts(&only_aegis);
    let timestamp = copies[0]["Aegis"]["attachment_timestamp"].as_u64().unwrap();
    let mut other = save.clone();
    other["eternal_v1"]["copy_order"][0]["copies"][0]["Aegis"]["attachment_timestamp"] =
        (timestamp + 1).into();
    halts(&other);
}

// ---- The ward of a face-down creature under Assimilation Aegis -------------------------

/// `actor` turns `object` face up, with mana for any cost in these tests.
fn turn_up(state: &mut GameState, actor: PlayerId, object: ObjectId) {
    assert!(state.objects.get(object).v4.face_down_v1.is_some());
    pool(state, actor, &[ManaColor::U, ManaColor::B, ManaColor::G], 6);
    assert!(activatable(state, object, 255));
    act(state, Action::ActivateAbility(object, 255));
    settle_first(state);
    assert!(state.objects.get(object).v4.face_down_v1.is_none());
}

/// Face down, `object` keeps the ward number 0. Face up, both players see the
/// ward of the card it shows: 4 for Kappa Cannoneer, 0 for the others here.
fn ward_fits(state: &GameState, object: ObjectId) {
    let live = state.objects.get(object);
    if live.v4.face_down_v1.is_some() {
        assert_eq!(live.v4.ward_generic, 0);
    } else {
        let kappa = live.card_def == id("Kappa Cannoneer");
        assert_eq!(shown_ward(state, object), if kappa { 4 } else { 0 });
    }
}

/// A manifested Kappa Cannoneer is equipped with an Aegis that exiled Myr
/// Enforcer, and it is turned face up. Once the Aegis is gone, it is a Kappa
/// Cannoneer with ward 4.
#[test]
fn cube_copies_kappa_turned_up_under_an_aegis_shows_its_ward_afterwards() {
    for actor in [P0, P1] {
        for turned_up in [true, false] {
            let (mut state, kappa) = manifested_kappa(actor);
            to_main_of(&mut state, actor);
            let opponent = actor.opponent();
            let enforcer = put(&mut state, opponent, "Myr Enforcer", Zone::Battlefield);
            let aegis = aegis_exiling(&mut state, actor, enforcer);
            equip_aegis(&mut state, actor, aegis, kappa, enforcer);
            ward_fits(&state, kappa);
            if turned_up {
                turn_up(&mut state, actor, kappa);
                assert_eq!(state.objects.get(kappa).card_def, id("Myr Enforcer"));
                ward_fits(&state, kappa);
            }
            live_and_reloaded(state, |state| {
                disenchant_by(state, actor, aegis);
                assert_eq!(state.objects.get(kappa).card_def, id("Kappa Cannoneer"));
                ward_fits(state, kappa);
                if !turned_up {
                    turn_up(state, actor, kappa);
                }
                assert_eq!(shown_ward(state, kappa), 4, "{actor:?} {turned_up}");
            });
        }
    }
}

/// The Aegis exiled the opponent's Kappa Cannoneer. The manifested creature it
/// equips has no ward number while it is face down, and ward 4 once it is face
/// up.
#[test]
fn cube_copies_aegis_gives_a_face_down_creature_no_ward_number() {
    for actor in [P0, P1] {
        let (mut state, hidden) = manifested_kappa(actor);
        to_main_of(&mut state, actor);
        let opponent = actor.opponent();
        let exiled = put(&mut state, opponent, "Kappa Cannoneer", Zone::Battlefield);
        let aegis = put(&mut state, actor, "Assimilation Aegis", Zone::Hand);
        // Four more for the ward.
        pool(&mut state, actor, &[ManaColor::U, ManaColor::W], 5);
        cast(&mut state, aegis, &[]);
        settle_with(&mut state, |_, decision| match decision {
            Decision::ChooseTargets { legal_targets, .. } => {
                assert!(legal_targets.contains(&Target::Object(exiled)));
                Action::ChooseTarget(Target::Object(exiled))
            }
            Decision::ChooseEffectBoolean { .. } => Action::ChooseEffectBoolean(true),
            other => panic!("unexpected choice: {other:?}"),
        });
        assert_eq!(zone(&state, exiled), Zone::Exile);
        equip_aegis(&mut state, actor, aegis, hidden, exiled);
        ward_fits(&state, hidden);
        live_and_reloaded(state.clone(), |state| {
            disenchant_by(state, actor, aegis);
            assert!(state.objects.get(hidden).v4.face_down_v1.is_some());
            ward_fits(state, hidden);
        });
        live_and_reloaded(state, |state| {
            turn_up(state, actor, hidden);
            assert_eq!(shown_ward(state, hidden), 4);
            disenchant_by(state, actor, aegis);
            assert_eq!(shown_ward(state, hidden), 4);
        });
    }
}

/// Disguise gives a face-down Flourishing Bloom-Kin ward 2, also under an Aegis
/// that exiled another one. Turned face up, it has no ward, and none comes back
/// when the Aegis leaves.
#[test]
fn cube_copies_disguised_creature_has_no_ward_after_it_is_turned_up_and_the_aegis_leaves() {
    let ward_two = |state: &GameState, bloom: ObjectId| {
        assert_eq!(state.objects.get(bloom).v4.ward_generic, 2);
        assert_eq!(shown_ward(state, bloom), 2);
    };
    for actor in [P0, P1] {
        for turned_up in [true, false] {
            let mut state = main_phase_of(actor);
            let opponent = actor.opponent();
            let name = "Flourishing Bloom-Kin";
            // Face up, it is 0/0 without a Forest.
            for player in [P0, P1] {
                put(&mut state, player, "Forest", Zone::Battlefield);
            }
            let exiled = put(&mut state, opponent, name, Zone::Battlefield);
            let bloom = put(&mut state, actor, name, Zone::Hand);
            pool(&mut state, actor, &[], 3);
            cast(&mut state, bloom, &[]);
            settle_with(&mut state, |_, decision| match decision {
                Decision::ChooseCastMode { options, .. } => {
                    assert!(options.contains(&engine::CastMode::Alternative));
                    Action::ChooseCastMode(engine::CastMode::Alternative)
                }
                other => panic!("unexpected choice: {other:?}"),
            });
            assert!(state.objects.get(bloom).v4.face_down_v1.is_some());
            ward_two(&state, bloom);
            let aegis = aegis_exiling(&mut state, actor, exiled);
            equip_aegis(&mut state, actor, aegis, bloom, exiled);
            ward_two(&state, bloom);
            if turned_up {
                turn_up(&mut state, actor, bloom);
                assert_eq!(shown_ward(&state, bloom), 0);
            }
            live_and_reloaded(state, |state| {
                disenchant_by(state, actor, aegis);
                if turned_up {
                    assert_eq!(shown_ward(state, bloom), 0, "{actor:?}");
                } else {
                    ward_two(state, bloom);
                }
            });
        }
    }
}

/// Before copies kept a face-down creature's ward, the Aegis gave it the ward
/// of its card: none for Flourishing Bloom-Kin. In such a save the creature has
/// ward 2 from disguise again when the Aegis leaves.
#[test]
fn cube_copies_old_save_gives_a_disguised_creature_its_ward_back_without_the_aegis() {
    for actor in [P0, P1] {
        let mut state = main_phase_of(actor);
        let name = "Flourishing Bloom-Kin";
        // Face up, the opponent's is 0/0 without a Forest.
        put(&mut state, actor.opponent(), "Forest", Zone::Battlefield);
        let exiled = put(&mut state, actor.opponent(), name, Zone::Battlefield);
        let bloom = put(&mut state, actor, name, Zone::Hand);
        pool(&mut state, actor, &[], 3);
        cast(&mut state, bloom, &[]);
        settle_with(&mut state, |_, decision| match decision {
            Decision::ChooseCastMode { .. } => {
                Action::ChooseCastMode(engine::CastMode::Alternative)
            }
            other => panic!("unexpected choice: {other:?}"),
        });
        let aegis = aegis_exiling(&mut state, actor, exiled);
        equip_aegis(&mut state, actor, aegis, bloom, exiled);
        assert!(state.objects.get(bloom).v4.face_down_v1.is_some());
        state.objects.get_mut(bloom).v4.ward_generic = 0;
        live_and_reloaded(state, |state| {
            disenchant_by(state, actor, aegis);
            assert_eq!(state.objects.get(bloom).v4.ward_generic, 2, "{actor:?}");
            assert_eq!(shown_ward(state, bloom), 2, "{actor:?}");
        });
    }
}

/// A creature cast face down with morph has no ward, also when an Aegis makes it
/// a copy of a card with disguise: its own card decides. The Bolt kills it.
#[test]
fn cube_copies_face_down_ward_follows_the_card_beneath_the_aegis() {
    let mut state = main_phase_of(P0);
    let bloom = "Flourishing Bloom-Kin";
    let exiled = put(&mut state, P1, bloom, Zone::Battlefield);
    // Face up, Bloom-Kin is 0/0 without a Forest.
    put(&mut state, P1, "Forest", Zone::Battlefield);
    let angel = put(&mut state, P0, "Exalted Angel", Zone::Hand);
    pool(&mut state, P0, &[], 3);
    cast(&mut state, angel, &[]);
    settle_with(&mut state, |_, decision| match decision {
        Decision::ChooseCastMode { .. } => Action::ChooseCastMode(engine::CastMode::Alternative),
        other => panic!("unexpected choice: {other:?}"),
    });
    assert!(state.objects.get(angel).v4.face_down_v1.is_some());
    let aegis = aegis_exiling(&mut state, P0, exiled);
    equip_aegis(&mut state, P0, aegis, angel, exiled);
    live_and_reloaded(state, |state| {
        let bolt = opponent_bolts(state, Target::Object(angel));
        settle_first(state);
        assert_eq!(zone(state, bolt), Zone::Graveyard);
        assert_eq!(zone(state, angel), Zone::Graveyard);
    });
}

/// A manifested Kappa Cannoneer, an artifact through Mycosynth Lattice, is Myr
/// Enforcer through the Aegis and Gurmag Angler through Saheeli, in either
/// order. It is turned face up before the first copy ends or between the two.
/// Whichever ends first, it is a Kappa Cannoneer with ward 4 after both.
#[test]
fn cube_copies_kappa_turned_up_under_two_copies_shows_its_ward_afterwards() {
    for case in 0..16_u32 {
        let actor = if case % 2 == 0 { P0 } else { P1 };
        let aegis_beneath = case / 2 % 2 == 0;
        let aegis_ends_first = case / 4 % 2 == 0;
        let up_before = case / 8 == 0;
        let (mut state, kappa) = manifested_kappa(actor);
        to_main_of(&mut state, actor);
        let opponent = actor.opponent();
        let saheeli = put(&mut state, actor, "Saheeli, Sublime Artificer", Zone::Hand);
        pool(&mut state, actor, &[ManaColor::U, ManaColor::R], 1);
        cast(&mut state, saheeli, &[]);
        settled(&mut state);
        put(&mut state, actor, "Mycosynth Lattice", Zone::Battlefield);
        let angler = put(&mut state, actor, "Gurmag Angler", Zone::Battlefield);
        let enforcer = put(&mut state, opponent, "Myr Enforcer", Zone::Battlefield);
        let aegis = aegis_exiling(&mut state, actor, enforcer);
        if aegis_beneath {
            equip_aegis(&mut state, actor, aegis, kappa, enforcer);
            saheeli_copies(&mut state, saheeli, kappa, angler);
        } else {
            saheeli_copies(&mut state, saheeli, kappa, angler);
            equip_aegis(&mut state, actor, aegis, kappa, enforcer);
        }
        ward_fits(&state, kappa);
        if up_before {
            turn_up(&mut state, actor, kappa);
            ward_fits(&state, kappa);
        }
        live_and_reloaded(state, |state| {
            for aegis_ends in [aegis_ends_first, !aegis_ends_first] {
                if aegis_ends {
                    disenchant_by(state, actor, aegis);
                } else {
                    to_next_main(state, actor);
                }
                ward_fits(state, kappa);
                if state.objects.get(kappa).v4.face_down_v1.is_some() {
                    turn_up(state, actor, kappa);
                    ward_fits(state, kappa);
                }
            }
            assert!(saved_orders(state).is_empty());
            assert_eq!(state.objects.get(kappa).card_def, id("Kappa Cannoneer"));
            assert_eq!(shown_ward(state, kappa), 4, "case {case}");
        });
    }
}

// ---- Copies of Reflection of Kiki-Jiki's token --------------------------------------------

/// The ways to copy a permanent in the tests below.
const COPIERS: [&str; 5] = [
    "Phantasmal Image",
    "Phyrexian Metamorph",
    "Reanimate",
    "Saheeli",
    "Springheart Nantuko",
];

/// `actor` copies their creature `model` with `copier` and gets the copy: a
/// cast Image or Metamorph, a Metamorph returned with Reanimate, a Mind Stone
/// through Saheeli, or Nantuko's token.
fn copy_with(
    state: &mut GameState,
    actor: PlayerId,
    saheeli: ObjectId,
    copier: &str,
    model: ObjectId,
) -> ObjectId {
    let copy = match copier {
        "Phantasmal Image" => {
            let image = put(state, actor, copier, Zone::Hand);
            let mut creatures = [P0, P1]
                .map(|seat| state.players[seat.index()].battlefield.clone())
                .concat();
            creatures.retain(|&object| has_type(state, object, CardType::Creature));
            let at = creatures.iter().position(|&object| object == model);
            pool(state, actor, &[ManaColor::U], 1);
            cast(state, image, &[]);
            settle_option(state, u16::try_from(at.unwrap() + 1).unwrap());
            image
        }
        "Phyrexian Metamorph" => {
            let metamorph = put(state, actor, copier, Zone::Hand);
            pool(state, actor, &[ManaColor::U], 3);
            cast(state, metamorph, &[]);
            settle_choosing(state, model);
            metamorph
        }
        "Reanimate" => {
            let metamorph = put(state, actor, "Phyrexian Metamorph", Zone::Graveyard);
            let reanimate = put(state, actor, copier, Zone::Hand);
            pool(state, actor, &[ManaColor::B], 0);
            cast(state, reanimate, &[Target::Object(metamorph)]);
            settle_choosing(state, model);
            metamorph
        }
        "Saheeli" => {
            let stone = put(state, actor, "Mind Stone", Zone::Battlefield);
            saheeli_copies(state, saheeli, stone, model);
            stone
        }
        "Springheart Nantuko" => {
            let nantuko = put(state, actor, copier, Zone::Hand);
            pool(state, actor, &[ManaColor::G], 1);
            cast_mode(state, nantuko, 1, &[Target::Object(model)]);
            settled(state);
            let before = state.players[actor.index()].battlefield.clone();
            let forest = put(state, actor, "Forest", Zone::Hand);
            pool(state, actor, &[ManaColor::G], 1);
            next(state);
            act(state, Action::PlayLand(forest));
            settle_option(state, 0);
            let mut created = state.players[actor.index()].battlefield.clone();
            created.retain(|&object| object != forest && !before.contains(&object));
            assert_eq!(created.len(), 1);
            created[0]
        }
        other => panic!("unknown copier {other}"),
    };
    assert_eq!(zone(state, copy), Zone::Battlefield);
    assert_eq!(
        state.objects.get(copy).card_def,
        state.objects.get(model).card_def
    );
    copy
}

/// Whether the save of `state` names a copied haste.
fn saves_copied_haste(state: &GameState) -> bool {
    serde_json::to_string(state)
        .unwrap()
        .contains("\"added_haste\"")
}

/// The save of `state` as it was before copies had the haste, loaded. A copy
/// without any other exception had no row and no values in its receipts.
fn loaded_without_copied_haste(state: &GameState) -> GameState {
    fn remove(value: &mut Value) {
        match value {
            Value::Object(fields) => {
                fields.remove("added_haste");
                fields.values_mut().for_each(remove);
            }
            Value::Array(rows) => rows.iter_mut().for_each(remove),
            _ => {}
        }
    }
    assert!(saves_copied_haste(state));
    let mut save = serde_json::to_value(state).unwrap();
    remove(&mut save);
    let none = serde_json::json!({});
    let mods = &mut save["eternal_v1"]["c8b"]["copy_mods"];
    mods.as_array_mut().unwrap().retain(|row| row[1] != none);
    for event in save["engine"]["event_history"].as_array_mut().unwrap() {
        let Some(entry) = event.get_mut("MeddlingMageEntryV1") else {
            continue;
        };
        for row in ["NoncastCopyPrepared", "MetamorphCopied"] {
            if let Some(row) = entry["journal"].get_mut(row) {
                let copy = row["copy"].as_object_mut().unwrap();
                if copy.get("values").is_some_and(|v| v["mods"] == none) {
                    copy.remove("values");
                }
            }
        }
    }
    let mut old: GameState = serde_json::from_value(save).unwrap();
    assert!(matches!(next(&mut old), Decision::CastSpellOrPass { .. }));
    assert!(!saves_copied_haste(&old));
    old
}

/// #1609: Reflection of Kiki-Jiki's token is a copy "except it has haste".
/// That is one of its copiable values (CR 707.9a), so a copy of the token has
/// haste too. The copy isn't sacrificed at the end step. A copy of the
/// creature that Reflection copied has no haste, and its save is as before.
#[test]
fn cube_copies_copy_of_a_reflection_token_has_haste() {
    for (actor, copier) in [P0, P1]
        .into_iter()
        .flat_map(|actor| COPIERS.map(|copier| (actor, copier)))
    {
        let (mut state, saheeli) = with_saheeli(actor);
        let enforcer = put(&mut state, actor, "Myr Enforcer", Zone::Battlefield);
        let token = reflection_copies(&mut state, actor, enforcer, 1)[0];
        assert!(!saves_copied_haste(&state));

        let mut other = state.clone();
        let plain = copy_with(&mut other, actor, saheeli, copier, enforcer);
        assert!(!hasty(&other, plain), "{actor:?} {copier}");
        assert!(!saves_copied_haste(&other), "{actor:?} {copier}");

        let copy = copy_with(&mut state, actor, saheeli, copier, token);
        live_and_reloaded(state, |state| {
            assert!(hasty(state, copy), "{actor:?} {copier}");
            let keywords = engine::effective_keywords(state, copy, Keywords::HASTE);
            assert!(keywords.has(Keywords::HASTE), "{actor:?} {copier}");
            to_main_of(state, actor.opponent());
            let battlefield = &state.players[actor.index()].battlefield;
            assert!(!battlefield.contains(&token), "{actor:?} {copier}");
            assert!(battlefield.contains(&copy), "{actor:?} {copier}");
            // Saheeli's copy ended with the turn.
            let ended = copier == "Saheeli";
            let shown = if ended { "Mind Stone" } else { "Myr Enforcer" };
            assert_eq!(state.objects.get(copy).card_def, id(shown));
            assert_eq!(hasty(state, copy), !ended, "{actor:?} {copier}");
            next(&mut reload(state));
        });
    }
}

/// Esika's Chariot copies Reflection's token as it attacks. The new token has
/// haste and stays after the end step.
#[test]
fn cube_copies_chariots_copy_of_a_reflection_token_has_haste() {
    for actor in [P0, P1] {
        let mut state = main_phase_of(actor);
        let chariot = put(&mut state, actor, "Esika's Chariot", Zone::Battlefield);
        let enforcer = put(&mut state, actor, "Myr Enforcer", Zone::Battlefield);
        let token = reflection_copies(&mut state, actor, enforcer, 1)[0];
        activate(&mut state, chariot, 0, &[]);
        settle_choosing(&mut state, enforcer);
        attack_with(&mut state, vec![chariot], |_, decision| match decision {
            Decision::ChooseTargets { legal_targets, .. } => {
                assert_eq!(legal_targets, &[Target::Object(token)]);
                Some(Action::ChooseTarget(Target::Object(token)))
            }
            _ => None,
        });
        let mut copies = named(&state, actor, "Myr Enforcer");
        copies.retain(|&object| object != enforcer && object != token);
        assert_eq!(copies.len(), 1);
        live_and_reloaded(state, |state| {
            assert!(hasty(state, copies[0]));
            to_main_of(state, actor.opponent());
            assert_eq!(named(state, actor, "Myr Enforcer"), [enforcer, copies[0]]);
            assert!(hasty(state, copies[0]));
        });
    }
}

/// A returned Metamorph copies Reflection's token, and then Saheeli makes the token
/// Llanowar Elves. Her copy hides the haste that the Metamorph has. The save loads.
#[test]
fn cube_copies_load_accepts_a_copied_reflection_token_under_saheelis_copy() {
    for actor in [P0, P1] {
        let (mut state, saheeli) = with_saheeli(actor);
        let enforcer = put(&mut state, actor, "Myr Enforcer", Zone::Battlefield);
        let token = reflection_copies(&mut state, actor, enforcer, 1)[0];
        let metamorph = metamorph_returns_as(&mut state, actor, token);
        let elves = put(&mut state, actor, "Llanowar Elves", Zone::Battlefield);
        saheeli_copies(&mut state, saheeli, token, elves);
        live_and_reloaded(state, |state| {
            next(state);
            shows_card(state, token, id("Llanowar Elves"));
            assert!(!hasty(state, token));
            shows_card(state, metamorph, id("Myr Enforcer"));
            assert!(hasty(state, metamorph));
            to_main_of(state, actor.opponent());
            assert!(hasty(state, metamorph));
            next(&mut reload(state));
        });
    }
}

/// A save from before copies had the haste loads, and its copies go on without
/// it. A new copy of the token in that game has it.
#[test]
fn cube_copies_older_save_of_a_reflection_tokens_copy_plays_on() {
    for (actor, copier) in [P0, P1]
        .into_iter()
        .flat_map(|actor| COPIERS.map(|copier| (actor, copier)))
    {
        let (mut state, saheeli) = with_saheeli(actor);
        let enforcer = put(&mut state, actor, "Myr Enforcer", Zone::Battlefield);
        let token = reflection_copies(&mut state, actor, enforcer, 1)[0];
        let copy = copy_with(&mut state, actor, saheeli, copier, token);
        assert!(hasty(&state, copy));
        live_and_reloaded(loaded_without_copied_haste(&state), |state| {
            assert!(!hasty(state, copy), "{actor:?} {copier}");
            assert!(hasty(state, token));
            let new = copy_with(state, actor, saheeli, "Reanimate", token);
            assert!(hasty(state, new), "{actor:?} {copier}");
            assert!(!hasty(state, copy), "{actor:?} {copier}");
            next(&mut reload(state));
            to_main_of(state, actor.opponent());
            assert_eq!(zone(state, copy), Zone::Battlefield, "{actor:?} {copier}");
            assert!(!hasty(state, copy), "{actor:?} {copier}");
            assert!(hasty(state, new), "{actor:?} {copier}");
        });
    }
}

/// The copied haste belongs to the copy. While Phyrexian Metamorph shows a
/// newer copy it has no haste, and it is back when that copy ends.
#[test]
fn cube_copies_newer_copy_hides_the_copied_haste() {
    for (actor, copier, through_aegis) in [P0, P1].into_iter().flat_map(|actor| {
        [
            (actor, "Phyrexian Metamorph", false),
            (actor, "Phyrexian Metamorph", true),
            (actor, "Reanimate", false),
            (actor, "Reanimate", true),
        ]
    }) {
        let (mut state, saheeli) = with_saheeli(actor);
        let enforcer = put(&mut state, actor, "Myr Enforcer", Zone::Battlefield);
        let token = reflection_copies(&mut state, actor, enforcer, 1)[0];
        let copy = copy_with(&mut state, actor, saheeli, copier, token);
        if through_aegis {
            let opponent = actor.opponent();
            let fanatic = put(&mut state, opponent, "Mogg Fanatic", Zone::Battlefield);
            let aegis = aegis_exiling(&mut state, actor, fanatic);
            equip_aegis(&mut state, actor, aegis, copy, fanatic);
            live_and_reloaded(state, |state| {
                assert!(!hasty(state, copy), "{actor:?} {copier}");
                disenchant_by(state, actor, aegis);
                assert_eq!(state.objects.get(copy).card_def, id("Myr Enforcer"));
                assert!(hasty(state, copy), "{actor:?} {copier}");
            });
        } else {
            let elves = put(&mut state, actor, "Llanowar Elves", Zone::Battlefield);
            saheeli_copies(&mut state, saheeli, copy, elves);
            live_and_reloaded(state, |state| {
                assert!(!hasty(state, copy), "{actor:?} {copier}");
                to_main_of(state, actor.opponent());
                assert_eq!(state.objects.get(copy).card_def, id("Myr Enforcer"));
                assert!(hasty(state, copy), "{actor:?} {copier}");
            });
        }
    }
}

/// Reflection copies a Phantasmal Image that copied nothing and lives through
/// Shared Triumph. If the token then enters as a copy of Llanowar Elves, that
/// copy effect applies after Reflection's and replaces its haste (CR 613.2a,
/// 707.9e). A copy of the token has none either. The token is still sacrificed.
/// If it copies nothing, it has haste.
#[test]
fn cube_copies_reflection_token_that_enters_as_a_copy_has_no_haste() {
    use mtg_kernel::eternal_cards_v1::e3::cavern_type_options;

    for (actor, copier) in [P0, P1].into_iter().flat_map(|actor| {
        [
            None,
            Some("Phantasmal Image"),
            Some("Phyrexian Metamorph"),
            Some("Reanimate"),
        ]
        .map(|copier| (actor, copier))
    }) {
        let (mut state, saheeli) = with_saheeli(actor);
        let image = put(&mut state, actor, "Phantasmal Image", Zone::Hand);
        let triumph = put(&mut state, actor, "Shared Triumph", Zone::Hand);
        let types = cavern_type_options(&state, actor);
        let illusion = types
            .iter()
            .position(|ty| ty.same_subtype_as(Subtype::Illusion));
        pool(&mut state, actor, &[ManaColor::W], 1);
        cast(&mut state, triumph, &[]);
        settle_option(&mut state, u16::try_from(illusion.unwrap()).unwrap());
        let elves = put(&mut state, actor, "Llanowar Elves", Zone::Battlefield);
        pool(&mut state, actor, &[ManaColor::U], 1);
        cast(&mut state, image, &[]);
        settle_option(&mut state, 0);
        assert_eq!(zone(&state, image), Zone::Battlefield);
        assert_eq!(power_toughness(&state, image), (1, 1));

        let fable = "Fable of the Mirror-Breaker";
        let fable = put(&mut state, actor, fable, Zone::Battlefield);
        event::propose_and_commit(&mut state, ProposedEvent::transform_in_place(fable, 1));
        settled(&mut state);
        let before = state.players[actor.index()].battlefield.clone();
        pool(&mut state, actor, &[], 1);
        activate(&mut state, fable, 0, &[Target::Object(image)]);
        // The first option copies nothing. Saheeli's Servo comes before the
        // Elves.
        let mut creatures = [P0, P1]
            .map(|seat| state.players[seat.index()].battlefield.clone())
            .concat();
        creatures.retain(|&object| has_type(&state, object, CardType::Creature));
        let at = creatures.iter().position(|&object| object == elves);
        let option = u16::try_from(at.unwrap() + 1).unwrap();
        settle_option(&mut state, copier.map_or(0, |_| option));
        let mut created = state.players[actor.index()].battlefield.clone();
        created.retain(|object| !before.contains(object));
        assert_eq!(created.len(), 1);
        let token = created[0];
        assert!(state.objects.get(token).v4.is_token);
        let Some(copier) = copier else {
            live_and_reloaded(state, |state| {
                assert_eq!(state.objects.get(token).card_def, id("Phantasmal Image"));
                assert!(hasty(state, token), "{actor:?}");
            });
            continue;
        };
        assert_eq!(
            state.objects.get(token).card_def,
            state.objects.get(elves).card_def
        );
        assert!(has_subtype(&state, token, Subtype::Illusion));
        assert!(!hasty(&state, token), "{actor:?} {copier}");
        let copy = copy_with(&mut state, actor, saheeli, copier, token);
        live_and_reloaded(state, |state| {
            assert!(!hasty(state, token), "{actor:?} {copier}");
            assert!(!hasty(state, copy), "{actor:?} {copier}");
            assert!(!saves_copied_haste(state), "{actor:?} {copier}");
            to_main_of(state, actor.opponent());
            let battlefield = &state.players[actor.index()].battlefield;
            assert!(!battlefield.contains(&token), "{actor:?} {copier}");
            assert!(battlefield.contains(&copy), "{actor:?} {copier}");
            next(&mut reload(state));
        });
    }
}

/// Settles, choosing `model` whenever it is offered as a permanent to copy, and
/// the first name for each Meddling Mage.
fn settle_naming(state: &mut GameState, model: ObjectId) {
    let wanted = Target::Object(model);
    settle_with(state, |_, decision| match decision {
        Decision::ChooseMeddlingMageNameV1 { .. } => Action::ChooseEffectOption(0),
        Decision::ChooseEffectTargets { legal_targets, .. } if legal_targets.contains(&wanted) => {
            Action::ChooseEffectTarget(wanted)
        }
        Decision::ChooseTargets { legal_targets, .. } if legal_targets.contains(&wanted) => {
            Action::ChooseTarget(wanted)
        }
        other => first_answer(other),
    });
}

/// Phyrexian Metamorph copies a Meddling Mage by its own route, because the
/// name is chosen before it enters. As a copy of Reflection's token of a Mage
/// it has haste too, cast or returned with Reanimate.
#[test]
fn cube_copies_metamorph_as_a_reflection_token_of_meddling_mage_has_haste() {
    for (actor, cast_it) in [(P0, true), (P0, false), (P1, true), (P1, false)] {
        let mut state = main_phase_of(actor);
        let mage = put(&mut state, actor, "Meddling Mage", Zone::Hand);
        pool(&mut state, actor, &[ManaColor::U, ManaColor::W], 0);
        cast(&mut state, mage, &[]);
        settle_naming(&mut state, mage);
        assert_eq!(zone(&state, mage), Zone::Battlefield);
        let fable = "Fable of the Mirror-Breaker";
        let fable = put(&mut state, actor, fable, Zone::Battlefield);
        event::propose_and_commit(&mut state, ProposedEvent::transform_in_place(fable, 1));
        settled(&mut state);
        pool(&mut state, actor, &[], 1);
        activate(&mut state, fable, 0, &[Target::Object(mage)]);
        settle_naming(&mut state, mage);
        let mut tokens = named(&state, actor, "Meddling Mage");
        tokens.retain(|&object| object != mage);
        assert_eq!(tokens.len(), 1);
        assert!(hasty(&state, tokens[0]));

        let place = if cast_it { Zone::Hand } else { Zone::Graveyard };
        let metamorph = put(&mut state, actor, "Phyrexian Metamorph", place);
        if cast_it {
            pool(&mut state, actor, &[ManaColor::U], 3);
            cast(&mut state, metamorph, &[]);
        } else {
            let reanimate = put(&mut state, actor, "Reanimate", Zone::Hand);
            pool(&mut state, actor, &[ManaColor::B], 0);
            cast(&mut state, reanimate, &[Target::Object(metamorph)]);
        }
        settle_naming(&mut state, tokens[0]);
        assert_eq!(state.objects.get(metamorph).card_def, id("Meddling Mage"));
        live_and_reloaded(state, |state| {
            assert!(hasty(state, metamorph), "{actor:?} {cast_it}");
            to_main_of(state, actor.opponent());
            assert_eq!(zone(state, metamorph), Zone::Battlefield);
            assert!(hasty(state, metamorph), "{actor:?} {cast_it}");
            next(&mut reload(state));
        });
    }
}

/// Oko's +1 makes the token, or a copy of it, a 3/3 Elk without abilities, so
/// it has no haste.
#[test]
fn cube_copies_elk_loses_the_haste_of_a_reflection_token() {
    for (actor, copied) in [(P0, false), (P0, true), (P1, false), (P1, true)] {
        let (mut state, saheeli) = with_saheeli(actor);
        let enforcer = put(&mut state, actor, "Myr Enforcer", Zone::Battlefield);
        let mut elk = reflection_copies(&mut state, actor, enforcer, 1)[0];
        if copied {
            elk = copy_with(&mut state, actor, saheeli, "Phyrexian Metamorph", elk);
        }
        assert!(hasty(&state, elk));
        let oko = put(&mut state, actor, "Oko, Thief of Crowns", Zone::Hand);
        pool(&mut state, actor, &[ManaColor::G, ManaColor::U], 1);
        cast(&mut state, oko, &[]);
        settled(&mut state);
        activate(&mut state, oko, 1, &[Target::Object(elk)]);
        settled(&mut state);
        live_and_reloaded(state, |state| {
            assert_eq!(power_toughness(state, elk), (3, 3));
            assert!(!hasty(state, elk), "{actor:?} {copied}");
            let keywords = engine::effective_keywords(state, elk, Keywords::HASTE);
            assert!(!keywords.has(Keywords::HASTE), "{actor:?} {copied}");
        });
    }
}

/// Sneak Attack's creature gained its haste, so a copy of it has none.
#[test]
fn cube_copies_copy_of_sneak_attacks_creature_has_no_haste() {
    for (actor, copier) in [P0, P1]
        .into_iter()
        .flat_map(|actor| COPIERS.map(|copier| (actor, copier)))
    {
        let (mut state, saheeli) = with_saheeli(actor);
        let sneak = put(&mut state, actor, "Sneak Attack", Zone::Battlefield);
        let enforcer = put(&mut state, actor, "Myr Enforcer", Zone::Hand);
        pool(&mut state, actor, &[ManaColor::R], 0);
        activate(&mut state, sneak, 0, &[]);
        settle_choosing(&mut state, enforcer);
        assert!(hasty(&state, enforcer));
        let copy = copy_with(&mut state, actor, saheeli, copier, enforcer);
        live_and_reloaded(state, |state| {
            assert!(!hasty(state, copy), "{actor:?} {copier}");
            assert!(!saves_copied_haste(state), "{actor:?} {copier}");
        });
    }
}

/// Without a copied haste, the exceptions of a copy keep the hash of the
/// fields they had before.
#[cfg(not(feature = "popular-202612-fixtures"))]
#[test]
fn cube_copies_hash_changes_only_with_a_copied_haste() {
    use mtg_kernel::eternal_cube_c8b_v1::C8bCopyModsV1;
    use std::collections::hash_map::DefaultHasher;

    fn hashed(value: &impl Hash) -> u64 {
        let mut hasher = DefaultHasher::new();
        value.hash(&mut hasher);
        hasher.finish()
    }
    let mut mods = C8bCopyModsV1 {
        added_artifact: true,
        added_subtypes: vec![Subtype::Human.stable_id()],
        override_name: Some("Absorbing Man".to_owned()),
        base_pt: Some((4, 4)),
        added_creature: true,
        added_legendary: true,
        added_vigilance: true,
        ..Default::default()
    };
    let before = hashed(&(
        mods.added_artifact,
        &mods.added_subtypes,
        &mods.override_name,
        mods.base_pt,
        mods.illusion_sacrifice,
        mods.added_creature,
        mods.added_legendary,
        mods.added_vigilance,
    ));
    assert_eq!(hashed(&mods), before);
    mods.added_haste = true;
    assert_ne!(hashed(&mods), before);
}

/// #1610: the prototype values are copiable (CR 718.3b), so Reflection's token
/// of a prototyped Golem is a green 3/3 with mana value 4 and gains 3 life. A
/// full Golem, or a prototyped one that is another Golem through Assimilation
/// Aegis, gives a 6/5 that gains 6. With Elspeth, Storm Slayer the same holds
/// for each of the two tokens. Reanimate's Metamorph copies a token's values.
#[test]
fn cube_copies_reflection_token_copies_the_prototype_values() {
    for (actor, count, model) in [P0, P1].into_iter().flat_map(|actor| {
        [1, 2].into_iter().flat_map(move |count| {
            ["prototyped", "full", "covered"].map(|model| (actor, count, model))
        })
    }) {
        let (mut state, saheeli) = with_saheeli(actor);
        if count == 2 {
            let elspeth = put(&mut state, actor, "Elspeth, Storm Slayer", Zone::Hand);
            pool(&mut state, actor, &[ManaColor::W; 2], 3);
            cast(&mut state, elspeth, &[]);
            settled(&mut state);
        }
        let name = "Boulderbranch Golem";
        let golem = if model == "full" {
            put(&mut state, actor, name, Zone::Battlefield)
        } else {
            cast_prototyped_golem(&mut state, actor)
        };
        if model == "covered" {
            let exiled = put(&mut state, actor.opponent(), name, Zone::Battlefield);
            let aegis = aegis_exiling(&mut state, actor, exiled);
            equip_aegis(&mut state, actor, aegis, golem, exiled);
        }
        let prototyped = model == "prototyped";
        let has_values = |state: &GameState, object: ObjectId| {
            if prototyped {
                is_prototyped_golem(state, object);
            } else {
                is_full_golem(state, object);
            }
        };
        let before = life(&state, actor);
        let tokens = reflection_copies(&mut state, actor, golem, count);
        let each = if prototyped { 3 } else { 6 };
        let gained = each * i32::try_from(count).unwrap();
        assert_eq!(life(&state, actor), before + gained, "{actor:?} {model}");
        live_and_reloaded(state, |state| {
            for &token in &tokens {
                has_values(state, token);
                assert!(hasty(state, token));
            }
            let copy = copy_with(state, actor, saheeli, "Reanimate", tokens[0]);
            to_main_of(state, actor.opponent());
            has_values(state, copy);
            assert!(hasty(state, copy));
            next(&mut reload(state));
        });
    }
}

// ---- #945: a copied creature is the target and the cost ---------------------------------

/// Plays `check` for each player as the active one, live and with a reload at
/// every checkpoint. Both games end in the same state.
fn issue945_cases(check: impl Fn(PlayerId, bool) -> GameState) {
    for actor in [P0, P1] {
        let [live, reloaded] = [false, true].map(|reloaded| check(actor, reloaded).state_hash());
        assert_eq!(live, reloaded, "{actor:?}");
    }
}

fn issue945_checkpoint(state: &mut GameState, reloaded: bool) {
    next(state);
    if reloaded {
        let hash = state.state_hash();
        *state = reload(state);
        assert_eq!(state.state_hash(), hash);
        next(state);
    }
}

/// `actor` casts `copier`, which enters as a copy of `model`.
fn issue945_enters_as(
    state: &mut GameState,
    actor: PlayerId,
    copier: &str,
    model: ObjectId,
) -> ObjectId {
    let copy = put(state, actor, copier, Zone::Hand);
    pool(state, actor, &[ManaColor::U], 3);
    cast(state, copy, &[]);
    settle_with(state, |_, decision| match decision {
        Decision::ChooseEffectOption { option_count, .. } => {
            Action::ChooseEffectOption(option_count - 1)
        }
        Decision::ChooseEffectTargets { legal_targets, .. } => {
            assert!(legal_targets.contains(&Target::Object(model)));
            Action::ChooseEffectTarget(Target::Object(model))
        }
        other => panic!("unexpected choice: {other:?}"),
    });
    let shown = state.objects.get(copy).card_def;
    assert_eq!(shown, state.objects.get(model).card_def, "{copier}");
    copy
}

/// `copy` was sacrificed for the spell or ability of `source`, which targets
/// it. That has no legal target any more and does nothing, and the game goes
/// on.
fn issue945_assert_fizzles(
    state: &mut GameState,
    reloaded: bool,
    actor: PlayerId,
    (source, copy): (ObjectId, ObjectId),
    own_name: &str,
) {
    issue945_checkpoint(state, reloaded);
    assert_eq!(zone(state, copy), Zone::Graveyard, "{own_name}");
    assert_eq!(state.objects.get(copy).card_def, id(own_name));
    let waiting = state.stack.iter().find(|item| item.source == source);
    let waiting = waiting.expect("the spell or ability waits");
    assert_eq!(waiting.targets, [Target::Object(copy)]);
    settled(state);
    issue945_checkpoint(state, reloaded);
    assert_eq!(zone(state, copy), Zone::Graveyard, "{own_name}");
    assert_eq!([life(state, P0), life(state, P1)], [20, 20]);
    to_next_main(state, actor.opponent());
    issue945_checkpoint(state, reloaded);
}

/// The listed pair is Phyrexian Metamorph with Goblin Bombardment: the ability
/// targets the copied creature, which is also sacrificed as its cost. With
/// another creature the player chooses the cost. Without one it is paid
/// automatically. Phantasmal Image and Bone Shards take the same way. Hypnotic
/// Specter isn't in the Cube. It only stands in for the creature that is copied.
#[test]
fn issue945_a_copied_creature_is_both_the_target_and_the_sacrifice() {
    for copier in ["Phyrexian Metamorph", "Phantasmal Image"] {
        for spell in [false, true] {
            for choice in [false, true] {
                issue945_cases(|actor, reloaded| {
                    let mut state = main_phase_of(actor);
                    let opponent = actor.opponent();
                    let model = put(&mut state, opponent, "Hypnotic Specter", Zone::Battlefield);
                    let copy = issue945_enters_as(&mut state, actor, copier, model);
                    let other = choice
                        .then(|| put(&mut state, actor, "Thraben Inspector", Zone::Battlefield));
                    let target = [Target::Object(copy)];
                    let source = if spell {
                        // The hand is empty then, so no card can be discarded instead.
                        let shards = put(&mut state, actor, "Bone Shards", Zone::Hand);
                        pool(&mut state, actor, &[ManaColor::B], 0);
                        cast(&mut state, shards, &target);
                        shards
                    } else {
                        let bombardment =
                            put(&mut state, actor, "Goblin Bombardment", Zone::Battlefield);
                        activate(&mut state, bombardment, 0, &target);
                        bombardment
                    };
                    if let Decision::ChooseCostTargets { candidates, .. } = next(&mut state) {
                        assert_eq!(candidates.len(), 1 + usize::from(choice));
                        assert!(candidates.contains(&copy));
                        act(&mut state, Action::ChooseCostTarget(copy));
                    } else {
                        assert!(!choice, "two creatures can be sacrificed");
                    }
                    let both = (source, copy);
                    issue945_assert_fizzles(&mut state, reloaded, actor, both, copier);
                    assert_eq!(zone(&state, model), Zone::Battlefield);
                    if let Some(other) = other {
                        assert_eq!(zone(&state, other), Zone::Battlefield);
                    }
                    state
                });
            }
        }
    }
}

/// The listed pair is Phyrexian Metamorph with Cathar Commando. The copy is an
/// artifact too, so its ability can target itself, and it is sacrificed for
/// that ability. A Sol Ring that Saheeli makes a copy is only an extra control.
#[test]
fn issue945_a_copied_cathar_commando_targets_itself() {
    for through_saheeli in [false, true] {
        issue945_cases(|actor, reloaded| {
            let mut state = main_phase_of(actor);
            let model = put(&mut state, actor, "Cathar Commando", Zone::Battlefield);
            let (copy, own_name) = if through_saheeli {
                let saheeli = put(&mut state, actor, "Saheeli, Sublime Artificer", Zone::Hand);
                pool(&mut state, actor, &[ManaColor::U, ManaColor::R], 1);
                cast(&mut state, saheeli, &[]);
                settled(&mut state);
                let ring = put(&mut state, actor, "Sol Ring", Zone::Battlefield);
                saheeli_copies(&mut state, saheeli, ring, model);
                (ring, "Sol Ring")
            } else {
                let metamorph = "Phyrexian Metamorph";
                let copy = issue945_enters_as(&mut state, actor, metamorph, model);
                (copy, metamorph)
            };
            issue945_checkpoint(&mut state, reloaded);
            pool(&mut state, actor, &[], 1);
            activate(&mut state, copy, 0, &[Target::Object(copy)]);
            issue945_assert_fizzles(&mut state, reloaded, actor, (copy, copy), own_name);
            assert_eq!(zone(&state, model), Zone::Battlefield);
            state
        });
    }
}

/// What happens around Iron Man Armor's "Equip {2}" in the test below.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Issue945Equip {
    Alone,
    AnimatedBefore,
    AnimatedInResponse,
    AnimatedLater,
    BatDiesInResponse,
    BatDiesLater,
    ArmorLeavesInResponse,
}

/// The opponent of `actor`, who has priority, casts `spell` at `target`.
fn issue945_opponent_casts(
    state: &mut GameState,
    actor: PlayerId,
    (spell, color, colorless): (&str, ManaColor, u8),
    target: ObjectId,
) {
    let opponent = actor.opponent();
    next(state);
    assert_eq!(state.priority_player, actor);
    act(state, Action::Pass);
    next(state);
    assert_eq!(state.priority_player, opponent);
    let card = put(state, opponent, spell, Zone::Hand);
    pool(state, opponent, &[color], colorless);
    cast(state, card, &[Target::Object(target)]);
}

/// The two cards of game 167030: Iron Man Armor's equip ability targets
/// Deep-Cavern Bat. The game goes on through both players' next turns, whatever
/// happens around it, and the Armor stays attached only to a living Bat and
/// while it isn't a creature (301.5c). Lightning Bolt and Disenchant are only
/// controls. This doesn't show why that game stopped, which is still unknown.
#[test]
fn issue945_the_game_goes_on_after_iron_man_armors_equip() {
    use Issue945Equip as Case;
    const BOLT: (&str, ManaColor, u8) = ("Lightning Bolt", ManaColor::R, 0);
    const DISENCHANT: (&str, ManaColor, u8) = ("Disenchant", ManaColor::W, 1);
    for case in [
        Case::Alone,
        Case::AnimatedBefore,
        Case::AnimatedInResponse,
        Case::AnimatedLater,
        Case::BatDiesInResponse,
        Case::BatDiesLater,
        Case::ArmorLeavesInResponse,
    ] {
        issue945_cases(|actor, reloaded| {
            let mut state = main_phase_of(actor);
            let bat = put(&mut state, actor, "Deep-Cavern Bat", Zone::Battlefield);
            let armor = put(&mut state, actor, "Iron Man Armor", Zone::Battlefield);
            let animate = |state: &mut GameState| {
                pool(state, actor, &[], 2);
                activate(state, armor, 0, &[]);
            };
            if case == Case::AnimatedBefore {
                animate(&mut state);
                settled(&mut state);
            }
            pool(&mut state, actor, &[], 2);
            activate(&mut state, armor, 1, &[Target::Object(bat)]);
            issue945_checkpoint(&mut state, reloaded);
            match case {
                Case::AnimatedInResponse => animate(&mut state),
                Case::BatDiesInResponse => {
                    issue945_opponent_casts(&mut state, actor, BOLT, bat);
                }
                Case::ArmorLeavesInResponse => {
                    issue945_opponent_casts(&mut state, actor, DISENCHANT, armor);
                }
                _ => {}
            }
            issue945_checkpoint(&mut state, reloaded);
            settled(&mut state);
            issue945_checkpoint(&mut state, reloaded);
            let host = |state: &GameState| {
                let link = state.objects.get(armor).v4.attached_to;
                link.map(|link| link.object)
            };
            let attaches = matches!(case, Case::Alone | Case::AnimatedLater | Case::BatDiesLater);
            assert_eq!(host(&state), attaches.then_some(bat), "{case:?}");
            match case {
                Case::AnimatedLater => animate(&mut state),
                Case::BatDiesLater => issue945_opponent_casts(&mut state, actor, BOLT, bat),
                _ => {}
            }
            settled(&mut state);
            let stays = (case == Case::Alone).then_some(bat);
            for player in [actor.opponent(), actor] {
                issue945_checkpoint(&mut state, reloaded);
                assert_eq!(host(&state), stays, "{case:?}");
                if case == Case::Alone {
                    assert_eq!(power_toughness(&state, bat), (3, 2));
                }
                to_next_main(&mut state, player);
            }
            issue945_checkpoint(&mut state, reloaded);
            assert!(!has_type(&state, armor, CardType::Creature), "{case:?}");
            state
        });
    }
}

// ---- Token copies of a permanent that is a copy "except" something ------------------------

/// The ways to get a copy with an exception in the tests below.
const CHANGED: [&str; 6] = [
    "Phantasmal Image",
    "Phyrexian Metamorph",
    "Reanimate",
    "Saheeli",
    "Superior Spider-Man",
    "Vaultborn Tyrant",
];

/// `actor`'s copy with the exception of `kind`: Spider-Man as a Baleful Strix,
/// the artifact token that Vaultborn Tyrant leaves, or a copy of Llanowar Elves.
fn changed_copy(state: &mut GameState, actor: PlayerId, kind: &str) -> ObjectId {
    let copy = match kind {
        "Superior Spider-Man" => spider_man_as_strix(state, actor),
        "Vaultborn Tyrant" => copy_host(state, actor, true).0,
        _ => {
            let elves = put(state, actor, "Llanowar Elves", Zone::Battlefield);
            let saheeli = put(state, actor, "Saheeli, Sublime Artificer", Zone::Hand);
            if kind == "Saheeli" {
                pool(state, actor, &[ManaColor::U, ManaColor::R], 1);
                cast(state, saheeli, &[]);
                settled(state);
            }
            copy_with(state, actor, saheeli, kind, elves)
        }
    };
    has_exception(state, copy, kind);
    copy
}

/// `object` has the exception of `kind`.
fn has_exception(state: &GameState, object: ObjectId, kind: &str) {
    match kind {
        "Phantasmal Image" => {
            assert_eq!(state.objects.get(object).card_def, id("Llanowar Elves"));
            assert!(has_subtype(state, object, Subtype::Illusion));
        }
        "Superior Spider-Man" => is_spider_man(state, object),
        _ => assert!(has_type(state, object, CardType::Artifact), "{kind}"),
    }
}

fn on_battlefield(state: &GameState, object: ObjectId) -> bool {
    state
        .players
        .iter()
        .any(|player| player.battlefield.contains(&object))
}

fn elspeth_enters(state: &mut GameState, actor: PlayerId) {
    let elspeth = put(state, actor, "Elspeth, Storm Slayer", Zone::Hand);
    pool(state, actor, &[ManaColor::W; 2], 3);
    cast(state, elspeth, &[]);
    settled(state);
}

/// Whether the save of `state` has a row with the exceptions of `object`.
fn saves_exceptions(state: &GameState, object: ObjectId) -> bool {
    let save = serde_json::to_value(state).unwrap();
    save["eternal_v1"]["c8b"]["copy_mods"]
        .as_array()
        .is_some_and(|rows| rows.iter().any(|row| row[0]["object"] == object.0))
}

/// #1644: what a copy effect added to a permanent is part of its copiable values
/// (CR 707.2, 707.9), so Reflection of Kiki-Jiki's token of it has that too. With
/// Elspeth, Storm Slayer each of the two tokens has it. Reanimate's Metamorph
/// copies it from a token, and the save is accepted, also after the token left.
/// Image's token is sacrificed when it becomes a target.
#[test]
fn cube_copies_reflection_token_has_what_a_copy_added() {
    for (actor, count, kind) in [P0, P1].into_iter().flat_map(|actor| {
        [1, 2]
            .into_iter()
            .flat_map(move |count| CHANGED.map(|kind| (actor, count, kind)))
    }) {
        let mut state = main_phase_of(actor);
        let model = changed_copy(&mut state, actor, kind);
        if count == 2 {
            elspeth_enters(&mut state, actor);
        }
        let tokens = reflection_copies(&mut state, actor, model, count);
        if kind == "Phantasmal Image" {
            let mut targeted = state.clone();
            coating_targets(&mut targeted, actor, tokens[0]);
            assert!(!on_battlefield(&targeted, tokens[0]), "{actor:?} {count}");
        }
        live_and_reloaded(state, |state| {
            for &token in &tokens {
                has_exception(state, token, kind);
            }
            let copy = metamorph_returns_as(state, actor, tokens[0]);
            has_exception(state, copy, kind);
            assert!(hasty(state, copy), "{actor:?} {kind}");
            next(&mut reload(state));
            to_main_of(state, actor.opponent());
            for &token in &tokens {
                assert!(!on_battlefield(state, token), "{actor:?} {kind}");
            }
            has_exception(state, copy, kind);
            next(&mut reload(state));
        });
    }
}

/// Mockingbird's copy is also a Bird with flying, and so is Reflection's token of it.
/// Nothing records what the token copied, so a load accepts that on a copy of the
/// token because a Mockingbird is in the game. The same holds for a token of
/// Phantasmal Image as that Mockingbird. A Phyrexian Metamorph that was cast gets the
/// haste in addition to them.
#[cfg(feature = "popular-202612-fixtures")]
#[test]
fn popular_load_accepts_a_copy_of_reflections_token_of_mockingbird() {
    for (actor, model, copier) in [P0, P1].into_iter().flat_map(|actor| {
        ["Mockingbird", "Phantasmal Image"]
            .into_iter()
            .flat_map(move |model| {
                ["Phantasmal Image", "Phyrexian Metamorph", "Reanimate"]
                    .map(|copier| (actor, model, copier))
            })
    }) {
        let mut state = main_phase_of(actor);
        put(&mut state, actor, "Llanowar Elves", Zone::Battlefield);
        let bird = put(&mut state, actor, "Mockingbird", Zone::Hand);
        pool(&mut state, actor, &[ManaColor::U], 0);
        cast(&mut state, bird, &[]);
        settle_option(&mut state, 1);
        let illusion = model == "Phantasmal Image";
        let copied = if illusion {
            copy_with(&mut state, actor, bird, model, bird)
        } else {
            bird
        };
        let token = reflection_copies(&mut state, actor, copied, 1)[0];
        let is_bird = |state: &GameState, object: ObjectId| {
            assert_eq!(state.objects.get(object).card_def, id("Llanowar Elves"));
            assert!(has_subtype(state, object, Subtype::Bird), "{model}");
            assert!(keyword(state, object, Keywords::FLYING), "{model}");
            assert!(hasty(state, object), "{model}");
        };
        live_and_reloaded(state, |state| {
            is_bird(state, token);
            assert_eq!(has_subtype(state, token, Subtype::Illusion), illusion);
            let copy = copy_with(state, actor, token, copier, token);
            is_bird(state, copy);
            next(&mut reload(state));
            to_main_of(state, actor.opponent());
            assert!(!on_battlefield(state, token), "{actor:?} {model}");
            is_bird(state, copy);
            next(&mut reload(state));
        });
    }
}

/// A Phyrexian Metamorph that was cast copies a Mockingbird, so it is a Bird with
/// flying as well as an artifact. A load accepts both on a copy of the Metamorph,
/// also after the Metamorph has died.
#[cfg(feature = "popular-202612-fixtures")]
#[test]
fn popular_load_accepts_a_copy_of_a_cast_metamorph_of_mockingbird() {
    for (actor, copier) in [P0, P1]
        .into_iter()
        .flat_map(|actor| ["Phantasmal Image", "Reanimate"].map(|copier| (actor, copier)))
    {
        let mut state = main_phase_of(actor);
        put(&mut state, actor, "Llanowar Elves", Zone::Battlefield);
        let bird = put(&mut state, actor, "Mockingbird", Zone::Hand);
        pool(&mut state, actor, &[ManaColor::U], 0);
        cast(&mut state, bird, &[]);
        settle_option(&mut state, 1);
        let metamorph = copy_with(&mut state, actor, bird, "Phyrexian Metamorph", bird);
        let is_artifact_bird = |state: &GameState, object: ObjectId| {
            assert_eq!(state.objects.get(object).card_def, id("Llanowar Elves"));
            assert!(has_type(state, object, CardType::Artifact), "{copier}");
            assert!(has_subtype(state, object, Subtype::Bird), "{copier}");
            assert!(keyword(state, object, Keywords::FLYING), "{copier}");
        };
        live_and_reloaded(state, |state| {
            is_artifact_bird(state, metamorph);
            let copy = copy_with(state, actor, metamorph, copier, metamorph);
            is_artifact_bird(state, copy);
            next(&mut reload(state));
            let bolt = put(state, actor, "Lightning Bolt", Zone::Hand);
            pool(state, actor, &[ManaColor::R], 0);
            cast(state, bolt, &[Target::Object(metamorph)]);
            settled(state);
            assert!(!on_battlefield(state, metamorph), "{actor:?} {copier}");
            is_artifact_bird(state, copy);
            next(&mut reload(state));
        });
    }
}

/// Phantasmal Image is a copy of a Reflection of Kiki-Jiki, and another one copies
/// the Image. The token enters with the back face up, and it is an Illusion.
#[test]
fn cube_copies_reflection_token_of_a_back_face_has_what_a_copy_added() {
    for actor in [P0, P1] {
        let mut state = main_phase_of(actor);
        let fable = "Fable of the Mirror-Breaker";
        let fable = put(&mut state, actor, fable, Zone::Battlefield);
        event::propose_and_commit(&mut state, ProposedEvent::transform_in_place(fable, 1));
        settled(&mut state);
        let image = copy_with(&mut state, actor, fable, "Phantasmal Image", fable);
        let token = reflection_copies(&mut state, actor, image, 1)[0];
        live_and_reloaded(state, |state| {
            next(state);
            assert_eq!(state.objects.get(token).v4.face_index, 1);
            assert_eq!(
                engine::effective_name(state, token),
                "Reflection of Kiki-Jiki"
            );
            assert!(has_subtype(state, token, Subtype::Goblin));
            assert!(has_subtype(state, token, Subtype::Illusion), "{actor:?}");
            coating_targets(state, actor, token);
            assert!(!on_battlefield(state, token), "{actor:?}");
        });
    }
}

/// A token copy of a transformed permanent is created with its back face up (CR
/// 707.8a): Reflection of Kiki-Jiki copies another one, or a Phantasmal Image of
/// it. No permanent transforms, and Spider-Woman sees a creature enter. The front
/// face, an enchantment, would have entered untapped.
#[test]
fn cube_copies_token_of_a_back_face_enters_with_it_up() {
    for (actor, count, through_image, spider) in [P0, P1].into_iter().flat_map(|actor| {
        [1, 2].into_iter().flat_map(move |count| {
            [(true, true), (true, false), (false, true), (false, false)]
                .map(|(image, spider)| (actor, count, image, spider))
        })
    }) {
        let mut state = main_phase_of(actor);
        let fable = "Fable of the Mirror-Breaker";
        let mut model = put(&mut state, actor, fable, Zone::Battlefield);
        event::propose_and_commit(&mut state, ProposedEvent::transform_in_place(model, 1));
        settled(&mut state);
        if through_image {
            model = copy_with(&mut state, actor, model, "Phantasmal Image", model);
        }
        if count == 2 {
            elspeth_enters(&mut state, actor);
        }
        if spider {
            let woman = "Spider-Woman, Stunning Savior";
            put(&mut state, actor.opponent(), woman, Zone::Battlefield);
        }
        let tokens = reflection_copies(&mut state, actor, model, count);
        let turned = state.engine.event_history.iter().any(|event| {
            matches!(event, CommittedEvent::Transformed { object, .. } if tokens.contains(object))
        });
        assert!(!turned, "{actor:?} {count} {through_image}");
        live_and_reloaded(state, |state| {
            next(state);
            for &token in &tokens {
                let live = state.objects.get(token);
                assert_eq!((live.v4.face_index, live.tapped), (1, spider));
                assert_eq!(live.counters, Default::default());
                let name = engine::effective_name(state, token);
                assert_eq!(name, "Reflection of Kiki-Jiki");
                assert!(has_subtype(state, token, Subtype::Goblin));
                let illusion = has_subtype(state, token, Subtype::Illusion);
                assert_eq!(illusion, through_image);
            }
            to_main_of(state, actor.opponent());
            assert!(tokens.iter().all(|&token| !on_battlefield(state, token)));
            next(&mut reload(state));
        });
    }
}

/// Esika's Chariot copies the artifact token that Vaultborn Tyrant left as it
/// attacks. The new token is an artifact too, and stays one.
#[test]
fn cube_copies_chariots_copy_of_the_tyrants_token_is_an_artifact() {
    for actor in [P0, P1] {
        let mut state = main_phase_of(actor);
        let token = changed_copy(&mut state, actor, "Vaultborn Tyrant");
        let chariot = put(&mut state, actor, "Esika's Chariot", Zone::Battlefield);
        let enforcer = put(&mut state, actor, "Myr Enforcer", Zone::Battlefield);
        activate(&mut state, chariot, 0, &[]);
        settle_choosing(&mut state, enforcer);
        attack_with(&mut state, vec![chariot], |_, decision| match decision {
            Decision::ChooseTargets { legal_targets, .. } => {
                assert_eq!(legal_targets, &[Target::Object(token)]);
                Some(Action::ChooseTarget(Target::Object(token)))
            }
            _ => None,
        });
        let mut copies = named(&state, actor, "Vaultborn Tyrant");
        copies.retain(|&object| object != token);
        assert_eq!(copies.len(), 1);
        live_and_reloaded(state, |state| {
            has_exception(state, copies[0], "Vaultborn Tyrant");
            metamorph_returns_as(state, actor, copies[0]);
            to_main_of(state, actor.opponent());
            has_exception(state, copies[0], "Vaultborn Tyrant");
            next(&mut reload(state));
        });
    }
}

/// Phyrexian Metamorph entered as Baleful Strix and is Llanowar Elves through
/// Assimilation Aegis. Reflection's token of it is no artifact, because only the
/// newest copy counts. Its save has no row, as before.
#[test]
fn cube_copies_reflection_token_has_only_what_the_newest_copy_shows() {
    for actor in [P0, P1] {
        let mut state = main_phase_of(actor);
        let strix = put(&mut state, actor, "Baleful Strix", Zone::Battlefield);
        let metamorph = copy_with(&mut state, actor, strix, "Phyrexian Metamorph", strix);
        let opponent = actor.opponent();
        let elves = put(&mut state, opponent, "Llanowar Elves", Zone::Battlefield);
        let aegis = aegis_exiling(&mut state, actor, elves);
        equip_aegis(&mut state, actor, aegis, metamorph, elves);
        let token = reflection_copies(&mut state, actor, metamorph, 1)[0];
        live_and_reloaded(state, |state| {
            next(state);
            assert_eq!(state.objects.get(token).card_def, id("Llanowar Elves"));
            assert!(!has_type(state, token, CardType::Artifact), "{actor:?}");
            assert!(!saves_exceptions(state, token), "{actor:?}");
        });
    }
}

/// A save from before token copies had the exceptions. Its token of Metamorph as
/// Llanowar Elves is no artifact and stays that way, also in a copy of it. A new
/// token in that game is one.
#[test]
fn cube_copies_older_save_of_a_plain_token_copy_plays_on() {
    for actor in [P0, P1] {
        let mut state = main_phase_of(actor);
        let metamorph = changed_copy(&mut state, actor, "Phyrexian Metamorph");
        let token = reflection_copies(&mut state, actor, metamorph, 1)[0];
        assert!(saves_exceptions(&state, token));
        let mut save = serde_json::to_value(&state).unwrap();
        save["eternal_v1"]["c8b"]["copy_mods"]
            .as_array_mut()
            .unwrap()
            .retain(|row| row[0]["object"] != token.0);
        let mut old: GameState = serde_json::from_value(save).unwrap();
        next(&mut old);
        live_and_reloaded(old, |state| {
            assert!(!has_type(state, token, CardType::Artifact), "{actor:?}");
            let image = copy_with(state, actor, token, "Phantasmal Image", token);
            assert!(!has_type(state, image, CardType::Artifact), "{actor:?}");
            metamorph_returns_as(state, actor, image);
            next(&mut reload(state));
            let new = reflection_copies(state, actor, metamorph, 1)[0];
            assert!(has_type(state, new, CardType::Artifact), "{actor:?}");
            assert!(!has_type(state, token, CardType::Artifact), "{actor:?}");
            metamorph_returns_as(state, actor, new);
            next(&mut reload(state));
        });
    }
}

/// Nothing records what Reflection's token copied, so a load accepts what a card
/// in that game can add. Superior Spider-Man's name on a token's copy is refused
/// in a save without that card, and accepted if one is in a library.
#[test]
fn cube_copies_load_refuses_a_tokens_exception_without_its_card() {
    for (actor, another) in [P0, P1]
        .into_iter()
        .flat_map(|actor| [false, true].map(|another| (actor, another)))
    {
        let mut state = main_phase_of(actor);
        if another {
            put(&mut state, actor, "Superior Spider-Man", Zone::Library);
        }
        let spider_man = changed_copy(&mut state, actor, "Superior Spider-Man");
        let token = reflection_copies(&mut state, actor, spider_man, 1)[0];
        metamorph_returns_as(&mut state, actor, token);
        let dies = ProposedEvent::zone_change(spider_man, Zone::Graveyard);
        event::propose_and_commit(&mut state, dies);
        next(&mut state);
        next(&mut reload(&state));
        state.objects.get_mut(spider_man).card_def = id("Llanowar Elves");
        let decision = engine::advance_until_decision(&mut reload(&state));
        let loads = matches!(decision, Decision::CastSpellOrPass { .. });
        let refused = matches!(decision, Decision::Halted { .. });
        assert_eq!(
            (loads, refused),
            (another, !another),
            "{actor:?}: {decision:?}"
        );
    }
}

/// No card in this game makes a token copy without a receipt, so a token has no
/// additions. A copy of it loads, also with cards around that can add something.
#[test]
fn cube_copies_load_accepts_a_copy_of_a_token_that_copied_nothing() {
    for actor in [P0, P1] {
        let mut state = main_phase_of(actor);
        for name in ["Phantasmal Image", "Superior Spider-Man"] {
            put(&mut state, actor, name, Zone::Library);
        }
        let servo = ProposedEvent::create_token(id("Servo Token"), actor);
        event::propose_and_commit(&mut state, servo);
        settled(&mut state);
        let servo = named(&state, actor, "Servo Token")[0];
        let copy = metamorph_returns_as(&mut state, actor, servo);
        live_and_reloaded(state, |state| {
            next(state);
            assert_eq!(named(state, actor, "Servo Token"), [servo, copy]);
            assert!(!saves_exceptions(state, copy));
        });
    }
}

/// `actor` has Llanowar Elves, Great Furnace and a Phyrexian Metamorph that is a
/// copy of the opponent's Servo token. The copy shows a token card and is a card.
fn metamorph_as_a_servo(actor: PlayerId) -> (GameState, [ObjectId; 3]) {
    let mut state = main_phase_of(actor);
    let [elves, furnace] = ["Llanowar Elves", "Great Furnace"]
        .map(|name| put(&mut state, actor, name, Zone::Battlefield));
    let servo = ProposedEvent::create_token(id("Servo Token"), actor.opponent());
    event::propose_and_commit(&mut state, servo);
    settled(&mut state);
    let servo = named(&state, actor.opponent(), "Servo Token")[0];
    let copy = metamorph_returns_as(&mut state, actor, servo);
    let live = state.objects.get(copy);
    assert_eq!(live.card_def, id("Servo Token"));
    assert!(!live.v4.is_token);
    (state, [elves, furnace, copy])
}

/// Casts `spell`, aims it at `target` if it asks, and pays its optional cost with
/// `paid`, or doesn't pay it.
fn cast_with_optional_cost(
    state: &mut GameState,
    spell: ObjectId,
    target: Option<ObjectId>,
    paid: Option<ObjectId>,
) {
    act(state, Action::CastSpell(spell));
    for _ in 0..4 {
        let action = match next(state) {
            Decision::ChooseEffectOption { .. } => {
                Action::ChooseEffectOption(u16::from(paid.is_some()))
            }
            Decision::ChooseTargets { .. } => Action::ChooseTarget(Target::Object(target.unwrap())),
            Decision::ChooseCostTargets { candidates, .. } => {
                assert!(candidates.contains(&paid.unwrap()), "{candidates:?}");
                Action::ChooseCostTarget(paid.unwrap())
            }
            Decision::CastSpellOrPass { .. } => break,
            other => panic!("unexpected choice: {other:?}"),
        };
        act(state, action);
    }
    assert!(matches!(next(state), Decision::CastSpellOrPass { .. }));
    assert_eq!(zone(state, spell), Zone::Stack);
}

/// The Metamorph `copy` is still a Servo, unless it was `paid`. Then its own card
/// is in the graveyard.
fn left_as_its_own_card(state: &GameState, copy: ObjectId, paid: Option<ObjectId>) {
    let expected = if paid == Some(copy) {
        (Zone::Graveyard, id("Phyrexian Metamorph"))
    } else {
        (Zone::Battlefield, id("Servo Token"))
    };
    let live = state.objects.get(copy);
    assert_eq!((live.zone, live.card_def), expected);
}

/// A card that is a copy of a token doesn't stop a spell with bargain or casualty,
/// and it can pay for both (#1646).
#[test]
fn issue1646_a_copy_of_a_token_stands_beside_and_pays_both_costs() {
    for actor in [P0, P1] {
        let (state, [elves, furnace, copy]) = metamorph_as_a_servo(actor);
        for paid in [None, Some(furnace), Some(copy)] {
            live_and_reloaded(state.clone(), |state| {
                let beseech = put(state, actor, "Beseech the Mirror", Zone::Hand);
                pool(state, actor, &[ManaColor::B; 3], 1);
                cast_with_optional_cost(state, beseech, None, paid);
                left_as_its_own_card(state, copy, paid);
                live_and_reloaded(state.clone(), |state| {
                    settle_first(state);
                    assert_eq!(zone(state, beseech), Zone::Graveyard);
                });
            });
        }
        for paid in [None, Some(elves), Some(copy)] {
            live_and_reloaded(state.clone(), |state| {
                let bolt = put(state, actor, "Lightning Bolt", Zone::Hand);
                pool(state, actor, &[ManaColor::R], 0);
                cast(state, bolt, &[Target::Player(actor.opponent())]);
                let counter = put(state, actor, "Make Disappear", Zone::Hand);
                pool(state, actor, &[ManaColor::U], 1);
                cast_with_optional_cost(state, counter, Some(bolt), paid);
                left_as_its_own_card(state, copy, paid);
                // The Bolt, Make Disappear and its casualty trigger.
                assert_eq!(state.stack.len(), 2 + usize::from(paid.is_some()));
                live_and_reloaded(state.clone(), |state| {
                    settle_first(state);
                    assert_eq!(zone(state, counter), Zone::Graveyard);
                });
            });
        }
    }
}

/// A token whose mark a changed save took away is no copy, so it is still refused,
/// also beside a card that is a copy of such a token.
#[test]
fn issue1646_an_unmarked_token_beside_a_copy_of_one_is_refused() {
    for actor in [P0, P1] {
        for unmarked in [false, true] {
            let (mut state, [_, _, copy]) = metamorph_as_a_servo(actor);
            let servo = ProposedEvent::create_token(id("Servo Token"), actor);
            event::propose_and_commit(&mut state, servo);
            settled(&mut state);
            let mut servos = named(&state, actor, "Servo Token");
            servos.retain(|&servo| servo != copy);
            assert_eq!(servos.len(), 1);
            let beseech = put(&mut state, actor, "Beseech the Mirror", Zone::Hand);
            pool(&mut state, actor, &[ManaColor::B; 3], 1);
            let mut state = reload(&state);
            state.objects.get_mut(servos[0]).v4.is_token = !unmarked;
            let halted = |state: &mut GameState| {
                let decision = engine::advance_until_decision(state);
                matches!(decision, Decision::Halted { .. })
            };
            let stops = halted(&mut state)
                || engine::step(&mut state, Action::CastSpell(beseech)).is_err()
                || halted(&mut state);
            assert_eq!(stops, unmarked, "{actor:?}");
        }
    }
}

/// The same copy is blighted for Requiting Hex and dies as a 1/1.
#[cfg(feature = "popular-202612-fixtures")]
#[test]
fn issue1646_popular_a_copy_of_a_token_can_be_blighted() {
    for actor in [P0, P1] {
        let (mut state, [elves, _, copy]) = metamorph_as_a_servo(actor);
        let target = put(
            &mut state,
            actor.opponent(),
            "Llanowar Elves",
            Zone::Battlefield,
        );
        let hex = put(&mut state, actor, "Requiting Hex", Zone::Hand);
        pool(&mut state, actor, &[ManaColor::B], 0);
        cast_with_optional_cost(&mut state, hex, Some(target), Some(copy));
        left_as_its_own_card(&state, copy, Some(copy));
        let life = state.players[actor.index()].life;
        live_and_reloaded(state, |state| {
            settled(state);
            assert_eq!(zone(state, target), Zone::Graveyard);
            assert_eq!(zone(state, elves), Zone::Battlefield);
            assert_eq!(state.players[actor.index()].life, life + 2);
        });
    }
}

/// `actor` casts Fractured Identity on `target`, and the opponent of its
/// controller creates `count` tokens that are copies of it.
fn fractured_copies(
    state: &mut GameState,
    actor: PlayerId,
    target: ObjectId,
    count: usize,
) -> Vec<ObjectId> {
    let copied = state.objects.get(target).card_def;
    let gets = state.objects.get(target).controller.opponent();
    let before = state.players[gets.index()].battlefield.clone();
    let spell = put(state, actor, "Fractured Identity", Zone::Hand);
    pool(state, actor, &[ManaColor::W, ManaColor::U], 3);
    cast(state, spell, &[Target::Object(target)]);
    if is_sacrificed_as_a_target(state, target) {
        // Phantasmal Image would be sacrificed before the spell resolves.
        stifle_top(state, actor);
    }
    settled(state);
    assert!(!on_battlefield(state, target));
    let mut tokens = state.players[gets.index()].battlefield.clone();
    tokens.retain(|&object| {
        !before.contains(&object) && state.objects.get(object).card_def == copied
    });
    assert_eq!(tokens.len(), count);
    tokens
}

/// #1644: Fractured Identity on a prototyped Boulderbranch Golem gives a green 3/3
/// with mana value 4 that gains 3 life, and on a full one a 6/5 that gains 6. With
/// Elspeth, Storm Slayer both tokens are like that. Reanimate's Metamorph copies
/// the same values.
#[test]
fn cube_copies_fractured_identity_copies_the_prototype_values() {
    for (actor, count, prototyped) in [P0, P1].into_iter().flat_map(|actor| {
        [1, 2]
            .into_iter()
            .flat_map(move |count| [true, false].map(|own| (actor, count, own)))
    }) {
        let opponent = actor.opponent();
        let mut state = main_phase_of(opponent);
        let golem = if prototyped {
            cast_prototyped_golem(&mut state, opponent)
        } else {
            put(
                &mut state,
                opponent,
                "Boulderbranch Golem",
                Zone::Battlefield,
            )
        };
        to_main_of(&mut state, actor);
        if count == 2 {
            elspeth_enters(&mut state, actor);
        }
        let before = life(&state, actor);
        let tokens = fractured_copies(&mut state, actor, golem, count);
        let each = if prototyped { 3 } else { 6 };
        let gained = each * i32::try_from(count).unwrap();
        assert_eq!(life(&state, actor), before + gained, "{actor:?} {count}");
        live_and_reloaded(state, |state| {
            let mut golems = tokens.clone();
            golems.push(metamorph_returns_as(state, actor, tokens[0]));
            to_main_of(state, opponent);
            for &golem in &golems {
                if prototyped {
                    is_prototyped_golem(state, golem);
                } else {
                    is_full_golem(state, golem);
                }
            }
            next(&mut reload(state));
        });
    }
}

/// #1644: Fractured Identity's token has what a copy effect added to the exiled
/// permanent. The player exiles their own, so the opponent gets the token. It
/// stays after the turn, also one that has the haste of Reflection's token.
/// Reanimate's Metamorph copies the same, and the save is accepted.
#[test]
fn cube_copies_fractured_identity_copies_what_a_copy_added() {
    for (actor, kind) in [P0, P1].into_iter().flat_map(|actor| {
        CHANGED
            .into_iter()
            .chain(["Reflection"])
            .map(move |kind| (actor, kind))
    }) {
        let mut state = main_phase_of(actor);
        let reflection = kind == "Reflection";
        let target = if reflection {
            let enforcer = put(&mut state, actor, "Myr Enforcer", Zone::Battlefield);
            reflection_copies(&mut state, actor, enforcer, 1)[0]
        } else {
            changed_copy(&mut state, actor, kind)
        };
        let token = fractured_copies(&mut state, actor, target, 1)[0];
        live_and_reloaded(state, |state| {
            let copy = metamorph_returns_as(state, actor, token);
            next(&mut reload(state));
            to_main_of(state, actor.opponent());
            for object in [token, copy] {
                assert!(on_battlefield(state, object), "{actor:?} {kind}");
                has_exception(state, object, kind);
                assert_eq!(hasty(state, object), reflection, "{actor:?} {kind}");
            }
            next(&mut reload(state));
        });
    }
}

/// #1644: Absorbing Man is a copy of a Mind Stone when Fractured Identity exiles
/// him. The token is a Mind Stone that is also Absorbing Man, a legendary 4/4 with
/// vigilance, and stays that way when his own copy would have ended.
#[test]
fn cube_copies_fractured_identity_copies_absorbing_mans_exceptions() {
    for actor in [P0, P1] {
        let mut state = main_phase_of(actor);
        let man = put(&mut state, actor, "Absorbing Man", Zone::Battlefield);
        let stone = put(&mut state, actor, "Mind Stone", Zone::Battlefield);
        pass_until(&mut state, |s| s.active_player != actor);
        pass_until(&mut state, |s| {
            s.active_player == actor && s.step == Step::Main1
        });
        settle_choosing(&mut state, stone);
        let is_man = |state: &GameState, object: ObjectId| {
            assert_eq!(state.objects.get(object).card_def, id("Mind Stone"));
            assert_eq!(engine::effective_name(state, object), "Absorbing Man");
            assert!(has_type(state, object, CardType::Creature));
            assert!(has_type(state, object, CardType::Artifact));
            assert_eq!(power_toughness(state, object), (4, 4));
            assert!(engine::effective_supertypes(state, object).contains(&Supertype::Legendary));
            assert!(keyword(state, object, Keywords::VIGILANCE));
        };
        is_man(&state, man);
        let token = fractured_copies(&mut state, actor, man, 1)[0];
        live_and_reloaded(state, |state| {
            let copy = metamorph_returns_as(state, actor, token);
            next(&mut reload(state));
            to_main_of(state, actor.opponent());
            to_main_of(state, actor);
            is_man(state, token);
            is_man(state, copy);
            next(&mut reload(state));
        });
    }
}

/// Root Maze: "Artifacts and lands enter the battlefield tapped." A token copy of a
/// Llanowar Elves that a copy effect made an artifact as well enters tapped
/// (CR 614.12). A token copy of a plain Llanowar Elves enters untapped.
#[test]
fn cube_copies_token_enters_tapped_for_a_type_that_a_copy_added() {
    for (actor, count, kind) in [P0, P1].into_iter().flat_map(|actor| {
        [1, 2].into_iter().flat_map(move |count| {
            ["Phyrexian Metamorph", "Saheeli", "Llanowar Elves"].map(|kind| (actor, count, kind))
        })
    }) {
        let mut state = main_phase_of(actor);
        let plain = kind == "Llanowar Elves";
        let model = if plain {
            put(&mut state, actor, kind, Zone::Battlefield)
        } else {
            changed_copy(&mut state, actor, kind)
        };
        if count == 2 {
            elspeth_enters(&mut state, actor);
        }
        put(&mut state, actor, "Root Maze", Zone::Battlefield);
        let tokens = reflection_copies(&mut state, actor, model, count);
        live_and_reloaded(state, |state| {
            next(state);
            for &token in &tokens {
                assert_eq!(has_type(state, token, CardType::Artifact), !plain);
                let tapped = state.objects.get(token).tapped;
                assert_eq!(tapped, !plain, "{actor:?} {count} {kind}");
            }
        });
    }
}

/// The same with Saheeli's copy of a Phantasmal Image that copied nothing and
/// lives through Shared Triumph. Reflection's token of it then enters as a copy
/// of Llanowar Elves, which is no artifact, so it enters untapped.
#[test]
fn cube_copies_token_that_enters_as_a_copy_enters_untapped() {
    use mtg_kernel::eternal_cards_v1::e3::cavern_type_options;

    for actor in [P0, P1] {
        let (mut state, saheeli) = with_saheeli(actor);
        let image = put(&mut state, actor, "Phantasmal Image", Zone::Hand);
        let triumph = put(&mut state, actor, "Shared Triumph", Zone::Hand);
        let types = cavern_type_options(&state, actor);
        let illusion = types
            .iter()
            .position(|ty| ty.same_subtype_as(Subtype::Illusion));
        pool(&mut state, actor, &[ManaColor::W], 1);
        cast(&mut state, triumph, &[]);
        settle_option(&mut state, u16::try_from(illusion.unwrap()).unwrap());
        let elves = put(&mut state, actor, "Llanowar Elves", Zone::Battlefield);
        pool(&mut state, actor, &[ManaColor::U], 1);
        cast(&mut state, image, &[]);
        settle_option(&mut state, 0);
        shows_card(&state, image, id("Phantasmal Image"));
        let stone = put(&mut state, actor, "Mind Stone", Zone::Battlefield);
        saheeli_copies(&mut state, saheeli, stone, image);
        assert!(has_type(&state, stone, CardType::Artifact));

        let fable = "Fable of the Mirror-Breaker";
        let fable = put(&mut state, actor, fable, Zone::Battlefield);
        event::propose_and_commit(&mut state, ProposedEvent::transform_in_place(fable, 1));
        settled(&mut state);
        put(&mut state, actor, "Root Maze", Zone::Battlefield);
        let before = state.players[actor.index()].battlefield.clone();
        pool(&mut state, actor, &[], 1);
        activate(&mut state, fable, 0, &[Target::Object(stone)]);
        // The first option copies nothing.
        let mut creatures = [P0, P1]
            .map(|seat| state.players[seat.index()].battlefield.clone())
            .concat();
        creatures.retain(|&object| has_type(&state, object, CardType::Creature));
        let at = creatures.iter().position(|&object| object == elves);
        settle_option(&mut state, u16::try_from(at.unwrap() + 1).unwrap());
        let mut created = state.players[actor.index()].battlefield.clone();
        created.retain(|object| !before.contains(object));
        assert_eq!(created.len(), 1);
        live_and_reloaded(state, |state| {
            next(state);
            shows_card(state, created[0], id("Llanowar Elves"));
            assert!(state.objects.get(created[0]).v4.is_token);
            assert!(!has_type(state, created[0], CardType::Artifact));
            assert!(!state.objects.get(created[0]).tapped, "{actor:?}");
        });
    }
}

/// `object` is a Masked Vandal with every creature type.
fn has_every_type(state: &GameState, object: ObjectId) {
    let vandal = id("Masked Vandal");
    shows_card(state, object, vandal);
    let shown = engine::effective_subtype_ids(state, object);
    let printed = ObjectStateV4::from_card_def(vandal).effective_subtype_ids;
    assert!(printed.len() >= Subtype::CREATURE_TYPES.len());
    assert!(printed.iter().all(|ty| shown.contains(ty)), "{shown:?}");
}

/// A copy of a changeling is one too, also if the copy effect adds something.
/// Reflection of Kiki-Jiki's token of such a copy has every creature type as well,
/// and so has the Metamorph that Reanimate returns as a copy of the token.
#[test]
fn cube_copies_copy_of_a_changeling_has_every_creature_type() {
    let copiers = [
        "Phantasmal Image",
        "Phyrexian Metamorph",
        "Reanimate",
        "Saheeli",
    ];
    for (actor, copier) in [P0, P1]
        .into_iter()
        .flat_map(|actor| copiers.map(|copier| (actor, copier)))
    {
        let (mut state, saheeli) = with_saheeli(actor);
        let vandal = put(&mut state, actor, "Masked Vandal", Zone::Battlefield);
        let copy = copy_with(&mut state, actor, saheeli, copier, vandal);
        has_every_type(&state, copy);
        let token = reflection_copies(&mut state, actor, copy, 1)[0];
        live_and_reloaded(state, |state| {
            has_every_type(state, token);
            let returned = metamorph_returns_as(state, actor, token);
            has_every_type(state, returned);
            next(&mut reload(state));
            to_main_of(state, actor.opponent());
            assert!(!on_battlefield(state, token), "{actor:?} {copier}");
            has_every_type(state, returned);
            next(&mut reload(state));
        });
    }
}

/// A save from before that repair lists only the types that are printed on the
/// changeling. It loads and keeps them, and a new copy has every type.
#[test]
fn cube_copies_older_save_of_a_changelings_copy_plays_on() {
    for actor in [P0, P1] {
        let (mut state, saheeli) = with_saheeli(actor);
        let vandal = put(&mut state, actor, "Masked Vandal", Zone::Battlefield);
        let image = copy_with(&mut state, actor, saheeli, "Phantasmal Image", vandal);
        let mut old = [Subtype::Shapeshifter, Subtype::Illusion].map(|ty| ty.stable_id());
        old.sort_unstable();
        state.objects.get_mut(image).v4.effective_subtype_ids = old.to_vec();
        live_and_reloaded(state, |state| {
            next(state);
            let returned = metamorph_returns_as(state, actor, image);
            to_main_of(state, actor.opponent());
            assert_eq!(engine::effective_subtype_ids(state, image), old);
            has_every_type(state, returned);
            next(&mut reload(state));
        });
    }
}

/// Cecil shows his back face, or Saheeli's copy of him does. An Assimilation Aegis with
/// the opponent's Cecil covers that with the front face, which a returned Metamorph
/// copies. The save loads, also once the back face shows again.
#[test]
fn cube_copies_load_accepts_a_copy_of_the_front_face_over_the_back() {
    let name = "Cecil, Dark Knight";
    for actor in [P0, P1] {
        for copied_by_saheeli in [true, false] {
            let opponent = actor.opponent();
            let (mut state, saheeli) = with_saheeli(actor);
            let cecil = put(&mut state, actor, name, Zone::Battlefield);
            event::propose_and_commit(&mut state, ProposedEvent::transform_in_place(cecil, 1));
            let host = if copied_by_saheeli {
                let stone = put(&mut state, actor, "Mind Stone", Zone::Battlefield);
                // Not `saheeli_copies`: it compares the two observation modes, and they
                // name a permanent that shows its back face differently.
                let targets = [stone, cecil].map(Target::Object);
                activate(&mut state, saheeli, 0, &targets);
                settle_with(&mut state, |_, decision| match decision {
                    Decision::ChooseLegendPermanent { .. } => Action::ChooseLegendPermanent(stone),
                    other => panic!("unexpected choice: {other:?}"),
                });
                stone
            } else {
                cecil
            };
            let shows_face = |state: &GameState, object: ObjectId, face: u8| {
                shows_card(state, object, id(name));
                assert_eq!(state.objects.get(object).v4.face_index, face);
            };
            shows_face(&state, host, 1);
            let exiled = put(&mut state, opponent, name, Zone::Battlefield);
            let aegis = aegis_exiling(&mut state, actor, exiled);
            equip_aegis(&mut state, actor, aegis, host, exiled);
            shows_face(&state, host, 0);

            // Saheeli's copy lasts only this turn. The legend rule leaves its
            // controller one of the two.
            let returner = if copied_by_saheeli { actor } else { opponent };
            if returner == opponent {
                to_main_of(&mut state, opponent);
            }
            let metamorph = put(&mut state, returner, "Phyrexian Metamorph", Zone::Graveyard);
            let reanimate = put(&mut state, returner, "Reanimate", Zone::Hand);
            pool(&mut state, returner, &[ManaColor::B], 0);
            cast(&mut state, reanimate, &[Target::Object(metamorph)]);
            settle_with(&mut state, |_, decision| match decision {
                Decision::ChooseLegendPermanent { .. } => Action::ChooseLegendPermanent(metamorph),
                Decision::ChooseEffectTargets { legal_targets, .. }
                    if legal_targets.contains(&Target::Object(host)) =>
                {
                    Action::ChooseEffectTarget(Target::Object(host))
                }
                other => first_answer(other),
            });
            live_and_reloaded(state, |state| {
                next(state);
                shows_face(state, metamorph, 0);
                let leaves = ProposedEvent::zone_change(aegis, Zone::Graveyard);
                event::propose_and_commit(state, leaves);
                next(state);
                *state = reload(state);
                next(state);
                shows_face(state, metamorph, 0);
                if !copied_by_saheeli {
                    shows_face(state, host, 1);
                }
            });
        }
    }
}
