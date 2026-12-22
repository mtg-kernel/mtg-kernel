//! Vintage Cube wave C4c: native rules and public-session tests for the
//! Equipment and Vehicles.
#![cfg(feature = "eternal-fixtures")]
#![allow(dead_code)]

use crate::eternal_catalog_v1::{in_parallel, play_observed, Policy};
use mtg_kernel::card_def::{
    card_id_by_name, CardCapability, CardDef, CardType, Keywords, Subtype, Supertype, CARD_DEFS,
};
use mtg_kernel::engine::{self, Action, Decision, OptionalCostChoice};
use mtg_kernel::event::{self, ProposedEvent};
use mtg_kernel::ids::{ObjectId, PlayerId};
use mtg_kernel::limited_session_v1::{CustomCardCountV1, CustomDeckV1};
use mtg_kernel::mana::ManaColor;
use mtg_kernel::state::{GameObject, GameState, ObjectStateV4, Step, Target, Zone};

const P0: PlayerId = PlayerId::P0;
const P1: PlayerId = PlayerId::P1;

const C4C_CARDS: [&str; 10] = [
    "Skullclamp",
    "Sword of the Meek",
    "Umezawa's Jitte",
    "Nettlecyst",
    "Kaldra Compleat",
    "Glimmer Lens",
    "Iron Man Armor",
    "Astrologian's Planisphere",
    "Smuggler's Copter",
    "Esika's Chariot",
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
        0x4355_4245_0000 + 0x3463,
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

// ---- Characteristics -----------------------------------------------------------

#[test]
fn c4c_cards_are_full() {
    for name in C4C_CARDS {
        let card = def(name);
        assert_eq!(card.capability, CardCapability::Full, "{name}");
        assert!(card.is_executable(), "{name}");
    }
}

#[test]
fn c4c_tokens_are_full() {
    for name in ["Phyrexian Germ Token", "Rebel Token", "Green Cat Token"] {
        let card = def(name);
        assert_eq!(card.capability, CardCapability::Full, "{name}");
        assert!(card.is_token, "{name}");
    }
}

#[test]
fn c4c_equipment_have_their_printed_characteristics() {
    for (name, generic, pips, mana_value, abilities, legendary) in [
        ("Skullclamp", 1u8, 0usize, 1u16, 1usize, false),
        ("Sword of the Meek", 2, 0, 2, 1, false),
        ("Umezawa's Jitte", 2, 0, 2, 4, true),
        ("Nettlecyst", 3, 0, 3, 1, false),
        ("Kaldra Compleat", 7, 0, 7, 1, true),
        ("Glimmer Lens", 1, 1, 2, 1, false),
        ("Iron Man Armor", 3, 0, 3, 2, false),
        ("Astrologian's Planisphere", 1, 1, 2, 1, false),
    ] {
        let card = def(name);
        assert_eq!(card.types, &[CardType::Artifact], "{name}");
        assert_eq!(card.subtypes, &[Subtype::Equipment], "{name}");
        assert_eq!(
            (card.cost.generic, card.cost.pips.len()),
            (generic, pips),
            "{name}"
        );
        assert_eq!(card.mana_value, mana_value, "{name}");
        assert_eq!(card.activated_abilities.len(), abilities, "{name}");
        assert_eq!(card.supertypes.contains(&Supertype::Legendary), legendary);
        assert!(!card.is_land && card.power.is_none(), "{name}");
        assert!(card.equipment.is_some(), "{name}");
    }
    assert_eq!(def("Glimmer Lens").colors, &[ManaColor::W]);
    assert_eq!(def("Astrologian's Planisphere").colors, &[ManaColor::U]);
    for name in [
        "Skullclamp",
        "Sword of the Meek",
        "Umezawa's Jitte",
        "Nettlecyst",
        "Kaldra Compleat",
        "Iron Man Armor",
    ] {
        assert!(def(name).colors.is_empty(), "{name}");
    }

    let deltas = |name: &str| {
        let equipment = def(name).equipment.expect("an Equipment profile");
        (equipment.power_delta, equipment.toughness_delta)
    };
    assert_eq!(deltas("Skullclamp"), (1, -1));
    assert_eq!(deltas("Sword of the Meek"), (1, 2));
    assert_eq!(deltas("Umezawa's Jitte"), (0, 0));
    assert_eq!(deltas("Nettlecyst"), (0, 0));
    assert_eq!(deltas("Kaldra Compleat"), (5, 5));
    assert_eq!(deltas("Glimmer Lens"), (0, 0));
    assert_eq!(deltas("Iron Man Armor"), (2, 1));
    assert_eq!(deltas("Astrologian's Planisphere"), (0, 0));

    let kaldra = def("Kaldra Compleat");
    assert!(
        kaldra.keywords.has(Keywords::INDESTRUCTIBLE),
        "the Equipment"
    );
    let granted = kaldra.equipment.unwrap();
    for keywords in [
        granted.controller_turn_keywords,
        granted.other_turn_keywords,
    ] {
        for keyword in [
            Keywords::FIRST_STRIKE,
            Keywords::TRAMPLE,
            Keywords::INDESTRUCTIBLE,
            Keywords::HASTE,
        ] {
            assert!(keywords.has(keyword));
        }
        assert!(!keywords.has(Keywords::FLYING));
    }
    let armor = def("Iron Man Armor").equipment.unwrap();
    assert!(armor.controller_turn_keywords.has(Keywords::FLYING));
    assert!(armor.other_turn_keywords.has(Keywords::FLYING));
    assert_eq!(
        def("Astrologian's Planisphere")
            .equipment
            .unwrap()
            .add_subtype,
        Some(Subtype::Wizard)
    );
    for name in [
        "Skullclamp",
        "Sword of the Meek",
        "Umezawa's Jitte",
        "Nettlecyst",
        "Glimmer Lens",
        "Astrologian's Planisphere",
    ] {
        let equipment = def(name).equipment.unwrap();
        assert!(
            equipment.controller_turn_keywords == Keywords::NONE
                && equipment.other_turn_keywords == Keywords::NONE,
            "{name}"
        );
    }

    // Iron Man Armor's {2}: a 0/0 Construct Hero artifact creature with flying
    // until end of turn.
    let animation = def("Iron Man Armor").animation.expect("an animation");
    assert!(animation.until_end_of_turn && animation.artifact);
    assert_eq!((animation.power, animation.toughness), (0, 0));
    assert_eq!(animation.subtypes, &[Subtype::Construct, Subtype::Hero]);
    assert!(animation.keywords.has(Keywords::FLYING));
    assert!(animation.colors.is_empty());
}

#[test]
fn c4c_vehicles_have_their_printed_characteristics() {
    let copter = def("Smuggler's Copter");
    assert_eq!(copter.types, &[CardType::Artifact]);
    assert_eq!(copter.subtypes, &[Subtype::Vehicle]);
    assert!(copter.supertypes.is_empty());
    assert_eq!((copter.cost.generic, copter.cost.pips.len()), (2, 0));
    assert_eq!(copter.mana_value, 2);
    assert!(copter.colors.is_empty());
    assert_eq!((copter.power, copter.toughness), (Some(3), Some(3)));
    assert!(copter.keywords.has(Keywords::FLYING));
    assert_eq!(copter.activated_abilities.len(), 1, "Crew 1");

    let chariot = def("Esika's Chariot");
    assert_eq!(chariot.types, &[CardType::Artifact]);
    assert_eq!(chariot.subtypes, &[Subtype::Vehicle]);
    assert_eq!(chariot.supertypes, &[Supertype::Legendary]);
    assert_eq!((chariot.cost.generic, chariot.cost.pips.len()), (3, 1));
    assert_eq!(chariot.mana_value, 4);
    assert_eq!(chariot.colors, &[ManaColor::G]);
    assert_eq!((chariot.power, chariot.toughness), (Some(4), Some(4)));
    assert!(!chariot.keywords.has(Keywords::FLYING));
    assert_eq!(chariot.activated_abilities.len(), 1, "Crew 4");

    // Their printed triggered abilities.
    let trigger_count = |name: &str| mtg_kernel::trigger::triggers_for(id(name)).len();
    assert_eq!(trigger_count("Smuggler's Copter"), 1);
    assert_eq!(trigger_count("Esika's Chariot"), 2);
    assert_eq!(trigger_count("Nettlecyst"), 1, "living weapon");
    assert_eq!(trigger_count("Kaldra Compleat"), 1, "living weapon");
    assert_eq!(trigger_count("Glimmer Lens"), 1, "For Mirrodin!");
    assert_eq!(trigger_count("Iron Man Armor"), 1);
}

#[test]
fn c4c_tokens_have_their_printed_characteristics() {
    for (name, color, subtypes, power) in [
        (
            "Phyrexian Germ Token",
            ManaColor::B,
            &[Subtype::Phyrexian, Subtype::Germ][..],
            0,
        ),
        ("Rebel Token", ManaColor::R, &[Subtype::Rebel][..], 2),
        ("Green Cat Token", ManaColor::G, &[Subtype::Cat][..], 2),
    ] {
        let token = def(name);
        assert_eq!(token.types, &[CardType::Creature], "{name}");
        assert_eq!(token.subtypes, subtypes, "{name}");
        assert_eq!(token.colors, &[color], "{name}");
        assert_eq!(
            (token.power, token.toughness),
            (Some(power), Some(power)),
            "{name}"
        );
        assert_eq!(token.mana_value, 0, "{name}");
    }
    assert_eq!(Subtype::Germ.stable_id(), 620);
    assert_eq!(Subtype::Rebel.stable_id(), 621);
    assert!(Subtype::Germ.is_creature_type() && Subtype::Rebel.is_creature_type());
}

// ---- Helpers of this wave ------------------------------------------------------------

fn tap(state: &mut GameState, object: ObjectId) {
    state.objects.get_mut(object).tapped = true;
}

fn is_tapped(state: &GameState, object: ObjectId) -> bool {
    state.objects.get(object).tapped
}

fn charge(state: &GameState, object: ObjectId) -> i32 {
    state.objects.get(object).counters.charge
}

fn plus_one_counters(state: &GameState, object: ObjectId) -> i32 {
    state.objects.get(object).counters.plus1_plus1
}

fn hand_len(state: &GameState, player: PlayerId) -> usize {
    state.players[player.index()].hand.len()
}

fn library_len(state: &GameState, player: PlayerId) -> usize {
    state.players[player.index()].library.len()
}

fn attached_to(state: &GameState, equipment: ObjectId) -> Option<ObjectId> {
    state
        .objects
        .get(equipment)
        .v4
        .attached_to
        .map(|link| link.object)
}

/// The targets P0 may choose first for `source`'s ability `index`.
fn ability_targets(state: &GameState, source: ObjectId, index: u8) -> Vec<Target> {
    let mut probe = state.clone();
    assert!(activatable(&mut probe, source, index));
    act(&mut probe, Action::ActivateAbility(source, index));
    match next(&mut probe) {
        Decision::ChooseTargets { legal_targets, .. } => legal_targets,
        other => panic!("expected targets, got {other:?}"),
    }
}

/// Advances until the ability just activated is on the stack with its costs
/// paid (the engine finishes a pending activation as it next advances).
fn on_the_stack(state: &mut GameState) {
    for _ in 0..20 {
        match next(state) {
            Decision::CastSpellOrPass { .. } => return,
            other => {
                let action = first_answer(other);
                act(state, action);
            }
        }
    }
    panic!("the activation did not finish");
}

/// Activates `equipment`'s ability `index` at `creature` and lets it resolve.
fn equip_to(state: &mut GameState, equipment: ObjectId, index: u8, creature: ObjectId) {
    activate(state, equipment, index, &[Target::Object(creature)]);
    settled(state);
    assert_eq!(attached_to(state, equipment), Some(creature));
}

/// Activates the Vehicle's crew ability `index`, tapping `members`.
fn crew(state: &mut GameState, vehicle: ObjectId, index: u8, members: &[ObjectId]) {
    assert!(activatable(state, vehicle, index), "crew not activatable");
    act(state, Action::ActivateAbility(vehicle, index));
    for &member in members {
        match next(state) {
            Decision::ChooseEffectTargets { legal_targets, .. } => {
                assert!(legal_targets.contains(&Target::Object(member)));
                act(state, Action::ChooseEffectTarget(Target::Object(member)));
            }
            other => panic!("expected a crew choice, got {other:?}"),
        }
    }
    match next(state) {
        Decision::ChooseEffectTargets {
            can_finish: true, ..
        } => act(state, Action::FinishEffectSelection),
        other => panic!("expected the crew to be complete, got {other:?}"),
    }
    settled(state);
}

/// P1 casts the instant `name` with `colored` and `colorless` mana from its
/// pool and passes, leaving it on the stack with P0 holding priority.
fn opponent_instant(
    state: &mut GameState,
    name: &str,
    colored: &[ManaColor],
    colorless: u8,
    targets: &[Target],
) -> ObjectId {
    state.priority_player = P1;
    let spell = put(state, P1, name, Zone::Hand);
    pool(state, P1, colored, colorless);
    cast(state, spell, targets);
    assert!(matches!(
        next(state),
        Decision::CastSpellOrPass { player: P1, .. }
    ));
    act(state, Action::Pass);
    spell
}

// ---- Skullclamp ----------------------------------------------------------------------

#[test]
fn skullclamp_costs_one_equips_for_one_and_gives_plus_one_minus_one() {
    let mut state = plains();
    let clamp = put(&mut state, P0, "Skullclamp", Zone::Hand);
    pool(&mut state, P0, &[], 1);
    cast(&mut state, clamp, &[]);
    settled(&mut state);
    assert_eq!(zone(&state, clamp), Zone::Battlefield);
    assert_eq!(mana(&state, P0, ManaColor::C), 0);

    let inspector = put(&mut state, P0, "Thraben Inspector", Zone::Battlefield);
    let bystander = put(&mut state, P0, "Thraben Inspector", Zone::Battlefield);
    assert!(!activatable(&mut state, clamp, 0), "equip costs {{1}}");
    pool(&mut state, P0, &[], 1);
    equip_to(&mut state, clamp, 0, inspector);
    assert_eq!(power_toughness(&state, inspector), (2, 1));
    assert_eq!(power_toughness(&state, bystander), (1, 2));
    assert_eq!(mana(&state, P0, ManaColor::C), 0, "equip cost {{1}}");

    // Equip moves it: the old creature is whole again.
    pool(&mut state, P0, &[], 1);
    equip_to(&mut state, clamp, 0, bystander);
    assert_eq!(power_toughness(&state, inspector), (1, 2));
    assert_eq!(power_toughness(&state, bystander), (2, 1));
}

#[test]
fn skullclamp_equips_only_as_a_sorcery() {
    let mut state = plains();
    let clamp = put(&mut state, P0, "Skullclamp", Zone::Battlefield);
    put(&mut state, P0, "Thraben Inspector", Zone::Battlefield);
    pool(&mut state, P0, &[], 1);
    assert!(activatable(&mut state, clamp, 0));
    opponent_bolts(&mut state, Target::Player(P0));
    assert!(
        !activatable(&mut state, clamp, 0),
        "a spell is on the stack"
    );
}

#[test]
fn skullclamp_on_a_one_toughness_creature_kills_it_and_still_draws_two() {
    let mut state = plains();
    let clamp = put(&mut state, P0, "Skullclamp", Zone::Battlefield);
    let elves = put(&mut state, P0, "Llanowar Elves", Zone::Battlefield);
    assert_eq!(hand_len(&state, P0), 0);
    pool(&mut state, P0, &[], 1);
    activate(&mut state, clamp, 0, &[Target::Object(elves)]);
    settled(&mut state);
    // The 2/0 died as the Equip resolved; the Clamp is left unattached.
    assert_eq!(zone(&state, elves), Zone::Graveyard);
    assert_eq!(zone(&state, clamp), Zone::Battlefield);
    assert_eq!(attached_to(&state, clamp), None);
    assert_eq!(hand_len(&state, P0), 2, "it died equipped: draw two");
    assert_eq!(library_len(&state, P0), 18);

    // A token dies too.
    let mut state = plains();
    let clamp = put(&mut state, P0, "Skullclamp", Zone::Battlefield);
    let soldier = token(&mut state, P0, "Soldier Token");
    pool(&mut state, P0, &[], 1);
    activate(&mut state, clamp, 0, &[Target::Object(soldier)]);
    settled(&mut state);
    assert_eq!(hand_len(&state, P0), 2);
}

#[test]
fn skullclamp_draws_two_when_the_equipped_creature_is_killed() {
    let mut state = plains();
    let clamp = put(&mut state, P0, "Skullclamp", Zone::Battlefield);
    let skyfisher = put(&mut state, P0, "Kor Skyfisher", Zone::Battlefield);
    pool(&mut state, P0, &[], 1);
    equip_to(&mut state, clamp, 0, skyfisher);
    assert_eq!(power_toughness(&state, skyfisher), (3, 2));
    assert_eq!(hand_len(&state, P0), 0);
    opponent_bolts(&mut state, Target::Object(skyfisher));
    settled(&mut state);
    assert_eq!(zone(&state, skyfisher), Zone::Graveyard);
    assert_eq!(hand_len(&state, P0), 2);
    assert_eq!(library_len(&state, P0), 18);
    assert_eq!(zone(&state, clamp), Zone::Battlefield);
}

#[test]
fn skullclamp_does_not_draw_for_other_creatures_or_a_former_host() {
    let mut state = plains();
    let clamp = put(&mut state, P0, "Skullclamp", Zone::Battlefield);
    let inspector = put(&mut state, P0, "Thraben Inspector", Zone::Battlefield);
    let skyfisher = put(&mut state, P0, "Kor Skyfisher", Zone::Battlefield);
    pool(&mut state, P0, &[], 2);
    equip_to(&mut state, clamp, 0, inspector);
    equip_to(&mut state, clamp, 0, skyfisher);
    // The first host dies after the Clamp moved on.
    opponent_bolts(&mut state, Target::Object(inspector));
    settled(&mut state);
    assert_eq!(zone(&state, inspector), Zone::Graveyard);
    assert_eq!(hand_len(&state, P0), 0, "no longer equipped when it died");
    assert_eq!(attached_to(&state, clamp), Some(skyfisher));
}

#[test]
fn skullclamp_does_not_draw_when_the_equipped_creature_is_exiled() {
    let mut state = plains();
    let clamp = put(&mut state, P0, "Skullclamp", Zone::Battlefield);
    let inspector = put(&mut state, P0, "Thraben Inspector", Zone::Battlefield);
    pool(&mut state, P0, &[], 1);
    equip_to(&mut state, clamp, 0, inspector);
    opponent_instant(
        &mut state,
        "Swords to Plowshares",
        &[ManaColor::W],
        0,
        &[Target::Object(inspector)],
    );
    settled(&mut state);
    assert_eq!(zone(&state, inspector), Zone::Exile);
    assert_eq!(hand_len(&state, P0), 0, "exile is not dying");
}

#[test]
fn skullclamp_still_draws_when_it_dies_with_the_creature() {
    // Nevinyrral's Disk destroys the Clamp, its host and itself together.
    let mut state = plains();
    let clamp = put(&mut state, P0, "Skullclamp", Zone::Battlefield);
    let inspector = put(&mut state, P0, "Thraben Inspector", Zone::Battlefield);
    let disk = put(&mut state, P0, "Nevinyrral's Disk", Zone::Battlefield);
    pool(&mut state, P0, &[], 1);
    equip_to(&mut state, clamp, 0, inspector);
    pool(&mut state, P0, &[], 1);
    activate(&mut state, disk, 0, &[]);
    settled(&mut state);
    for object in [clamp, inspector, disk] {
        assert_eq!(zone(&state, object), Zone::Graveyard);
    }
    assert_eq!(hand_len(&state, P0), 2, "the Clamp saw its host die");
}

// ---- Sword of the Meek ---------------------------------------------------------------

#[test]
fn sword_of_the_meek_costs_two_gives_plus_one_plus_two_and_equips_for_two() {
    let mut state = plains();
    let sword = put(&mut state, P0, "Sword of the Meek", Zone::Hand);
    pool(&mut state, P0, &[], 2);
    cast(&mut state, sword, &[]);
    settled(&mut state);
    assert_eq!(zone(&state, sword), Zone::Battlefield);
    assert_eq!(mana(&state, P0, ManaColor::C), 0);
    let elves = put(&mut state, P0, "Llanowar Elves", Zone::Battlefield);
    assert!(!activatable(&mut state, sword, 0), "equip costs {{2}}");
    pool(&mut state, P0, &[], 2);
    equip_to(&mut state, sword, 0, elves);
    assert_eq!(power_toughness(&state, elves), (2, 3));
    assert_eq!(mana(&state, P0, ManaColor::C), 0);
}

#[test]
fn sword_of_the_meek_returns_attached_to_a_one_one_creature_you_control() {
    let mut state = plains();
    let sword = put(&mut state, P0, "Sword of the Meek", Zone::Graveyard);
    let elves = put(&mut state, P0, "Llanowar Elves", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::G], 0);
    cast(&mut state, elves, &[]);
    settle_option(&mut state, 1);
    assert_eq!(zone(&state, sword), Zone::Battlefield);
    assert_eq!(attached_to(&state, sword), Some(elves));
    assert_eq!(power_toughness(&state, elves), (2, 3));
}

#[test]
fn sword_of_the_meek_may_stay_in_the_graveyard() {
    let mut state = plains();
    let sword = put(&mut state, P0, "Sword of the Meek", Zone::Graveyard);
    let elves = put(&mut state, P0, "Llanowar Elves", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::G], 0);
    cast(&mut state, elves, &[]);
    settle_option(&mut state, 0);
    assert_eq!(zone(&state, sword), Zone::Graveyard);
    assert_eq!(zone(&state, elves), Zone::Battlefield);
    assert_eq!(power_toughness(&state, elves), (1, 1));
}

#[test]
fn sword_of_the_meek_ignores_other_creatures_and_the_opponents() {
    // A 2/1 is not a 1/1: no choice is offered.
    let mut state = plains();
    let sword = put(&mut state, P0, "Sword of the Meek", Zone::Graveyard);
    let pup = put(&mut state, P0, "Jackal Pup", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::R], 0);
    cast(&mut state, pup, &[]);
    settled(&mut state);
    assert_eq!(zone(&state, pup), Zone::Battlefield);
    assert_eq!(zone(&state, sword), Zone::Graveyard);

    // An opponent's 1/1 is not "a 1/1 creature you control".
    let mut state = plains();
    let sword = put(&mut state, P0, "Sword of the Meek", Zone::Graveyard);
    state.active_player = P1;
    state.priority_player = P1;
    let elves = put(&mut state, P1, "Llanowar Elves", Zone::Hand);
    pool(&mut state, P1, &[ManaColor::G], 0);
    cast(&mut state, elves, &[]);
    settled(&mut state);
    assert_eq!(zone(&state, elves), Zone::Battlefield);
    assert_eq!(zone(&state, sword), Zone::Graveyard);

    // The Sword must be in its owner's graveyard: in the hand it does nothing.
    let mut state = plains();
    let sword = put(&mut state, P0, "Sword of the Meek", Zone::Hand);
    let elves = put(&mut state, P0, "Llanowar Elves", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::G], 0);
    cast(&mut state, elves, &[]);
    settled(&mut state);
    assert_eq!(zone(&state, sword), Zone::Hand);
}

#[test]
fn sword_of_the_meek_counts_a_token_that_enters() {
    let mut state = plains();
    let sword = put(&mut state, P0, "Sword of the Meek", Zone::Graveyard);
    let foundry = put(&mut state, P0, "Retrofitter Foundry", Zone::Battlefield);
    pool(&mut state, P0, &[], 2);
    activate(&mut state, foundry, 1, &[]);
    settle_option(&mut state, 1);
    let servos = named(&state, P0, "Servo Token");
    assert_eq!(servos.len(), 1);
    assert_eq!(zone(&state, sword), Zone::Battlefield);
    assert_eq!(attached_to(&state, sword), Some(servos[0]));
    assert_eq!(power_toughness(&state, servos[0]), (2, 3));
}

#[test]
fn sword_of_the_meek_still_returns_when_the_creature_is_gone() {
    let mut state = plains();
    let sword = put(&mut state, P0, "Sword of the Meek", Zone::Graveyard);
    let foundry = put(&mut state, P0, "Retrofitter Foundry", Zone::Battlefield);
    let bolt = put(&mut state, P1, "Lightning Bolt", Zone::Hand);
    pool(&mut state, P1, &[ManaColor::R], 0);
    pool(&mut state, P0, &[], 2);
    activate(&mut state, foundry, 1, &[]);
    on_the_stack(&mut state);
    act(&mut state, Action::Pass);
    assert!(matches!(
        next(&mut state),
        Decision::CastSpellOrPass { player: P1, .. }
    ));
    act(&mut state, Action::Pass);
    // The Servo exists and the Sword's trigger waits on the stack.
    assert!(matches!(
        next(&mut state),
        Decision::CastSpellOrPass { player: P0, .. }
    ));
    assert_eq!(state.stack.len(), 1);
    let servo = named(&state, P0, "Servo Token")[0];
    act(&mut state, Action::Pass);
    cast(&mut state, bolt, &[Target::Object(servo)]);
    settle_option(&mut state, 1);
    assert!(named(&state, P0, "Servo Token").is_empty());
    assert_eq!(zone(&state, sword), Zone::Battlefield, "it returned anyway");
    assert_eq!(
        attached_to(&state, sword),
        None,
        "with nothing to attach to"
    );
}

#[test]
fn sword_of_the_meek_reads_the_power_and_toughness_the_creature_had_as_it_entered() {
    // Nettlecyst's Germ enters as a 0/0 and only becomes a 1/1 when the living
    // weapon attaches the Nettlecyst: it did not enter as a 1/1 creature, so
    // the Sword stays in the graveyard and no choice is offered.
    let mut state = plains();
    let sword = put(&mut state, P0, "Sword of the Meek", Zone::Graveyard);
    let cyst = put(&mut state, P0, "Nettlecyst", Zone::Hand);
    pool(&mut state, P0, &[], 3);
    cast(&mut state, cyst, &[]);
    settled(&mut state);
    let germ = named(&state, P0, "Phyrexian Germ Token")[0];
    assert_eq!(attached_to(&state, cyst), Some(germ));
    assert_eq!(power_toughness(&state, germ), (1, 1), "a 1/1 by now");
    assert_eq!(zone(&state, sword), Zone::Graveyard);

    // A creature that really enters as a 1/1 still triggers it.
    let elves = put(&mut state, P0, "Llanowar Elves", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::G], 0);
    cast(&mut state, elves, &[]);
    settle_option(&mut state, 1);
    assert_eq!(zone(&state, sword), Zone::Battlefield);
    assert_eq!(attached_to(&state, sword), Some(elves));
    assert_eq!(power_toughness(&state, elves), (2, 3));
}

#[test]
fn sword_of_the_meek_and_thopter_foundry_loop() {
    // Sacrifice the Sword to Thopter Foundry; the Thopter is a 1/1, so the
    // Sword returns attached to it and can be sacrificed again.
    let mut state = plains();
    let foundry = put(&mut state, P0, "Thopter Foundry", Zone::Battlefield);
    let sword = put(&mut state, P0, "Sword of the Meek", Zone::Battlefield);
    for _ in 0..2 {
        pool(&mut state, P0, &[], 1);
        activate(&mut state, foundry, 0, &[]);
        settle_with(&mut state, |_, decision| match decision {
            Decision::ChooseCostTargets { candidates, .. } if candidates.contains(&sword) => {
                Action::ChooseCostTarget(sword)
            }
            Decision::ChooseEffectOption { .. } => Action::ChooseEffectOption(1),
            other => first_answer(other),
        });
        assert_eq!(zone(&state, sword), Zone::Battlefield, "back each time");
    }
    assert_eq!(named(&state, P0, "Blue Thopter Token").len(), 2);
    assert_eq!(life(&state, P0), 22);
}

// ---- Umezawa's Jitte -----------------------------------------------------------------

/// P0 with a Jitte attached to a Jackal Pup (2/1) and P1 with nothing.
fn jitte_game() -> (GameState, ObjectId, ObjectId) {
    let mut state = plains();
    let jitte = put(&mut state, P0, "Umezawa's Jitte", Zone::Battlefield);
    let pup = put(&mut state, P0, "Jackal Pup", Zone::Battlefield);
    pool(&mut state, P0, &[], 2);
    equip_to(&mut state, jitte, 3, pup);
    (state, jitte, pup)
}

#[test]
fn umezawas_jitte_costs_two_and_equips_for_two() {
    let mut state = plains();
    let jitte = put(&mut state, P0, "Umezawa's Jitte", Zone::Hand);
    pool(&mut state, P0, &[], 2);
    cast(&mut state, jitte, &[]);
    settled(&mut state);
    assert_eq!(zone(&state, jitte), Zone::Battlefield);
    assert_eq!(charge(&state, jitte), 0);
    let pup = put(&mut state, P0, "Jackal Pup", Zone::Battlefield);
    assert!(!activatable(&mut state, jitte, 3), "equip costs {{2}}");
    pool(&mut state, P0, &[], 2);
    equip_to(&mut state, jitte, 3, pup);
    assert_eq!(power_toughness(&state, pup), (2, 1), "no stat change");
    assert_eq!(mana(&state, P0, ManaColor::C), 0);
}

#[test]
fn umezawas_jitte_gets_two_counters_when_its_creature_deals_combat_damage() {
    let (mut state, jitte, pup) = jitte_game();
    attack_with(&mut state, vec![pup], |_, _| None);
    assert_eq!(life(&state, P1), 18);
    assert_eq!(charge(&state, jitte), 2);
    assert_eq!(attached_to(&state, jitte), Some(pup));
}

#[test]
fn umezawas_jitte_triggers_for_combat_damage_dealt_to_a_creature_too() {
    let (mut state, jitte, pup) = jitte_game();
    let wall = put(&mut state, P1, "Wall of Roots", Zone::Battlefield);
    attack_with(&mut state, vec![pup], |_, decision| match decision {
        Decision::DeclareBlockers { player: P1, .. } => {
            Some(Action::DeclareBlockers(vec![(wall, pup)]))
        }
        _ => None,
    });
    assert_eq!(life(&state, P1), 20, "blocked");
    assert_eq!(charge(&state, jitte), 2);
}

#[test]
fn umezawas_jitte_does_not_trigger_for_other_creatures_or_without_damage() {
    // The Jitte sits unattached while another creature deals the damage.
    let mut state = plains();
    let jitte = put(&mut state, P0, "Umezawa's Jitte", Zone::Battlefield);
    let pup = put(&mut state, P0, "Jackal Pup", Zone::Battlefield);
    attack_with(&mut state, vec![pup], |_, _| None);
    assert_eq!(life(&state, P1), 18);
    assert_eq!(charge(&state, jitte), 0);

    // The equipped creature stays home while another attacks.
    let (mut state, jitte, _pup) = jitte_game();
    let elves = put(&mut state, P0, "Llanowar Elves", Zone::Battlefield);
    attack_with(&mut state, vec![elves], |_, _| None);
    assert_eq!(charge(&state, jitte), 0);

    // The equipped creature dies in the same combat damage step: both deal
    // damage at once, so the Jitte still counts.
    let (mut state, jitte, pup) = jitte_game();
    let wurm = put(&mut state, P1, "Wurmcoil Engine", Zone::Battlefield);
    attack_with(&mut state, vec![pup], |_, decision| match decision {
        Decision::DeclareBlockers { player: P1, .. } => {
            Some(Action::DeclareBlockers(vec![(wurm, pup)]))
        }
        _ => None,
    });
    assert_eq!(zone(&state, pup), Zone::Graveyard);
    assert_eq!(charge(&state, jitte), 2, "it dealt damage as it died");
    assert_eq!(attached_to(&state, jitte), None);
}

#[test]
fn umezawas_jitte_counters_make_an_equipped_creature_bigger_until_end_of_turn() {
    let (mut state, jitte, pup) = jitte_game();
    assert!(!activatable(&mut state, jitte, 0), "no counter to remove");
    state.objects.get_mut(jitte).counters.charge = 2;
    activate(&mut state, jitte, 0, &[]);
    settled(&mut state);
    assert_eq!(charge(&state, jitte), 1);
    assert_eq!(power_toughness(&state, pup), (4, 3));
    activate(&mut state, jitte, 0, &[]);
    settled(&mut state);
    assert_eq!(charge(&state, jitte), 0);
    assert_eq!(power_toughness(&state, pup), (6, 5));
    assert!(!activatable(&mut state, jitte, 0), "out of counters");
    pass_until(&mut state, |state| state.active_player == P1);
    assert_eq!(power_toughness(&state, pup), (2, 1), "until end of turn");
    assert_eq!(charge(&state, jitte), 0);
}

#[test]
fn umezawas_jitte_counters_shrink_a_target_creature_until_end_of_turn() {
    let (mut state, jitte, pup) = jitte_game();
    state.objects.get_mut(jitte).counters.charge = 2;
    let elves = put(&mut state, P1, "Llanowar Elves", Zone::Battlefield);
    let inspector = put(&mut state, P1, "Thraben Inspector", Zone::Battlefield);
    // Any creature is a target, including its own.
    let targets = ability_targets(&state, jitte, 1);
    for creature in [pup, elves, inspector] {
        assert!(targets.contains(&Target::Object(creature)));
    }
    activate(&mut state, jitte, 1, &[Target::Object(elves)]);
    settled(&mut state);
    assert_eq!(zone(&state, elves), Zone::Graveyard, "1/1 gets -1/-1");
    assert_eq!(charge(&state, jitte), 1);
    activate(&mut state, jitte, 1, &[Target::Object(inspector)]);
    settled(&mut state);
    assert_eq!(zone(&state, inspector), Zone::Battlefield, "1/2 survives");
    assert_eq!(power_toughness(&state, inspector), (0, 1));
    assert_eq!(charge(&state, jitte), 0);
    pass_until(&mut state, |state| state.active_player == P1);
    assert_eq!(power_toughness(&state, inspector), (1, 2));
}

#[test]
fn umezawas_jitte_counter_shrink_fizzles_when_its_target_is_gone() {
    let (mut state, jitte, _pup) = jitte_game();
    state.objects.get_mut(jitte).counters.charge = 1;
    let elves = put(&mut state, P1, "Llanowar Elves", Zone::Battlefield);
    activate(&mut state, jitte, 1, &[Target::Object(elves)]);
    on_the_stack(&mut state);
    assert_eq!(charge(&state, jitte), 0, "the cost is paid up front");
    event::propose_and_commit(
        &mut state,
        ProposedEvent::zone_change(elves, Zone::Graveyard),
    );
    settled(&mut state);
    assert_eq!(zone(&state, elves), Zone::Graveyard);
    assert_eq!(charge(&state, jitte), 0);
}

#[test]
fn umezawas_jitte_counters_gain_two_life() {
    let (mut state, jitte, _pup) = jitte_game();
    state.objects.get_mut(jitte).counters.charge = 2;
    activate(&mut state, jitte, 2, &[]);
    settled(&mut state);
    assert_eq!(life(&state, P0), 22);
    assert_eq!(charge(&state, jitte), 1);
    activate(&mut state, jitte, 2, &[]);
    settled(&mut state);
    assert_eq!(life(&state, P0), 24);
    assert!(!activatable(&mut state, jitte, 2));
}

#[test]
fn umezawas_jitte_keeps_its_counters_when_it_moves_and_works_unattached() {
    let (mut state, jitte, pup) = jitte_game();
    attack_with(&mut state, vec![pup], |_, _| None);
    assert_eq!(charge(&state, jitte), 2);
    // Main 2 is a main phase: Equip moves the Jitte and its counters stay.
    let elves = put(&mut state, P0, "Llanowar Elves", Zone::Battlefield);
    pool(&mut state, P0, &[], 2);
    equip_to(&mut state, jitte, 3, elves);
    assert_eq!(charge(&state, jitte), 2, "counters stay on the Jitte");
    // The modes need no particular creature.
    assert!(activatable(&mut state, jitte, 2));
    assert!(activatable(&mut state, jitte, 1));
}

// ---- Nettlecyst ----------------------------------------------------------------------

#[test]
fn nettlecyst_makes_a_germ_that_gets_plus_one_for_each_artifact_and_enchantment() {
    let mut state = plains();
    let cyst = put(&mut state, P0, "Nettlecyst", Zone::Hand);
    pool(&mut state, P0, &[], 3);
    cast(&mut state, cyst, &[]);
    settled(&mut state);
    assert_eq!(zone(&state, cyst), Zone::Battlefield);
    assert_eq!(mana(&state, P0, ManaColor::C), 0);
    let germs = named(&state, P0, "Phyrexian Germ Token");
    assert_eq!(germs.len(), 1);
    let germ = germs[0];
    assert_eq!(attached_to(&state, cyst), Some(germ), "living weapon");
    assert!(engine::has_effective_subtype(&state, germ, Subtype::Germ));
    assert!(engine::has_effective_subtype(
        &state,
        germ,
        Subtype::Phyrexian
    ));
    assert!(!engine::object_has_type(&state, germ, CardType::Artifact));
    // A 0/0 that lives only because the Nettlecyst itself counts.
    assert_eq!(power_toughness(&state, germ), (1, 1));

    let ring = put(&mut state, P0, "Sol Ring", Zone::Battlefield);
    assert_eq!(power_toughness(&state, germ), (2, 2));
    put(&mut state, P0, "Mirri's Guile", Zone::Battlefield);
    assert_eq!(power_toughness(&state, germ), (3, 3));
    // An artifact creature counts once.
    put(&mut state, P0, "Wurmcoil Engine", Zone::Battlefield);
    assert_eq!(power_toughness(&state, germ), (4, 4));
    // Other permanents and the opponent's do not count.
    put(&mut state, P0, "Llanowar Elves", Zone::Battlefield);
    put(&mut state, P1, "Sol Ring", Zone::Battlefield);
    put(&mut state, P1, "Mirri's Guile", Zone::Battlefield);
    assert_eq!(power_toughness(&state, germ), (4, 4));
    // The bonus is recomputed as the board changes.
    event::propose_and_commit(
        &mut state,
        ProposedEvent::zone_change(ring, Zone::Graveyard),
    );
    assert_eq!(power_toughness(&state, germ), (3, 3));
}

#[test]
fn nettlecyst_equips_for_two_and_its_old_germ_dies() {
    let mut state = plains();
    let cyst = put(&mut state, P0, "Nettlecyst", Zone::Hand);
    pool(&mut state, P0, &[], 3);
    cast(&mut state, cyst, &[]);
    settled(&mut state);
    let germ = named(&state, P0, "Phyrexian Germ Token")[0];
    let elves = put(&mut state, P0, "Llanowar Elves", Zone::Battlefield);
    assert!(!activatable(&mut state, cyst, 0), "equip costs {{2}}");
    pool(&mut state, P0, &[], 2);
    equip_to(&mut state, cyst, 0, elves);
    assert_eq!(mana(&state, P0, ManaColor::C), 0);
    assert_eq!(power_toughness(&state, elves), (2, 2));
    assert!(
        named(&state, P0, "Phyrexian Germ Token").is_empty(),
        "the Germ is 0/0 without it"
    );
    assert!(!on_battlefield_anywhere(&state, germ));
}

fn on_battlefield_anywhere(state: &GameState, object: ObjectId) -> bool {
    [P0, P1]
        .into_iter()
        .any(|player| state.players[player.index()].battlefield.contains(&object))
}

// ---- Kaldra Compleat -----------------------------------------------------------------

/// Kaldra Compleat cast for {7}: its Germ.
fn kaldra_game() -> (GameState, ObjectId, ObjectId) {
    let mut state = plains();
    let kaldra = put(&mut state, P0, "Kaldra Compleat", Zone::Hand);
    pool(&mut state, P0, &[], 7);
    cast(&mut state, kaldra, &[]);
    settled(&mut state);
    let germ = named(&state, P0, "Phyrexian Germ Token")[0];
    (state, kaldra, germ)
}

#[test]
fn kaldra_compleat_makes_a_five_five_germ_with_four_keywords_that_can_attack_at_once() {
    let (mut state, kaldra, germ) = kaldra_game();
    assert_eq!(zone(&state, kaldra), Zone::Battlefield);
    assert_eq!(mana(&state, P0, ManaColor::C), 0);
    assert_eq!(attached_to(&state, kaldra), Some(germ));
    assert!(keyword(&state, kaldra, Keywords::INDESTRUCTIBLE));
    assert_eq!(power_toughness(&state, germ), (5, 5));
    for granted in [
        Keywords::FIRST_STRIKE,
        Keywords::TRAMPLE,
        Keywords::INDESTRUCTIBLE,
        Keywords::HASTE,
    ] {
        assert!(keyword(&state, germ, granted));
    }
    assert!(!keyword(&state, germ, Keywords::FLYING));
    // Haste lets the token that arrived this turn attack.
    attack_with(&mut state, vec![germ], |_, _| None);
    assert_eq!(life(&state, P1), 15);
}

#[test]
fn kaldra_compleat_exiles_a_creature_its_creature_damaged_and_it_survived() {
    let (mut state, _kaldra, germ) = kaldra_game();
    let paladin = put(&mut state, P1, "Goliath Paladin", Zone::Battlefield);
    attack_with(&mut state, vec![germ], |_, decision| match decision {
        Decision::DeclareBlockers { player: P1, .. } => {
            Some(Action::DeclareBlockers(vec![(paladin, germ)]))
        }
        _ => None,
    });
    assert_eq!(
        zone(&state, paladin),
        Zone::Exile,
        "3/6 took 5 and was exiled"
    );
    assert_eq!(zone(&state, germ), Zone::Battlefield, "indestructible");
    assert_eq!(
        life(&state, P1),
        20,
        "a blocked creature tramples over nothing"
    );
}

#[test]
fn kaldra_compleat_does_not_exile_a_creature_that_dies_to_the_damage() {
    let (mut state, _kaldra, germ) = kaldra_game();
    let wall = put(&mut state, P1, "Wall of Roots", Zone::Battlefield);
    attack_with(&mut state, vec![germ], |_, decision| match decision {
        Decision::DeclareBlockers { player: P1, .. } => {
            Some(Action::DeclareBlockers(vec![(wall, germ)]))
        }
        _ => None,
    });
    assert_eq!(zone(&state, wall), Zone::Graveyard, "5 damage is lethal");
    assert_eq!(life(&state, P1), 20);
}

#[test]
fn kaldra_compleat_is_indestructible_and_equips_for_seven() {
    let mut state = plains();
    let kaldra = put(&mut state, P0, "Kaldra Compleat", Zone::Battlefield);
    let elves = put(&mut state, P0, "Llanowar Elves", Zone::Battlefield);
    opponent_instant(
        &mut state,
        "Disenchant",
        &[ManaColor::W],
        1,
        &[Target::Object(kaldra)],
    );
    settled(&mut state);
    assert_eq!(zone(&state, kaldra), Zone::Battlefield, "indestructible");
    // The Elves would pay a seventh mana from their own ability; keep them
    // tapped so that only the pool counts.
    state.objects.get_mut(elves).tapped = true;
    pool(&mut state, P0, &[], 6);
    assert!(!activatable(&mut state, kaldra, 0), "equip costs {{7}}");
    pool(&mut state, P0, &[], 1);
    equip_to(&mut state, kaldra, 0, elves);
    assert_eq!(power_toughness(&state, elves), (6, 6));
    assert!(keyword(&state, elves, Keywords::FIRST_STRIKE));
    assert!(keyword(&state, elves, Keywords::HASTE));
    assert_eq!(mana(&state, P0, ManaColor::C), 0);
}

// ---- Glimmer Lens --------------------------------------------------------------------

/// A Glimmer Lens equipped to a Jackal Pup, with a Llanowar Elves besides.
fn lens_game() -> (GameState, ObjectId, ObjectId, ObjectId) {
    let mut state = plains();
    let lens = put(&mut state, P0, "Glimmer Lens", Zone::Battlefield);
    let pup = put(&mut state, P0, "Jackal Pup", Zone::Battlefield);
    let elves = put(&mut state, P0, "Llanowar Elves", Zone::Battlefield);
    assert!(!activatable(&mut state, lens, 0), "equip costs {{1}}{{W}}");
    pool(&mut state, P0, &[ManaColor::W], 1);
    equip_to(&mut state, lens, 0, pup);
    assert_eq!(mana(&state, P0, ManaColor::W), 0);
    (state, lens, pup, elves)
}

#[test]
fn glimmer_lens_costs_two_and_makes_an_equipped_two_two_red_rebel() {
    let mut state = plains();
    let lens = put(&mut state, P0, "Glimmer Lens", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::W], 1);
    cast(&mut state, lens, &[]);
    settled(&mut state);
    assert_eq!(zone(&state, lens), Zone::Battlefield);
    assert_eq!(mana(&state, P0, ManaColor::W), 0);
    let rebels = named(&state, P0, "Rebel Token");
    assert_eq!(rebels.len(), 1);
    assert_eq!(attached_to(&state, lens), Some(rebels[0]));
    assert_eq!(power_toughness(&state, rebels[0]), (2, 2));
    assert!(engine::has_effective_subtype(
        &state,
        rebels[0],
        Subtype::Rebel
    ));
    assert_eq!(hand_len(&state, P0), 0, "no draw without an attack");
}

#[test]
fn glimmer_lens_draws_when_its_creature_and_another_creature_attack() {
    let (mut state, _lens, pup, elves) = lens_game();
    attack_with(&mut state, vec![pup, elves], |_, _| None);
    assert_eq!(life(&state, P1), 17, "both attacked");
    assert_eq!(hand_len(&state, P0), 1);
    assert_eq!(library_len(&state, P0), 19);
}

#[test]
fn glimmer_lens_draws_once_however_many_creatures_attack_with_it() {
    let (mut state, _lens, pup, elves) = lens_game();
    let third = put(&mut state, P0, "Thraben Inspector", Zone::Battlefield);
    attack_with(&mut state, vec![pup, elves, third], |_, _| None);
    assert_eq!(hand_len(&state, P0), 1);
}

#[test]
fn glimmer_lens_does_not_draw_when_its_creature_attacks_alone() {
    let (mut state, _lens, pup, _elves) = lens_game();
    attack_with(&mut state, vec![pup], |_, _| None);
    assert_eq!(life(&state, P1), 18);
    assert_eq!(hand_len(&state, P0), 0);
}

#[test]
fn glimmer_lens_does_not_draw_when_others_attack_without_its_creature() {
    let (mut state, _lens, _pup, elves) = lens_game();
    let third = put(&mut state, P0, "Thraben Inspector", Zone::Battlefield);
    attack_with(&mut state, vec![elves, third], |_, _| None);
    assert_eq!(hand_len(&state, P0), 0);
}

// ---- Iron Man Armor ------------------------------------------------------------------

#[test]
fn iron_man_armor_attaches_to_a_creature_you_control_as_it_enters() {
    let mut state = plains();
    let elves = put(&mut state, P0, "Llanowar Elves", Zone::Battlefield);
    let armor = put(&mut state, P0, "Iron Man Armor", Zone::Hand);
    pool(&mut state, P0, &[], 3);
    cast(&mut state, armor, &[]);
    settle_first(&mut state);
    assert_eq!(zone(&state, armor), Zone::Battlefield);
    assert_eq!(mana(&state, P0, ManaColor::C), 0);
    assert_eq!(attached_to(&state, armor), Some(elves));
    assert_eq!(power_toughness(&state, elves), (3, 2));
    assert!(keyword(&state, elves, Keywords::FLYING));

    // With no creature to attach to, it just enters.
    let mut state = plains();
    let armor = put(&mut state, P0, "Iron Man Armor", Zone::Hand);
    pool(&mut state, P0, &[], 3);
    cast(&mut state, armor, &[]);
    settled(&mut state);
    assert_eq!(zone(&state, armor), Zone::Battlefield);
    assert_eq!(attached_to(&state, armor), None);
}

#[test]
fn iron_man_armor_equips_for_two() {
    let mut state = plains();
    let armor = put(&mut state, P0, "Iron Man Armor", Zone::Battlefield);
    let elves = put(&mut state, P0, "Llanowar Elves", Zone::Battlefield);
    let other = put(&mut state, P0, "Llanowar Elves", Zone::Battlefield);
    // Untapped Elves would pay the equip cost from their own ability; keep
    // them tapped so that only the pool counts.
    state.objects.get_mut(elves).tapped = true;
    state.objects.get_mut(other).tapped = true;
    assert!(!activatable(&mut state, armor, 1), "equip costs {{2}}");
    pool(&mut state, P0, &[], 2);
    equip_to(&mut state, armor, 1, elves);
    assert_eq!(power_toughness(&state, elves), (3, 2));
    assert!(keyword(&state, elves, Keywords::FLYING));
    assert!(!keyword(&state, other, Keywords::FLYING));
    assert_eq!(mana(&state, P0, ManaColor::C), 0);
    pool(&mut state, P0, &[], 2);
    equip_to(&mut state, armor, 1, other);
    assert_eq!(power_toughness(&state, elves), (1, 1));
    assert!(!keyword(&state, elves, Keywords::FLYING));
    assert_eq!(power_toughness(&state, other), (3, 2));
}

#[test]
fn iron_man_armor_becomes_a_construct_hero_artifact_creature_until_end_of_turn() {
    let mut state = plains();
    let armor = put(&mut state, P0, "Iron Man Armor", Zone::Battlefield);
    assert!(!engine::object_has_type(&state, armor, CardType::Creature));
    assert!(!activatable(&mut state, armor, 0), "{{2}} needs two mana");
    pool(&mut state, P0, &[], 2);
    activate(&mut state, armor, 0, &[]);
    settled(&mut state);
    assert_eq!(mana(&state, P0, ManaColor::C), 0);
    assert!(engine::object_has_type(&state, armor, CardType::Creature));
    assert!(engine::object_has_type(&state, armor, CardType::Artifact));
    for subtype in [Subtype::Construct, Subtype::Hero, Subtype::Equipment] {
        assert!(engine::has_effective_subtype(&state, armor, subtype));
    }
    assert!(keyword(&state, armor, Keywords::FLYING));
    // "+1/+1 for each artifact you control", itself included.
    assert_eq!(power_toughness(&state, armor), (1, 1));
    put(&mut state, P0, "Sol Ring", Zone::Battlefield);
    assert_eq!(power_toughness(&state, armor), (2, 2));
    put(&mut state, P0, "Wurmcoil Engine", Zone::Battlefield);
    assert_eq!(power_toughness(&state, armor), (3, 3));
    // Not enchantments, not creatures that are not artifacts, not the
    // opponent's artifacts.
    put(&mut state, P0, "Mirri's Guile", Zone::Battlefield);
    put(&mut state, P0, "Llanowar Elves", Zone::Battlefield);
    put(&mut state, P1, "Sol Ring", Zone::Battlefield);
    assert_eq!(power_toughness(&state, armor), (3, 3));
    // It lasts until end of turn.
    pass_until(&mut state, |state| state.active_player == P1);
    assert!(!engine::object_has_type(&state, armor, CardType::Creature));
    assert!(engine::object_has_type(&state, armor, CardType::Artifact));
    assert!(!keyword(&state, armor, Keywords::FLYING));
    assert!(!engine::has_effective_subtype(&state, armor, Subtype::Hero));
}

#[test]
fn iron_man_armor_can_attack_as_a_creature_when_it_has_been_there_all_turn() {
    let mut state = plains();
    let armor = put(&mut state, P0, "Iron Man Armor", Zone::Battlefield);
    put(&mut state, P0, "Sol Ring", Zone::Battlefield);
    pool(&mut state, P0, &[], 2);
    activate(&mut state, armor, 0, &[]);
    settled(&mut state);
    attack_with(&mut state, vec![armor], |_, _| None);
    assert_eq!(life(&state, P1), 18, "a 2/2 flier");
}

#[test]
fn iron_man_armor_comes_unattached_when_it_becomes_a_creature() {
    let mut state = plains();
    let armor = put(&mut state, P0, "Iron Man Armor", Zone::Battlefield);
    let elves = put(&mut state, P0, "Llanowar Elves", Zone::Battlefield);
    pool(&mut state, P0, &[], 2);
    equip_to(&mut state, armor, 1, elves);
    assert_eq!(power_toughness(&state, elves), (3, 2));
    pool(&mut state, P0, &[], 2);
    activate(&mut state, armor, 0, &[]);
    settled(&mut state);
    assert!(engine::object_has_type(&state, armor, CardType::Creature));
    assert_eq!(attached_to(&state, armor), None, "301.5c");
    assert_eq!(power_toughness(&state, elves), (1, 1));
    assert!(!keyword(&state, elves, Keywords::FLYING));
}

#[test]
fn iron_man_armor_cant_equip_while_it_is_a_creature() {
    let mut state = plains();
    let armor = put(&mut state, P0, "Iron Man Armor", Zone::Battlefield);
    let elves = put(&mut state, P0, "Llanowar Elves", Zone::Battlefield);
    pool(&mut state, P0, &[], 4);
    activate(&mut state, armor, 0, &[]);
    settled(&mut state);
    // The ability may be activated (even naming the Armor itself, a creature
    // you control) but does nothing.
    activate(&mut state, armor, 1, &[Target::Object(elves)]);
    settled(&mut state);
    assert_eq!(attached_to(&state, armor), None);
    assert_eq!(power_toughness(&state, elves), (1, 1));
    pool(&mut state, P0, &[], 2);
    if ability_targets(&state, armor, 1).contains(&Target::Object(armor)) {
        activate(&mut state, armor, 1, &[Target::Object(armor)]);
        settled(&mut state);
    }
    assert_eq!(attached_to(&state, armor), None);
    assert!(engine::object_has_type(&state, armor, CardType::Creature));
}

#[test]
fn iron_man_armor_animation_does_nothing_while_it_is_already_a_creature() {
    // A second activation in the same turn changes nothing: the Armor is a
    // creature, so "if this Equipment isn't a creature" fails.
    let mut state = plains();
    let armor = put(&mut state, P0, "Iron Man Armor", Zone::Battlefield);
    pool(&mut state, P0, &[], 4);
    activate(&mut state, armor, 0, &[]);
    settled(&mut state);
    assert_eq!(mana(&state, P0, ManaColor::C), 2);
    let stamp = state.objects.get(armor).v4.animation_timestamp;
    assert!(stamp.is_some(), "animated by its own ability");
    assert_eq!(power_toughness(&state, armor), (1, 1));
    activate(&mut state, armor, 0, &[]);
    settled(&mut state);
    assert_eq!(mana(&state, P0, ManaColor::C), 0, "the cost is still paid");
    assert_eq!(state.objects.get(armor).v4.animation_timestamp, stamp);
    assert_eq!(power_toughness(&state, armor), (1, 1));
    assert!(keyword(&state, armor, Keywords::FLYING));

    // Already a creature through another effect (Karn, the Great Creator's
    // +1 makes it a 3/3 artifact creature): the ability replaces nothing, so
    // it stays a 3/3 without flying, and not a Construct Hero.
    let mut state = plains();
    let karn = put(&mut state, P0, "Karn, the Great Creator", Zone::Hand);
    let other = put(&mut state, P0, "Iron Man Armor", Zone::Battlefield);
    pool(&mut state, P0, &[], 4);
    cast(&mut state, karn, &[]);
    settled(&mut state);
    activate(&mut state, karn, 0, &[Target::Object(other)]);
    settled(&mut state);
    assert!(engine::object_has_type(&state, other, CardType::Creature));
    assert_eq!(power_toughness(&state, other), (3, 3), "mana value 3");
    pool(&mut state, P0, &[], 2);
    activate(&mut state, other, 0, &[]);
    settled(&mut state);
    assert_eq!(mana(&state, P0, ManaColor::C), 0, "the cost is still paid");
    assert_eq!(state.objects.get(other).v4.animation_timestamp, None);
    assert_eq!(power_toughness(&state, other), (3, 3));
    assert!(!keyword(&state, other, Keywords::FLYING));
    assert!(!engine::has_effective_subtype(&state, other, Subtype::Hero));
}

/// Runs `check` for each player as the active one, live and with a reload at
/// every checkpoint.
fn issue1574_cases(check: impl Fn(PlayerId, bool)) {
    for actor in [P0, P1] {
        for reloaded in [false, true] {
            check(actor, reloaded);
        }
    }
}

fn issue1574_checkpoint(state: &mut GameState, reloaded: bool) {
    if reloaded {
        let hash = state.state_hash();
        *state = serde_json::from_str(&serde_json::to_string(state).unwrap()).unwrap();
        assert_eq!(state.state_hash(), hash);
    }
}

fn issue1574_main_phase(actor: PlayerId) -> GameState {
    let mut state = plains();
    state.active_player = actor;
    state.priority_player = actor;
    state
}

/// `actor`'s first main phase with an Iron Man Armor and two other artifacts.
fn issue1574_board(actor: PlayerId) -> (GameState, ObjectId) {
    let mut state = issue1574_main_phase(actor);
    let armor = put(&mut state, actor, "Iron Man Armor", Zone::Battlefield);
    put(&mut state, actor, "Wurmcoil Engine", Zone::Battlefield);
    put(&mut state, actor, "Wurmcoil Engine", Zone::Battlefield);
    (state, armor)
}

/// Puts the Armor's animation on the stack for {2} and keeps priority.
fn issue1574_activate(state: &mut GameState, actor: PlayerId, armor: ObjectId) {
    let below = state.stack.len();
    pool(state, actor, &[], 2);
    activate(state, armor, 0, &[]);
    on_the_stack(state);
    assert_eq!(state.stack.len(), below + 1);
}

fn issue1574_cast_dress_down(state: &mut GameState, actor: PlayerId) {
    let dress = put(state, actor, "Dress Down", Zone::Hand);
    pool(state, actor, &[ManaColor::U], 1);
    cast(state, dress, &[]);
    settled(state);
    assert_eq!(zone(state, dress), Zone::Battlefield);
}

/// `actor`'s opponent flashes in Tishana's Tidebinder, and its trigger
/// counters the ability on top of the stack. Everything below that ability is
/// still on the stack afterwards.
fn issue1574_tidebinder(state: &mut GameState, actor: PlayerId) -> ObjectId {
    let opponent = actor.opponent();
    let ability = Target::StackItem(state.stack.last().unwrap().v4.stack_item_id);
    let below = state.stack.len() - 1;
    let tidebinder = put(state, opponent, "Tishana's Tidebinder", Zone::Hand);
    pool(state, opponent, &[ManaColor::U], 2);
    assert!(matches!(next(state), Decision::CastSpellOrPass { .. }));
    assert_eq!(state.priority_player, actor);
    act(state, Action::Pass);
    assert!(matches!(next(state), Decision::CastSpellOrPass { .. }));
    assert_eq!(state.priority_player, opponent);
    cast(state, tidebinder, &[]);
    match settle(state) {
        Some(Decision::ChooseTargets { legal_targets, .. }) => {
            assert!(legal_targets.contains(&ability))
        }
        other => panic!("expected Tidebinder's target, got {other:?}"),
    }
    act(state, Action::ChooseTarget(ability));
    for _ in 0..10 {
        assert!(matches!(next(state), Decision::CastSpellOrPass { .. }));
        if state.stack.len() == below {
            return tidebinder;
        }
        act(state, Action::Pass);
    }
    panic!("Tidebinder's trigger did not resolve");
}

/// The Armor is a flying creature on the battlefield of this size.
fn issue1574_assert_flier(state: &GameState, armor: ObjectId, size: i32) {
    assert_eq!(zone(state, armor), Zone::Battlefield);
    assert!(engine::object_has_type(state, armor, CardType::Creature));
    assert_eq!(power_toughness(state, armor), (size, size));
    assert!(keyword(state, armor, Keywords::FLYING));
}

#[test]
fn issue1574_armor_animated_after_tidebinder_keeps_its_bonus() {
    issue1574_cases(|actor, reloaded| {
        let (mut state, armor) = issue1574_board(actor);
        issue1574_activate(&mut state, actor, armor);
        let first = state.stack.last().unwrap().v4.stack_item_id;
        issue1574_activate(&mut state, actor, armor);
        assert_eq!(state.stack.len(), 2);
        let tidebinder = issue1574_tidebinder(&mut state, actor);

        // Only the first activation is left, and the Armor has no abilities.
        assert_eq!(state.stack.len(), 1);
        assert_eq!(state.stack[0].v4.stack_item_id, first);
        assert!(!engine::object_has_type(&state, armor, CardType::Creature));
        assert_eq!(state.priority_player, actor);
        pool(&mut state, actor, &[], 2);
        assert!(!activatable(&mut state, armor, 0));

        // The animation is newer than Tidebinder's effect (613.7).
        issue1574_checkpoint(&mut state, reloaded);
        settled(&mut state);
        issue1574_assert_flier(&state, armor, 3);
        issue1574_checkpoint(&mut state, reloaded);
        settled(&mut state);
        issue1574_assert_flier(&state, armor, 3);

        // Its printed abilities come back, and the bonus still counts once.
        event::propose_and_commit(
            &mut state,
            ProposedEvent::zone_change(tidebinder, Zone::Hand),
        );
        settled(&mut state);
        issue1574_assert_flier(&state, armor, 3);
    });
}

#[test]
fn issue1574_tidebinder_after_the_animation_takes_the_bonus() {
    issue1574_cases(|actor, reloaded| {
        let (mut state, armor) = issue1574_board(actor);
        issue1574_activate(&mut state, actor, armor);
        settled(&mut state);
        issue1574_assert_flier(&state, armor, 3);
        issue1574_activate(&mut state, actor, armor);
        issue1574_checkpoint(&mut state, reloaded);
        issue1574_tidebinder(&mut state, actor);
        settled(&mut state);
        assert_eq!(zone(&state, armor), Zone::Graveyard, "a 0/0");
    });
}

#[test]
fn issue1574_armor_animated_after_dress_down_keeps_its_bonus() {
    issue1574_cases(|actor, reloaded| {
        let (mut state, armor) = issue1574_board(actor);
        issue1574_cast_dress_down(&mut state, actor);
        issue1574_activate(&mut state, actor, armor);
        issue1574_checkpoint(&mut state, reloaded);
        settled(&mut state);
        issue1574_assert_flier(&state, armor, 3);
        issue1574_checkpoint(&mut state, reloaded);
        settled(&mut state);
        issue1574_assert_flier(&state, armor, 3);
    });
}

#[test]
fn issue1574_dress_down_after_the_animation_takes_the_bonus() {
    issue1574_cases(|actor, reloaded| {
        let (mut state, armor) = issue1574_board(actor);
        // A +1/+1 counter keeps the Armor alive, to show that only the
        // counter is left.
        state.objects.get_mut(armor).counters.plus1_plus1 = 1;
        issue1574_activate(&mut state, actor, armor);
        settled(&mut state);
        issue1574_assert_flier(&state, armor, 4);
        issue1574_cast_dress_down(&mut state, actor);
        issue1574_checkpoint(&mut state, reloaded);
        settled(&mut state);
        assert_eq!(zone(&state, armor), Zone::Battlefield);
        assert_eq!(power_toughness(&state, armor), (1, 1));
        assert!(!keyword(&state, armor, Keywords::FLYING));
    });
}

#[test]
fn issue1574_armor_without_a_removal_keeps_its_size_until_cleanup() {
    issue1574_cases(|actor, reloaded| {
        let (mut state, armor) = issue1574_board(actor);
        issue1574_activate(&mut state, actor, armor);
        issue1574_checkpoint(&mut state, reloaded);
        settled(&mut state);
        issue1574_assert_flier(&state, armor, 3);
        issue1574_checkpoint(&mut state, reloaded);
        pass_until(&mut state, |state| state.active_player != actor);
        assert_eq!(zone(&state, armor), Zone::Battlefield);
        assert!(!engine::object_has_type(&state, armor, CardType::Creature));
        assert!(!keyword(&state, armor, Keywords::FLYING));
        assert_eq!(power_toughness(&state, armor), (0, 0), "no bonus is left");
    });
}

#[test]
fn issue1574_zoetic_glyph_does_not_bring_back_a_removed_bonus() {
    issue1574_cases(|actor, reloaded| {
        let (mut state, armor) = issue1574_board(actor);
        state.objects.get_mut(armor).counters.plus1_plus1 = 1;
        issue1574_activate(&mut state, actor, armor);
        settled(&mut state);
        issue1574_cast_dress_down(&mut state, actor);
        let glyph = put(&mut state, actor, "Zoetic Glyph", Zone::Hand);
        pool(&mut state, actor, &[ManaColor::U], 2);
        cast(&mut state, glyph, &[Target::Object(armor)]);
        settled(&mut state);
        assert_eq!(attached_to(&state, glyph), Some(armor));
        issue1574_checkpoint(&mut state, reloaded);
        settled(&mut state);
        // The Glyph's 5/4 and the counter.
        assert_eq!(power_toughness(&state, armor), (6, 5));
        assert!(!keyword(&state, armor, Keywords::FLYING));
    });
}

#[test]
fn issue1574_a_copy_of_the_armor_gets_no_bonus_from_another_cards_animation() {
    issue1574_cases(|actor, reloaded| {
        let mut state = issue1574_main_phase(actor);
        let armor = put(&mut state, actor, "Iron Man Armor", Zone::Battlefield);
        let coating = put(&mut state, actor, "Liquimetal Coating", Zone::Battlefield);
        let factory = put(&mut state, actor, "Mishra's Factory", Zone::Battlefield);
        issue1574_cast_dress_down(&mut state, actor);
        activate(&mut state, coating, 0, &[Target::Object(factory)]);
        settled(&mut state);
        // The Factory's own animation is newer than Dress Down.
        pool(&mut state, actor, &[], 1);
        activate(&mut state, factory, 0, &[]);
        settled(&mut state);
        assert_eq!(power_toughness(&state, factory), (2, 2));
        let glyph = put(&mut state, actor, "Zoetic Glyph", Zone::Hand);
        pool(&mut state, actor, &[ManaColor::U], 2);
        cast(&mut state, glyph, &[Target::Object(factory)]);
        settled(&mut state);
        assert_eq!(power_toughness(&state, factory), (5, 4));

        let saheeli = put(&mut state, actor, "Saheeli, Sublime Artificer", Zone::Hand);
        pool(&mut state, actor, &[ManaColor::U, ManaColor::R], 1);
        cast(&mut state, saheeli, &[]);
        settled(&mut state);
        activate(
            &mut state,
            saheeli,
            0,
            &[Target::Object(factory), Target::Object(armor)],
        );
        settled(&mut state);
        issue1574_checkpoint(&mut state, reloaded);
        settled(&mut state);
        assert_eq!(engine::effective_name(&state, factory), "Iron Man Armor");
        assert!(state.objects.get(factory).v4.animation_timestamp.is_some());
        assert_eq!(attached_to(&state, glyph), Some(factory));
        assert_eq!(power_toughness(&state, factory), (5, 4), "only the Glyph's");
    });
}

#[test]
fn issue1574_nettlecyst_keeps_its_bonus_when_the_armor_loses_its_own() {
    issue1574_cases(|actor, reloaded| {
        let (mut state, armor) = issue1574_board(actor);
        let cyst = put(&mut state, actor, "Nettlecyst", Zone::Battlefield);
        issue1574_activate(&mut state, actor, armor);
        settled(&mut state);
        issue1574_assert_flier(&state, armor, 4);
        pool(&mut state, actor, &[], 2);
        equip_to(&mut state, cyst, 0, armor);
        issue1574_assert_flier(&state, armor, 8);

        // Tidebinder's effect is newer than the animation, so only the
        // Nettlecyst's bonus for four artifacts is left.
        issue1574_activate(&mut state, actor, armor);
        let tidebinder = issue1574_tidebinder(&mut state, actor);
        issue1574_checkpoint(&mut state, reloaded);
        settled(&mut state);
        assert_eq!(zone(&state, armor), Zone::Battlefield);
        assert_eq!(attached_to(&state, cyst), Some(armor));
        assert_eq!(power_toughness(&state, armor), (4, 4));
        assert!(!keyword(&state, armor, Keywords::FLYING));

        event::propose_and_commit(
            &mut state,
            ProposedEvent::zone_change(tidebinder, Zone::Hand),
        );
        settled(&mut state);
        issue1574_assert_flier(&state, armor, 8);
    });
}

/// Plays on to `player`'s next first main phase with an empty stack.
fn issue1574_to_main(state: &mut GameState, player: PlayerId) {
    pass_until(state, |state| {
        state.active_player == player
            && state.step == Step::Main1
            && state.stack.is_empty()
            && state.engine.pending_triggers.is_empty()
    });
}

/// `actor` exiles the opponent's Wurmcoil Engine with an Assimilation Aegis
/// and equips `host`, which becomes a copy of the Wurmcoil Engine.
fn issue1574_aegis(state: &mut GameState, actor: PlayerId, host: ObjectId) -> ObjectId {
    let model = put(
        state,
        actor.opponent(),
        "Wurmcoil Engine",
        Zone::Battlefield,
    );
    let aegis = put(state, actor, "Assimilation Aegis", Zone::Hand);
    pool(state, actor, &[ManaColor::U, ManaColor::W], 1);
    cast(state, aegis, &[]);
    assert!(matches!(
        settle(state),
        Some(Decision::ChooseTargets { .. })
    ));
    choose_target(state, Target::Object(model));
    settled(state);
    assert_eq!(zone(state, model), Zone::Exile);
    pool(state, actor, &[ManaColor::W; 2], 0);
    equip_to(state, aegis, 0, host);
    assert_eq!(engine::effective_name(state, host), "Wurmcoil Engine");
    aegis
}

fn issue1574_disenchant(state: &mut GameState, player: PlayerId, target: ObjectId) {
    let spell = put(state, player, "Disenchant", Zone::Hand);
    pool(state, player, &[ManaColor::W], 1);
    cast(state, spell, &[Target::Object(target)]);
    settled(state);
    assert_eq!(zone(state, target), Zone::Graveyard);
}

fn issue1574_saheeli(state: &mut GameState, actor: PlayerId) -> ObjectId {
    let saheeli = put(state, actor, "Saheeli, Sublime Artificer", Zone::Hand);
    pool(state, actor, &[ManaColor::U, ManaColor::R], 1);
    cast(state, saheeli, &[]);
    settled(state);
    saheeli
}

/// Saheeli's -2: `host` becomes a copy of `model` until end of turn.
fn issue1574_saheeli_copy(
    state: &mut GameState,
    saheeli: ObjectId,
    host: ObjectId,
    model: ObjectId,
) {
    let name = engine::effective_name(state, model).to_string();
    activate(
        state,
        saheeli,
        0,
        &[Target::Object(host), Target::Object(model)],
    );
    settled(state);
    assert_eq!(engine::effective_name(state, host), name);
}

#[test]
fn issue1574_a_copy_of_the_armor_keeps_the_bonus_of_its_own_animation() {
    issue1574_cases(|actor, reloaded| {
        let mut state = issue1574_main_phase(actor);
        let armor = put(&mut state, actor, "Iron Man Armor", Zone::Battlefield);
        let metamorph = put(&mut state, actor, "Phyrexian Metamorph", Zone::Hand);
        pool(&mut state, actor, &[ManaColor::U], 3);
        cast(&mut state, metamorph, &[]);
        assert!(matches!(
            settle(&mut state),
            Some(Decision::ChooseEffectTargets { .. })
        ));
        choose_target(&mut state, Target::Object(armor));
        settled(&mut state);
        assert_eq!(engine::effective_name(&state, metamorph), "Iron Man Armor");
        issue1574_cast_dress_down(&mut state, actor);
        issue1574_activate(&mut state, actor, metamorph);
        issue1574_checkpoint(&mut state, reloaded);
        settled(&mut state);
        issue1574_checkpoint(&mut state, reloaded);
        settled(&mut state);
        issue1574_assert_flier(&state, metamorph, 2);
    });
}

#[test]
fn issue1574_an_old_factory_animation_gives_the_armor_no_bonus() {
    issue1574_cases(|actor, reloaded| {
        let opponent = actor.opponent();
        let mut state = issue1574_main_phase(actor);
        let armor = put(&mut state, actor, "Iron Man Armor", Zone::Battlefield);
        let factory = put(&mut state, actor, "Mishra's Factory", Zone::Battlefield);
        // A first Zoetic Glyph makes the Armor a creature that can carry the
        // Aegis. The Armor becomes a Wurmcoil Engine.
        let glyph = put(&mut state, actor, "Zoetic Glyph", Zone::Hand);
        pool(&mut state, actor, &[ManaColor::U], 2);
        cast(&mut state, glyph, &[Target::Object(armor)]);
        settled(&mut state);
        let aegis = issue1574_aegis(&mut state, actor, armor);

        // Until end of turn it is a Mishra's Factory and animates itself as
        // one, after Tidebinder's effect removed its abilities.
        pool(&mut state, actor, &[], 1);
        activate(&mut state, factory, 0, &[]);
        settled(&mut state);
        let saheeli = issue1574_saheeli(&mut state, actor);
        issue1574_saheeli_copy(&mut state, saheeli, armor, factory);
        for _ in 0..2 {
            pool(&mut state, actor, &[], 1);
            activate(&mut state, armor, 0, &[]);
            on_the_stack(&mut state);
        }
        assert_eq!(state.stack.len(), 2);
        issue1574_tidebinder(&mut state, actor);
        settled(&mut state);
        assert!(state.objects.get(armor).v4.animation_timestamp.is_some());

        // On the next turn it is a Wurmcoil Engine again, gets a second
        // Glyph and loses the Aegis.
        issue1574_next_main(&mut state, opponent, reloaded);
        assert_eq!(engine::effective_name(&state, armor), "Wurmcoil Engine");
        let glyph = put(&mut state, opponent, "Zoetic Glyph", Zone::Hand);
        pool(&mut state, opponent, &[ManaColor::U], 2);
        cast(&mut state, glyph, &[Target::Object(armor)]);
        settled(&mut state);
        issue1574_checkpoint(&mut state, reloaded);
        issue1574_disenchant(&mut state, opponent, aegis);
        issue1574_checkpoint(&mut state, reloaded);
        settled(&mut state);
        assert_eq!(engine::effective_name(&state, armor), "Iron Man Armor");
        assert_eq!(zone(&state, armor), Zone::Battlefield);
        assert_eq!(power_toughness(&state, armor), (5, 4), "only the Glyph's");

        // Four damage is lethal.
        let slash = put(&mut state, opponent, "Flame Slash", Zone::Hand);
        pool(&mut state, opponent, &[ManaColor::R], 0);
        cast(&mut state, slash, &[Target::Object(armor)]);
        settled(&mut state);
        assert_eq!(zone(&state, armor), Zone::Graveyard);
    });
}

/// Lets only the top item of the stack resolve. The active player then has
/// priority again.
fn issue1574_resolve_top(state: &mut GameState) {
    let below = state.stack.len() - 1;
    for _ in 0..10 {
        assert!(matches!(next(state), Decision::CastSpellOrPass { .. }));
        if state.stack.len() == below {
            return;
        }
        act(state, Action::Pass);
    }
    panic!("the top item did not resolve");
}

/// The Thespian's Stage `stage` becomes a copy of `land`. As a copy, its own
/// ability follows the printed ones of the copied card.
fn issue1574_stage_copy(state: &mut GameState, actor: PlayerId, stage: ObjectId, land: ObjectId) {
    let own = match engine::effective_name(state, stage) {
        "Thespian's Stage" => 0,
        shown => def(shown).activated_abilities.len() as u8,
    };
    pool(state, actor, &[], 2);
    activate(state, stage, own, &[Target::Object(land)]);
    on_the_stack(state);
    issue1574_resolve_top(state);
    assert_eq!(
        state.objects.get(stage).card_def,
        state.objects.get(land).card_def
    );
}

/// `actor` controls Warleader's Call, Shifting Woodland and an untapped
/// Thespian's Stage that is a copy of `first`. Dress Down has resolved, and an
/// Iron Man Armor is one of the four card types in the graveyard. Returns the
/// Stage, the Woodland and the Armor card.
fn issue1574_stage_board(
    actor: PlayerId,
    first: &str,
) -> (GameState, ObjectId, ObjectId, ObjectId) {
    let mut state = issue1574_main_phase(actor);
    put(&mut state, actor, "Warleader's Call", Zone::Battlefield);
    let woodland = put(&mut state, actor, "Shifting Woodland", Zone::Battlefield);
    let stage = put(&mut state, actor, "Thespian's Stage", Zone::Battlefield);
    let card = put(&mut state, actor, "Iron Man Armor", Zone::Graveyard);
    for name in ["Gurmag Angler", "Lightning Bolt", "Island"] {
        put(&mut state, actor, name, Zone::Graveyard);
    }
    let land = if first == "Shifting Woodland" {
        woodland
    } else {
        put(&mut state, actor, first, Zone::Battlefield)
    };
    issue1574_stage_copy(&mut state, actor, stage, land);
    // As on a later turn.
    state.objects.get_mut(stage).tapped = false;
    issue1574_cast_dress_down(&mut state, actor);
    (state, stage, woodland, card)
}

/// The Stage's Shifting Woodland ability makes it a copy of the Armor `card`.
fn issue1574_woodland_copy(
    state: &mut GameState,
    actor: PlayerId,
    stage: ObjectId,
    card: ObjectId,
) {
    assert_eq!(engine::effective_name(state, stage), "Shifting Woodland");
    pool(state, actor, &[ManaColor::G; 2], 2);
    activate(state, stage, 0, &[Target::Object(card)]);
    on_the_stack(state);
    issue1574_resolve_top(state);
    assert_eq!(engine::effective_name(state, stage), "Iron Man Armor");
}

/// Lets the held animation resolve and checks the size with Warleader's Call,
/// then also with a Zoetic Glyph. `bonus` is the Armor's own.
fn issue1574_check_stage_bonus(
    mut state: GameState,
    actor: PlayerId,
    reloaded: bool,
    stage: ObjectId,
    bonus: i32,
) {
    issue1574_checkpoint(&mut state, reloaded);
    assert_eq!(state.stack.len(), 1);
    settled(&mut state);
    issue1574_checkpoint(&mut state, reloaded);
    settled(&mut state);
    issue1574_assert_flier(&state, stage, 1 + bonus);
    let glyph = put(&mut state, actor, "Zoetic Glyph", Zone::Hand);
    pool(&mut state, actor, &[ManaColor::U], 2);
    cast(&mut state, glyph, &[Target::Object(stage)]);
    settled(&mut state);
    issue1574_checkpoint(&mut state, reloaded);
    settled(&mut state);
    assert_eq!(attached_to(&state, glyph), Some(stage));
    assert_eq!(power_toughness(&state, stage), (6 + bonus, 5 + bonus));
}

/// The ability on the stack is the Factory's (113.7a), although the permanent
/// is the Armor when it resolves. That it becomes the Armor's 0/0 flier then,
/// and not a 2/2, is #1663.
#[test]
fn issue1574_a_factory_ability_that_resolves_on_the_armor_gives_no_bonus() {
    issue1574_cases(|actor, reloaded| {
        let (mut state, stage, woodland, card) = issue1574_stage_board(actor, "Mishra's Factory");
        pool(&mut state, actor, &[], 1);
        activate(&mut state, stage, 0, &[]);
        on_the_stack(&mut state);
        issue1574_checkpoint(&mut state, reloaded);
        issue1574_stage_copy(&mut state, actor, stage, woodland);
        issue1574_checkpoint(&mut state, reloaded);
        issue1574_woodland_copy(&mut state, actor, stage, card);
        issue1574_checkpoint(&mut state, reloaded);

        // The save still knows the card whose ability is on the stack.
        let save = serde_json::to_value(&state).unwrap();
        let was_factory = serde_json::json!([
            stage,
            state.objects.get(stage).zone_change_count,
            id("Mishra's Factory")
        ]);
        assert!(save["standard_v1"]["copied_card_defs"]
            .as_array()
            .unwrap()
            .contains(&was_factory));
        issue1574_check_stage_bonus(state, actor, reloaded, stage, 0);
    });
}

/// The same copies follow while the ability is on the stack, but it is the
/// Armor's.
#[test]
fn issue1574_an_armor_ability_keeps_its_bonus_through_the_same_copies() {
    issue1574_cases(|actor, reloaded| {
        let (mut state, stage, woodland, card) = issue1574_stage_board(actor, "Shifting Woodland");
        issue1574_woodland_copy(&mut state, actor, stage, card);
        issue1574_activate(&mut state, actor, stage);
        issue1574_checkpoint(&mut state, reloaded);
        issue1574_stage_copy(&mut state, actor, stage, woodland);
        issue1574_checkpoint(&mut state, reloaded);
        issue1574_woodland_copy(&mut state, actor, stage, card);
        issue1574_check_stage_bonus(state, actor, reloaded, stage, 1);
    });
}

/// A known gap, as before #1574: the bonus is missing, although the animation
/// is the Armor's own. The game can't rule out that it was the Factory's.
#[test]
fn issue1574_an_armor_that_was_a_factory_gets_no_bonus_after_a_removal() {
    issue1574_cases(|actor, reloaded| {
        let (mut state, stage, woodland, card) = issue1574_stage_board(actor, "Mishra's Factory");
        issue1574_stage_copy(&mut state, actor, stage, woodland);
        issue1574_woodland_copy(&mut state, actor, stage, card);
        issue1574_activate(&mut state, actor, stage);
        issue1574_check_stage_bonus(state, actor, reloaded, stage, 0);
    });
}

/// Plays on to the first main phase of `player`'s next turn, across one
/// cleanup, with a checkpoint on both sides.
fn issue1574_next_main(state: &mut GameState, player: PlayerId, reloaded: bool) {
    assert_ne!(state.active_player, player);
    issue1574_checkpoint(state, reloaded);
    issue1574_to_main(state, player);
    issue1574_checkpoint(state, reloaded);
}

fn issue1574_assert_not_a_creature(state: &GameState, object: ObjectId, name: &str) {
    assert_eq!(engine::effective_name(state, object), name);
    assert_eq!(zone(state, object), Zone::Battlefield);
    assert!(!engine::object_has_type(state, object, CardType::Creature));
    assert!(!keyword(state, object, Keywords::FLYING));
}

/// Pays `cost` for the animation of a land and lets it resolve.
fn issue1574_animate_land(state: &mut GameState, actor: PlayerId, land: ObjectId, cost: u8) {
    pool(state, actor, &[], cost);
    activate(state, land, 0, &[]);
    settled(state);
    assert!(engine::object_has_type(state, land, CardType::Creature));
}

/// The game as a save from before animations were recorded: the timestamps
/// are there, their records are not.
fn issue1574_forget_animation_records(state: &mut GameState) {
    let mut save = serde_json::to_value(&*state).unwrap();
    let history = save["engine"]["event_history"].as_array_mut().unwrap();
    let before = history.len();
    history.retain(|event| {
        event["CopyEntryProvenanceV1"]["journal"]
            .get("LandAnimated")
            .is_none()
    });
    assert!(history.len() < before, "there was a record");
    *state = serde_json::from_value(save).unwrap();
}

#[test]
fn issue1574_the_armors_animation_ends_at_cleanup_under_an_aegis_copy() {
    issue1574_cases(|actor, reloaded| {
        for removed in [false, true] {
            let opponent = actor.opponent();
            let (mut state, armor) = issue1574_board(actor);
            issue1574_activate(&mut state, actor, armor);
            if removed {
                issue1574_activate(&mut state, actor, armor);
                issue1574_tidebinder(&mut state, actor);
            }
            settled(&mut state);
            issue1574_assert_flier(&state, armor, 3);
            let aegis = issue1574_aegis(&mut state, actor, armor);
            issue1574_next_main(&mut state, opponent, reloaded);
            issue1574_disenchant(&mut state, opponent, aegis);
            issue1574_assert_not_a_creature(&state, armor, "Iron Man Armor");
        }
    });
}

/// The record is the Armor's own, but its animation is over.
#[test]
fn issue1574_an_ended_armor_animation_gives_no_bonus_on_the_next_turn() {
    issue1574_cases(|actor, reloaded| {
        let opponent = actor.opponent();
        let mut state = issue1574_main_phase(actor);
        let armor = put(&mut state, actor, "Iron Man Armor", Zone::Battlefield);
        put(&mut state, actor, "Warleader's Call", Zone::Battlefield);
        issue1574_activate(&mut state, actor, armor);
        issue1574_activate(&mut state, actor, armor);
        issue1574_tidebinder(&mut state, actor);
        settled(&mut state);
        issue1574_assert_flier(&state, armor, 2);
        let aegis = issue1574_aegis(&mut state, actor, armor);

        // The Armor is a Wurmcoil Engine at cleanup. On the next turn it gets
        // a Zoetic Glyph and loses the Aegis.
        issue1574_next_main(&mut state, opponent, reloaded);
        assert_eq!(state.objects.get(armor).v4.animation_timestamp, None);
        let glyph = put(&mut state, opponent, "Zoetic Glyph", Zone::Hand);
        pool(&mut state, opponent, &[ManaColor::U], 2);
        cast(&mut state, glyph, &[Target::Object(armor)]);
        settled(&mut state);
        issue1574_disenchant(&mut state, opponent, aegis);
        issue1574_checkpoint(&mut state, reloaded);
        assert_eq!(engine::effective_name(&state, armor), "Iron Man Armor");
        // The Glyph's 5/4 and the Call's +1/+1.
        assert_eq!(power_toughness(&state, armor), (6, 5));

        let dismember = put(&mut state, opponent, "Dismember", Zone::Hand);
        pool(&mut state, opponent, &[ManaColor::B; 2], 1);
        cast(&mut state, dismember, &[Target::Object(armor)]);
        settled(&mut state);
        assert_eq!(zone(&state, armor), Zone::Graveyard);
    });
}

#[test]
fn issue1574_a_factorys_animation_ends_at_cleanup_under_an_aegis_copy() {
    issue1574_cases(|actor, reloaded| {
        let opponent = actor.opponent();
        let mut state = issue1574_main_phase(actor);
        let factory = put(&mut state, actor, "Mishra's Factory", Zone::Battlefield);
        issue1574_animate_land(&mut state, actor, factory, 1);
        let aegis = issue1574_aegis(&mut state, actor, factory);
        issue1574_next_main(&mut state, opponent, reloaded);
        issue1574_disenchant(&mut state, opponent, aegis);
        issue1574_assert_not_a_creature(&state, factory, "Mishra's Factory");
    });
}

/// Every card here is on the Vintage Cube list.
#[test]
fn issue1574_a_copied_armors_animation_ends_with_saheelis_copy() {
    issue1574_cases(|actor, reloaded| {
        let mut state = issue1574_main_phase(actor);
        let armor = put(&mut state, actor, "Iron Man Armor", Zone::Battlefield);
        let ring = put(&mut state, actor, "Sol Ring", Zone::Battlefield);
        let saheeli = issue1574_saheeli(&mut state, actor);
        issue1574_saheeli_copy(&mut state, saheeli, ring, armor);
        issue1574_activate(&mut state, actor, ring);
        settled(&mut state);
        issue1574_assert_flier(&state, ring, 2);

        // A new copy on the next own turn has not been animated.
        issue1574_next_main(&mut state, actor.opponent(), reloaded);
        issue1574_assert_not_a_creature(&state, ring, "Sol Ring");
        issue1574_next_main(&mut state, actor, reloaded);
        issue1574_saheeli_copy(&mut state, saheeli, ring, armor);
        issue1574_assert_not_a_creature(&state, ring, "Iron Man Armor");
    });
}

/// Two lands of the Vintage Cube and a basic land are enough.
#[test]
fn issue1574_a_stages_animation_ends_at_cleanup_under_a_later_copy() {
    issue1574_cases(|actor, reloaded| {
        let opponent = actor.opponent();
        let mut state = issue1574_main_phase(actor);
        let pit = put(&mut state, actor, "Creeping Tar Pit", Zone::Battlefield);
        let island = put(&mut state, actor, "Island", Zone::Battlefield);
        let stage = put(&mut state, actor, "Thespian's Stage", Zone::Battlefield);
        issue1574_stage_copy(&mut state, actor, stage, pit);
        issue1574_next_main(&mut state, opponent, reloaded);
        issue1574_next_main(&mut state, actor, reloaded);
        pool(&mut state, actor, &[ManaColor::U, ManaColor::B], 1);
        activate(&mut state, stage, 0, &[]);
        settled(&mut state);
        assert_eq!(power_toughness(&state, stage), (3, 2));
        issue1574_stage_copy(&mut state, actor, stage, island);

        // On the next own turn it is a Tar Pit again, but not animated.
        issue1574_next_main(&mut state, opponent, reloaded);
        issue1574_next_main(&mut state, actor, reloaded);
        issue1574_stage_copy(&mut state, actor, stage, pit);
        issue1574_assert_not_a_creature(&state, stage, "Creeping Tar Pit");
    });
}

// A permanent that has been two cards with an animation keeps the rule from
// before #1574: the card it shows at cleanup decides.

/// Soulstone Sanctuary's own animation is permanent. A Factory's that comes
/// later ends, and the Sanctuary stays a creature with its Rancor.
#[test]
fn issue1574_a_permanent_animation_survives_a_later_factory_animation() {
    issue1574_cases(|actor, reloaded| {
        let mut state = issue1574_main_phase(actor);
        let sanctuary = put(&mut state, actor, "Soulstone Sanctuary", Zone::Battlefield);
        let factory = put(&mut state, actor, "Mishra's Factory", Zone::Battlefield);
        let coating = put(&mut state, actor, "Liquimetal Coating", Zone::Battlefield);
        issue1574_animate_land(&mut state, actor, sanctuary, 4);
        let rancor = put(&mut state, actor, "Rancor", Zone::Hand);
        pool(&mut state, actor, &[ManaColor::G], 0);
        cast(&mut state, rancor, &[Target::Object(sanctuary)]);
        settled(&mut state);
        assert_eq!(power_toughness(&state, sanctuary), (5, 3));

        // Until end of turn it is a Mishra's Factory and animates itself.
        activate(&mut state, coating, 0, &[Target::Object(sanctuary)]);
        settled(&mut state);
        issue1574_animate_land(&mut state, actor, factory, 1);
        let saheeli = issue1574_saheeli(&mut state, actor);
        issue1574_saheeli_copy(&mut state, saheeli, sanctuary, factory);
        issue1574_animate_land(&mut state, actor, sanctuary, 1);

        issue1574_next_main(&mut state, actor.opponent(), reloaded);
        assert_eq!(
            engine::effective_name(&state, sanctuary),
            "Soulstone Sanctuary"
        );
        assert_eq!(attached_to(&state, rancor), Some(sanctuary));
        assert!(engine::object_has_type(
            &state,
            sanctuary,
            CardType::Creature
        ));
        assert_eq!(power_toughness(&state, sanctuary), (5, 3));
    });
}

/// The Stage becomes another land while its ability is on the stack, so the
/// record names that land and its duration. At cleanup the Stage is the first
/// land again.
#[test]
fn issue1574_an_animation_keeps_its_duration_if_the_stage_changes_in_response() {
    issue1574_cases(|actor, reloaded| {
        for (first, cost, second, stays) in [
            ("Mishra's Factory", 1, "Soulstone Sanctuary", false),
            ("Soulstone Sanctuary", 4, "Mishra's Factory", true),
        ] {
            let mut state = issue1574_main_phase(actor);
            let land = put(&mut state, actor, first, Zone::Battlefield);
            let other = put(&mut state, actor, second, Zone::Battlefield);
            let stage = put(&mut state, actor, "Thespian's Stage", Zone::Battlefield);
            issue1574_stage_copy(&mut state, actor, stage, land);
            state.objects.get_mut(stage).tapped = false;
            pool(&mut state, actor, &[], cost);
            activate(&mut state, stage, 0, &[]);
            on_the_stack(&mut state);
            issue1574_stage_copy(&mut state, actor, stage, other);
            issue1574_checkpoint(&mut state, reloaded);
            settled(&mut state);
            assert!(engine::object_has_type(&state, stage, CardType::Creature));
            state.objects.get_mut(stage).tapped = false;
            issue1574_stage_copy(&mut state, actor, stage, land);

            issue1574_next_main(&mut state, actor.opponent(), reloaded);
            assert_eq!(engine::effective_name(&state, stage), first);
            assert_eq!(
                engine::object_has_type(&state, stage, CardType::Creature),
                stays
            );
        }
    });
}

/// An older temporary animation doesn't end a newer permanent one. The second
/// cleanup is a known limit, as before #1574: the Stage shows the Factory
/// then, and the permanent animation ends.
#[test]
fn issue1574_a_permanent_animation_outlasts_an_older_temporary_one() {
    issue1574_cases(|actor, reloaded| {
        let opponent = actor.opponent();
        let mut state = issue1574_main_phase(actor);
        let factory = put(&mut state, actor, "Mishra's Factory", Zone::Battlefield);
        let sanctuary = put(&mut state, actor, "Soulstone Sanctuary", Zone::Battlefield);
        let stage = put(&mut state, actor, "Thespian's Stage", Zone::Battlefield);
        issue1574_stage_copy(&mut state, actor, stage, factory);
        issue1574_next_main(&mut state, opponent, reloaded);
        issue1574_next_main(&mut state, actor, reloaded);
        issue1574_animate_land(&mut state, actor, stage, 1);
        let temporary = state.objects.get(stage).v4.animation_timestamp;
        issue1574_stage_copy(&mut state, actor, stage, sanctuary);
        issue1574_animate_land(&mut state, actor, stage, 4);
        assert!(state.objects.get(stage).v4.animation_timestamp > temporary);
        issue1574_next_main(&mut state, opponent, reloaded);
        assert!(engine::object_has_type(&state, stage, CardType::Creature));
        assert_eq!(power_toughness(&state, stage), (3, 3));

        issue1574_next_main(&mut state, actor, reloaded);
        issue1574_stage_copy(&mut state, actor, stage, factory);
        issue1574_next_main(&mut state, opponent, reloaded);
        assert_eq!(state.objects.get(stage).v4.animation_timestamp, None);
    });
}

#[test]
fn issue1574_a_permanent_animation_outlasts_an_aegis_copy() {
    issue1574_cases(|actor, reloaded| {
        let opponent = actor.opponent();
        let mut state = issue1574_main_phase(actor);
        let land = put(&mut state, actor, "Soulstone Sanctuary", Zone::Battlefield);
        issue1574_animate_land(&mut state, actor, land, 4);
        let aegis = issue1574_aegis(&mut state, actor, land);
        issue1574_next_main(&mut state, opponent, reloaded);
        issue1574_disenchant(&mut state, opponent, aegis);
        assert_eq!(engine::effective_name(&state, land), "Soulstone Sanctuary");
        assert!(engine::object_has_type(&state, land, CardType::Creature));
        assert_eq!(power_toughness(&state, land), (3, 3));
    });
}

#[test]
fn issue1574_without_a_record_the_shown_card_decides_the_duration() {
    issue1574_cases(|actor, reloaded| {
        let mut state = issue1574_main_phase(actor);
        let factory = put(&mut state, actor, "Mishra's Factory", Zone::Battlefield);
        let sanctuary = put(&mut state, actor, "Soulstone Sanctuary", Zone::Battlefield);
        issue1574_animate_land(&mut state, actor, factory, 1);
        issue1574_animate_land(&mut state, actor, sanctuary, 4);
        issue1574_forget_animation_records(&mut state);
        assert_eq!(power_toughness(&state, factory), (2, 2));
        issue1574_next_main(&mut state, actor.opponent(), reloaded);
        issue1574_assert_not_a_creature(&state, factory, "Mishra's Factory");
        assert_eq!(power_toughness(&state, sanctuary), (3, 3));
    });
}

#[test]
fn issue1574_without_a_record_the_armor_gets_no_bonus_after_a_removal() {
    issue1574_cases(|actor, reloaded| {
        let (mut state, armor) = issue1574_board(actor);
        issue1574_cast_dress_down(&mut state, actor);
        issue1574_activate(&mut state, actor, armor);
        settled(&mut state);
        issue1574_assert_flier(&state, armor, 3);
        issue1574_forget_animation_records(&mut state);
        issue1574_checkpoint(&mut state, reloaded);
        // Only the timestamp is left, and it can't prove whose it is.
        assert_eq!(power_toughness(&state, armor), (0, 0));
    });
}

// #1574: games saved before the fix, in the middle of a decision that depends
// on the Armor's size.

/// Saves the game with another value in the last record of an animation, and
/// loads it.
fn issue1574_reload_with_record(state: &mut GameState, field: &str, value: serde_json::Value) {
    let mut save = serde_json::to_value(&*state).unwrap();
    let record = save["engine"]["event_history"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .rev()
        .find_map(|event| {
            event
                .get_mut("CopyEntryProvenanceV1")?
                .get_mut("journal")?
                .get_mut("LandAnimated")
        })
        .expect("the animation was recorded");
    record[field] = value;
    *state = serde_json::from_value(save).unwrap();
}

/// While the record names another card, the Armor has the size that it had
/// before #1574. Played like that and saved with its own name again, the game
/// is the one that a build from before #1574 saves.
fn issue1574_reload_with_recorded_card(state: &mut GameState, name: &str) {
    issue1574_reload_with_record(state, "card_def", id(name).into());
}

/// The animated Armor has its new size, or with `older` the 1/1 from
/// Warleader's Call alone.
fn issue1574_set_age(state: &mut GameState, armor: ObjectId, size: i32, older: bool) {
    assert_eq!(power_toughness(state, armor), (size, size));
    if older {
        issue1574_reload_with_recorded_card(state, "Mishra's Factory");
        assert_eq!(power_toughness(state, armor), (1, 1));
    }
}

/// Passes once if the other player has priority.
fn issue1574_priority(state: &mut GameState, player: PlayerId) {
    assert!(matches!(next(state), Decision::CastSpellOrPass { .. }));
    if state.priority_player != player {
        act(state, Action::Pass);
        assert!(matches!(next(state), Decision::CastSpellOrPass { .. }));
    }
    assert_eq!(state.priority_player, player);
}

/// The loaded game stops before `answer` counts. The error names `source` or
/// nothing.
fn issue1574_assert_stops(state: &mut GameState, source: ObjectId, answer: Action) {
    assert!(engine::step(&mut state.clone(), answer.clone()).is_err());
    match engine::advance_until_decision(state) {
        Decision::Halted {
            mechanic: engine::UnsupportedMechanic::InvalidEffectContinuation,
            source: named,
        } => assert!([ObjectId(0), source].contains(&named), "{named:?}"),
        other => panic!("expected a stop, got {other:?}"),
    }
    assert!(engine::step(state, answer).is_err());
}

/// Before #1574, a copy effect could hide the Armor's animation at cleanup,
/// and its timestamp stayed. A save from after that cleanup still has it, from
/// the next turn or from the priority in the cleanup step itself.
///
/// While its record says "permanent", an animation outlasts the cleanup as it
/// did then.
#[test]
fn issue1574_an_ended_animation_in_an_older_save_gives_no_bonus() {
    for actor in [P0, P1] {
        for in_cleanup in [false, true] {
            let opponent = actor.opponent();
            let mut state = issue1574_main_phase(actor);
            put(&mut state, actor, "Warleader's Call", Zone::Battlefield);
            let armor = put(&mut state, actor, "Iron Man Armor", Zone::Battlefield);
            // Rancor falls off the Factory at cleanup, and its trigger gives
            // the players priority there.
            let factory = put(&mut state, actor, "Mishra's Factory", Zone::Battlefield);
            issue1574_animate_land(&mut state, actor, factory, 1);
            let rancor = put(&mut state, actor, "Rancor", Zone::Hand);
            pool(&mut state, actor, &[ManaColor::G], 0);
            cast(&mut state, rancor, &[Target::Object(factory)]);
            settled(&mut state);
            issue1574_activate(&mut state, actor, armor);
            issue1574_activate(&mut state, actor, armor);
            issue1574_tidebinder(&mut state, actor);
            settled(&mut state);
            let aegis = issue1574_aegis(&mut state, actor, armor);
            issue1574_reload_with_record(&mut state, "until_end_of_turn", false.into());

            if in_cleanup {
                pass_until(&mut state, |state| {
                    state.step == Step::Cleanup || state.active_player != actor
                });
                assert_eq!((state.step, state.active_player), (Step::Cleanup, actor));
                assert_eq!(zone(&state, rancor), Zone::Graveyard);
            } else {
                issue1574_to_main(&mut state, opponent);
            }
            assert!(state.objects.get(armor).v4.animation_timestamp.is_some());
            issue1574_reload_with_record(&mut state, "until_end_of_turn", true.into());

            if in_cleanup {
                issue1574_disenchant(&mut state, actor, aegis);
            } else {
                let glyph = put(&mut state, opponent, "Zoetic Glyph", Zone::Hand);
                pool(&mut state, opponent, &[ManaColor::U], 2);
                cast(&mut state, glyph, &[Target::Object(armor)]);
                settled(&mut state);
                issue1574_disenchant(&mut state, opponent, aegis);
            }
            assert_eq!(engine::effective_name(&state, armor), "Iron Man Armor");
            // The Call's +1/+1, and the Glyph's 5/4 on the next turn.
            let size = if in_cleanup { (1, 1) } else { (6, 5) };
            assert_eq!(power_toughness(&state, armor), size);
        }
    }
}

/// The opponent's Extract a Confession, with evidence collected, waits for
/// `actor` to sacrifice a creature with the greatest power. In response to it
/// `actor` cast Dress Down and animated an Iron Man Armor, their only
/// artifact. They also have Warleader's Call and two creatures named
/// `creature`. Returns the Armor, the two creatures, Extract a Confession and
/// the choices.
fn issue1574_extract(
    actor: PlayerId,
    creature: &str,
    older: bool,
) -> (GameState, ObjectId, [ObjectId; 2], ObjectId, Vec<Target>) {
    let opponent = actor.opponent();
    let mut state = issue1574_main_phase(opponent);
    put(&mut state, actor, "Warleader's Call", Zone::Battlefield);
    let creatures = [(); 2].map(|()| put(&mut state, actor, creature, Zone::Battlefield));
    let armor = put(&mut state, actor, "Iron Man Armor", Zone::Battlefield);
    let evidence = put(&mut state, opponent, "Fireblast", Zone::Graveyard);
    let extract = put(&mut state, opponent, "Extract a Confession", Zone::Hand);
    pool(&mut state, opponent, &[ManaColor::B], 1);
    cast(&mut state, extract, &[]);
    for _ in 0..10 {
        let action = match next(&mut state) {
            Decision::CastSpellOrPass { .. } => break,
            Decision::ChooseEffectOption { .. } => Action::ChooseEffectOption(1),
            other => first_answer(other),
        };
        act(&mut state, action);
    }
    assert_eq!(zone(&state, evidence), Zone::Exile);

    issue1574_priority(&mut state, actor);
    let dress = put(&mut state, actor, "Dress Down", Zone::Hand);
    pool(&mut state, actor, &[ManaColor::U], 1);
    cast(&mut state, dress, &[]);
    on_the_stack(&mut state);
    issue1574_resolve_top(&mut state);
    assert_eq!(zone(&state, dress), Zone::Battlefield);
    issue1574_priority(&mut state, actor);
    issue1574_activate(&mut state, actor, armor);
    issue1574_resolve_top(&mut state);
    issue1574_set_age(&mut state, armor, 2, older);
    match settle(&mut state) {
        Some(Decision::ChooseEffectTargets {
            player,
            legal_targets,
            ..
        }) => {
            assert_eq!(player, actor);
            (state, armor, creatures, extract, legal_targets)
        }
        other => panic!("expected a sacrifice, got {other:?}"),
    }
}

#[test]
fn issue1574_an_older_sacrifice_choice_stops_only_if_its_candidates_change() {
    for actor in [P0, P1] {
        // Both Mystics were the greatest with 2/2. Now the Armor is too.
        let (mut state, armor, mystics, extract, legal) =
            issue1574_extract(actor, "Elvish Mystic", true);
        assert_eq!(legal, mystics.map(Target::Object));
        issue1574_reload_with_recorded_card(&mut state, "Iron Man Armor");
        issue1574_assert_stops(&mut state, extract, Action::ChooseEffectTarget(legal[0]));
        for creature in [armor, mystics[0], mystics[1]] {
            assert_eq!(zone(&state, creature), Zone::Battlefield);
        }

        // A 7/6 is the greatest either way.
        let (mut state, armor, serpents, extract, legal) =
            issue1574_extract(actor, "Cryptic Serpent", true);
        assert_eq!(legal, serpents.map(Target::Object));
        issue1574_reload_with_recorded_card(&mut state, "Iron Man Armor");
        choose_target(&mut state, legal[1]);
        settled(&mut state);
        assert_eq!(zone(&state, serpents[0]), Zone::Battlefield);
        assert_eq!(zone(&state, serpents[1]), Zone::Graveyard);
        assert_eq!(zone(&state, armor), Zone::Battlefield);
        assert_eq!(zone(&state, extract), Zone::Graveyard);

        for reloaded in [false, true] {
            let (mut state, armor, mystics, _, legal) =
                issue1574_extract(actor, "Elvish Mystic", false);
            assert_eq!(legal.len(), 3);
            issue1574_checkpoint(&mut state, reloaded);
            choose_target(&mut state, Target::Object(armor));
            settled(&mut state);
            assert_eq!(zone(&state, armor), Zone::Graveyard);
            assert_eq!(zone(&state, mystics[0]), Zone::Battlefield);
        }
    }
}

/// `actor` attacks with an Elvish Mystic, and also with the Armor if
/// `together`. The opponent blocks the Mystic with two Llanowar Elves, and
/// `actor` divides its 2 damage. Warleader's Call and Dress Down are on the
/// battlefield. Returns the Armor, the Mystic and the Elves.
fn issue1574_damage_choice(
    actor: PlayerId,
    together: bool,
    older: bool,
) -> (GameState, ObjectId, ObjectId, [ObjectId; 2]) {
    let opponent = actor.opponent();
    let mut state = issue1574_main_phase(actor);
    mtg_kernel::combat_damage_v1::enable_foundations_combat_v1(&mut state).unwrap();
    put(&mut state, actor, "Warleader's Call", Zone::Battlefield);
    let mystic = put(&mut state, actor, "Elvish Mystic", Zone::Battlefield);
    let armor = put(&mut state, actor, "Iron Man Armor", Zone::Battlefield);
    let elves = [(); 2].map(|()| put(&mut state, opponent, "Llanowar Elves", Zone::Battlefield));
    issue1574_cast_dress_down(&mut state, actor);
    issue1574_activate(&mut state, actor, armor);
    settled(&mut state);
    issue1574_set_age(&mut state, armor, 2, older);
    pass_until(&mut state, |state| state.step == Step::DeclareAttackers);
    let mut attackers = vec![mystic];
    if together {
        attackers.push(armor);
    }
    act(&mut state, Action::DeclareAttackers(attackers));
    run_until(
        &mut state,
        |state| state.step == Step::CombatDamage,
        |_, decision| match decision {
            Decision::DeclareBlockers { .. } => Some(Action::DeclareBlockers(
                elves.map(|elf| (elf, mystic)).to_vec(),
            )),
            _ => None,
        },
    );
    (state, armor, mystic, elves)
}

/// Gives both damage of the Mystic to one of the Elves.
fn issue1574_divide_damage(state: &mut GameState, actor: PlayerId, mystic: ObjectId) {
    let victim = match next(state) {
        Decision::ChooseCombatDamageRange {
            player,
            source,
            recipient: Target::Object(victim),
            minimum: 0,
            maximum: 2,
            ..
        } => {
            assert_eq!((player, source), (actor, mystic));
            victim
        }
        other => panic!("expected a damage choice, got {other:?}"),
    };
    act(state, Action::ChooseCombatDamageRange { upper_half: true });
    assert!(matches!(next(state), Decision::CastSpellOrPass { .. }));
    assert_eq!(zone(state, victim), Zone::Graveyard);
}

#[test]
fn issue1574_an_older_damage_choice_stops_only_if_the_armor_deals_damage_too() {
    for actor in [P0, P1] {
        let opponent = actor.opponent();
        // The choice is the Mystic's, but it is one assignment for the whole
        // attack, and the Armor's damage in it was 1.
        let (mut state, armor, mystic, elves) = issue1574_damage_choice(actor, true, true);
        issue1574_reload_with_recorded_card(&mut state, "Iron Man Armor");
        let answer = Action::ChooseCombatDamageRange { upper_half: true };
        issue1574_assert_stops(&mut state, armor, answer);
        assert_eq!(life(&state, opponent), 20);
        for creature in [armor, mystic, elves[0], elves[1]] {
            assert_eq!(zone(&state, creature), Zone::Battlefield);
            assert_eq!(state.objects.get(creature).damage, 0);
        }

        // The Armor stayed at home.
        let (mut state, _, mystic, _) = issue1574_damage_choice(actor, false, true);
        issue1574_reload_with_recorded_card(&mut state, "Iron Man Armor");
        issue1574_divide_damage(&mut state, actor, mystic);
        assert_eq!(life(&state, opponent), 20);

        for reloaded in [false, true] {
            let (mut state, _, mystic, _) = issue1574_damage_choice(actor, true, false);
            issue1574_checkpoint(&mut state, reloaded);
            issue1574_divide_damage(&mut state, actor, mystic);
            assert_eq!(life(&state, opponent), 18);
        }
    }
}

/// `active` attacks with an Elvish Mystic with Rancor and divides its damage.
/// `actor` animated the Armor under Dress Down with Warleader's Call and three
/// artifacts, and Agony Warp gave it -3/-0. The Armor attacks too in its
/// controller's turn. Otherwise it blocks the Mystic if `armor_blocks`. If it
/// doesn't, a Llanowar Elves does. Returns the Armor and the Mystic.
fn issue1574_weakened_armor(
    active: PlayerId,
    actor: PlayerId,
    armor_blocks: bool,
    older: bool,
) -> (GameState, ObjectId, ObjectId) {
    let mut state = issue1574_main_phase(active);
    mtg_kernel::combat_damage_v1::enable_foundations_combat_v1(&mut state).unwrap();
    let mystic = put(&mut state, active, "Elvish Mystic", Zone::Battlefield);
    let angler = put(&mut state, active, "Gurmag Angler", Zone::Battlefield);
    let elves = put(
        &mut state,
        active.opponent(),
        "Llanowar Elves",
        Zone::Battlefield,
    );
    put(&mut state, actor, "Warleader's Call", Zone::Battlefield);
    let armor = put(&mut state, actor, "Iron Man Armor", Zone::Battlefield);
    put(&mut state, actor, "Sol Ring", Zone::Battlefield);
    put(&mut state, actor, "Liquimetal Coating", Zone::Battlefield);
    issue1574_priority(&mut state, actor);
    issue1574_cast_dress_down(&mut state, actor);
    let rancor = put(&mut state, active, "Rancor", Zone::Hand);
    pool(&mut state, active, &[ManaColor::G], 0);
    cast(&mut state, rancor, &[Target::Object(mystic)]);
    settled(&mut state);
    issue1574_priority(&mut state, actor);
    issue1574_activate(&mut state, actor, armor);
    settled(&mut state);
    issue1574_set_age(&mut state, armor, 4, older);
    let warp = put(&mut state, active, "Agony Warp", Zone::Hand);
    pool(&mut state, active, &[ManaColor::U, ManaColor::B], 0);
    cast(
        &mut state,
        warp,
        &[Target::Object(armor), Target::Object(angler)],
    );
    settled(&mut state);
    let size = if older { (-2, 1) } else { (1, 4) };
    assert_eq!(power_toughness(&state, armor), size);

    pass_until(&mut state, |state| state.step == Step::DeclareAttackers);
    let mut attackers = vec![mystic];
    if active == actor {
        attackers.push(armor);
    }
    act(&mut state, Action::DeclareAttackers(attackers));
    let blocker = if armor_blocks { armor } else { elves };
    run_until(
        &mut state,
        |state| state.step == Step::CombatDamage,
        |_, decision| match decision {
            Decision::DeclareBlockers { .. } => {
                Some(Action::DeclareBlockers(vec![(blocker, mystic)]))
            }
            _ => None,
        },
    );
    (state, armor, mystic)
}

/// Gives the blocker as little of the Mystic's damage as possible.
fn issue1574_trample_over(state: &mut GameState, mystic: ObjectId) {
    let mut choices = 0;
    while let Decision::ChooseCombatDamageRange { source, .. } = next(state) {
        assert_eq!(source, mystic);
        act(state, Action::ChooseCombatDamageRange { upper_half: false });
        choices += 1;
    }
    assert!(choices > 0, "there was a damage choice");
    assert!(matches!(next(state), Decision::CastSpellOrPass { .. }));
}

/// An Armor with -2 power deals no damage, so an older assignment leaves it
/// out. With its bonus it has 1 power.
#[test]
fn issue1574_an_older_damage_choice_stops_if_it_left_out_the_armor() {
    for actor in [P0, P1] {
        let opponent = actor.opponent();
        // As a blocker the Armor also needs more damage now. As an unblocked
        // attacker it is only missing.
        for (active, armor_blocks) in [(opponent, true), (actor, false)] {
            let (mut state, armor, mystic) =
                issue1574_weakened_armor(active, actor, armor_blocks, true);
            assert!(matches!(
                next(&mut state),
                Decision::ChooseCombatDamageRange { source, minimum: 1, .. } if source == mystic
            ));
            issue1574_reload_with_recorded_card(&mut state, "Iron Man Armor");
            assert_eq!(power_toughness(&state, armor), (1, 4));
            let answer = Action::ChooseCombatDamageRange { upper_half: false };
            issue1574_assert_stops(&mut state, armor, answer);
            assert_eq!(life(&state, active.opponent()), 20);
            for creature in [armor, mystic] {
                assert_eq!(zone(&state, creature), Zone::Battlefield);
                assert_eq!(state.objects.get(creature).damage, 0);
            }
        }

        // The Armor isn't in this combat. The Elves are a 2/2, and 1 damage
        // tramples over them.
        let (mut state, armor, mystic) = issue1574_weakened_armor(opponent, actor, false, true);
        issue1574_reload_with_recorded_card(&mut state, "Iron Man Armor");
        assert_eq!(power_toughness(&state, armor), (1, 4));
        issue1574_trample_over(&mut state, mystic);
        assert_eq!(life(&state, actor), 19);

        for reloaded in [false, true] {
            // All 3 damage has to go to the Armor, so there is no choice.
            let (mut state, armor, mystic) = issue1574_weakened_armor(opponent, actor, true, false);
            issue1574_checkpoint(&mut state, reloaded);
            assert_eq!(life(&state, actor), 20);
            assert_eq!(state.objects.get(armor).damage, 3);
            assert_eq!(zone(&state, armor), Zone::Battlefield);
            assert_eq!(zone(&state, mystic), Zone::Graveyard);

            // 1 of the Mystic's 4 damage goes to the Elves, and the Armor
            // deals 1.
            let (mut state, _, mystic) = issue1574_weakened_armor(actor, actor, false, false);
            issue1574_checkpoint(&mut state, reloaded);
            issue1574_trample_over(&mut state, mystic);
            assert_eq!(life(&state, opponent), 16);
        }
    }
}

/// Without trample, the amount that is lethal to a blocker limits no choice.
/// So an older save goes on if only the Armor's toughness has changed.
#[test]
fn issue1574_an_older_damage_choice_without_trample_ignores_the_armors_toughness() {
    for actor in [P0, P1] {
        let active = actor.opponent();
        for (older, upper_half) in [(true, true), (true, false), (false, true), (false, false)] {
            let mut state = issue1574_main_phase(active);
            mtg_kernel::combat_damage_v1::enable_foundations_combat_v1(&mut state).unwrap();
            let mystic = put(&mut state, active, "Elvish Mystic", Zone::Battlefield);
            let angler = put(&mut state, active, "Gurmag Angler", Zone::Battlefield);
            for _ in 0..2 {
                put(&mut state, actor, "Warleader's Call", Zone::Battlefield);
            }
            let armor = put(&mut state, actor, "Iron Man Armor", Zone::Battlefield);
            let elves = put(&mut state, actor, "Llanowar Elves", Zone::Battlefield);
            issue1574_priority(&mut state, actor);
            issue1574_cast_dress_down(&mut state, actor);
            issue1574_priority(&mut state, actor);
            issue1574_activate(&mut state, actor, armor);
            settled(&mut state);
            if older {
                issue1574_reload_with_recorded_card(&mut state, "Mishra's Factory");
            }
            let warp = put(&mut state, active, "Agony Warp", Zone::Hand);
            pool(&mut state, active, &[ManaColor::U, ManaColor::B], 0);
            cast(
                &mut state,
                warp,
                &[Target::Object(armor), Target::Object(angler)],
            );
            settled(&mut state);
            let size = if older { (-1, 2) } else { (0, 3) };
            assert_eq!(power_toughness(&state, armor), size);

            pass_until(&mut state, |state| state.step == Step::DeclareAttackers);
            act(&mut state, Action::DeclareAttackers(vec![mystic]));
            run_until(
                &mut state,
                |state| state.step == Step::CombatDamage,
                |_, decision| match decision {
                    Decision::DeclareBlockers { .. } => Some(Action::DeclareBlockers(vec![
                        (armor, mystic),
                        (elves, mystic),
                    ])),
                    _ => None,
                },
            );
            if older {
                issue1574_reload_with_recorded_card(&mut state, "Iron Man Armor");
            } else {
                issue1574_checkpoint(&mut state, true);
            }
            assert_eq!(power_toughness(&state, armor), (0, 3));
            let first = match next(&mut state) {
                Decision::ChooseCombatDamageRange {
                    source,
                    recipient: Target::Object(first),
                    minimum: 0,
                    maximum: 1,
                    ..
                } if source == mystic => first,
                other => panic!("expected the Mystic's damage choice, got {other:?}"),
            };
            act(&mut state, Action::ChooseCombatDamageRange { upper_half });
            assert!(matches!(next(&mut state), Decision::CastSpellOrPass { .. }));
            for blocker in [armor, elves] {
                let damage = u32::from((blocker == first) == upper_half);
                assert_eq!(state.objects.get(blocker).damage, damage);
                assert_eq!(zone(&state, blocker), Zone::Battlefield);
            }
            assert_eq!(zone(&state, mystic), Zone::Graveyard);
            assert_eq!(life(&state, actor), 20);
        }
    }
}

/// In `active`'s turn, `actor`'s opponent has priority. The only creature is
/// `actor`'s Armor, animated under Dress Down with Warleader's Call, and with
/// a second artifact if `opal`. Returns the Armor.
fn issue1574_only_the_armor(
    actor: PlayerId,
    active: PlayerId,
    opal: bool,
    older: bool,
) -> (GameState, ObjectId) {
    let mut state = issue1574_main_phase(active);
    put(&mut state, actor, "Warleader's Call", Zone::Battlefield);
    let armor = put(&mut state, actor, "Iron Man Armor", Zone::Battlefield);
    if opal {
        put(&mut state, actor, "Mox Opal", Zone::Battlefield);
    }
    issue1574_priority(&mut state, actor);
    issue1574_cast_dress_down(&mut state, actor);
    issue1574_priority(&mut state, actor);
    issue1574_activate(&mut state, actor, armor);
    settled(&mut state);
    issue1574_set_age(&mut state, armor, if opal { 3 } else { 2 }, older);
    issue1574_priority(&mut state, actor.opponent());
    (state, armor)
}

/// `actor`'s opponent chooses the target of Cut Down. Returns the Armor and
/// Cut Down.
fn issue1574_cut_down(
    actor: PlayerId,
    active: PlayerId,
    opal: bool,
    older: bool,
) -> (GameState, ObjectId, ObjectId) {
    let caster = actor.opponent();
    let (mut state, armor) = issue1574_only_the_armor(actor, active, opal, older);
    let cut = put(&mut state, caster, "Cut Down", Zone::Hand);
    pool(&mut state, caster, &[ManaColor::B], 0);
    cast(&mut state, cut, &[]);
    match next(&mut state) {
        Decision::ChooseTargets { legal_targets, .. } => {
            assert_eq!(legal_targets, vec![Target::Object(armor)])
        }
        other => panic!("expected Cut Down's target, got {other:?}"),
    }
    (state, armor, cut)
}

/// The game takes back a spell that can't be cast any more, as before #1574.
#[test]
fn issue1574_an_older_cut_down_is_taken_back_only_if_the_armor_is_too_big_now() {
    for actor in [P0, P1] {
        for active in [P0, P1] {
            let caster = actor.opponent();
            // The Armor was a 1/1 and is a 3/3 now, too big for Cut Down.
            let (mut state, armor, cut) = issue1574_cut_down(actor, active, true, true);
            issue1574_reload_with_recorded_card(&mut state, "Iron Man Armor");
            assert_eq!(power_toughness(&state, armor), (3, 3));
            let answer = Action::ChooseTarget(Target::Object(armor));
            assert!(engine::step(&mut state.clone(), answer).is_err());
            assert!(matches!(next(&mut state), Decision::CastSpellOrPass { .. }));
            assert_eq!(state.priority_player, active);
            assert!(state.stack.is_empty() && state.engine.pending_cast.is_none());
            assert_eq!(zone(&state, cut), Zone::Hand);
            assert_eq!(mana(&state, caster, ManaColor::B), 1, "nothing was paid");
            issue1574_priority(&mut state, caster);
            assert!(!castable(&mut state, cut));

            // As a 2/2 it stays a legal target, in older and in new saves.
            for older in [false, true] {
                let (mut state, armor, cut) = issue1574_cut_down(actor, active, false, older);
                if older {
                    issue1574_reload_with_recorded_card(&mut state, "Iron Man Armor");
                } else {
                    issue1574_checkpoint(&mut state, true);
                }
                choose_target(&mut state, Target::Object(armor));
                settled(&mut state);
                assert_eq!(zone(&state, armor), Zone::Graveyard);
                assert_eq!(zone(&state, cut), Zone::Graveyard);
            }
        }
    }
}

/// An activated ability whose only target is too big now stops the game before
/// its costs are paid, as before #1574. The abilities of Escape Tunnel and
/// Legacy's Allure use the same check.
#[test]
fn issue1574_an_older_escape_tunnel_stops_only_if_the_armor_is_too_big_now() {
    for actor in [P0, P1] {
        for active in [P0, P1] {
            for (opal, older) in [(true, true), (false, true), (false, false)] {
                let (mut state, armor) = issue1574_only_the_armor(actor, active, opal, older);
                let tunnel = put(
                    &mut state,
                    actor.opponent(),
                    "Escape Tunnel",
                    Zone::Battlefield,
                );
                activate(&mut state, tunnel, 1, &[]);
                match next(&mut state) {
                    Decision::ChooseTargets { legal_targets, .. } => {
                        assert_eq!(legal_targets, vec![Target::Object(armor)])
                    }
                    other => panic!("expected Escape Tunnel's target, got {other:?}"),
                }
                if older {
                    issue1574_reload_with_recorded_card(&mut state, "Iron Man Armor");
                } else {
                    issue1574_checkpoint(&mut state, true);
                }
                if opal {
                    // The Armor was a 1/1 and is a 3/3 now.
                    assert_eq!(power_toughness(&state, armor), (3, 3));
                    let answer = Action::ChooseTarget(Target::Object(armor));
                    issue1574_assert_stops(&mut state, tunnel, answer);
                    assert!(state.stack.is_empty());
                    assert_eq!(zone(&state, tunnel), Zone::Battlefield);
                    assert!(!state.objects.get(tunnel).tapped, "nothing was paid");
                } else {
                    // As a 2/2 it stays a legal target.
                    assert_eq!(power_toughness(&state, armor), (2, 2));
                    choose_target(&mut state, Target::Object(armor));
                    settled(&mut state);
                    assert_eq!(zone(&state, tunnel), Zone::Graveyard);
                }
            }
        }
    }
}

// ---- Astrologian's Planisphere -------------------------------------------------------

/// A Planisphere equipped to a Llanowar Elves.
fn planisphere_game() -> (GameState, ObjectId, ObjectId) {
    let mut state = plains();
    let planisphere = put(
        &mut state,
        P0,
        "Astrologian's Planisphere",
        Zone::Battlefield,
    );
    let elves = put(&mut state, P0, "Llanowar Elves", Zone::Battlefield);
    assert!(
        !activatable(&mut state, planisphere, 0),
        "equip costs {{2}}"
    );
    pool(&mut state, P0, &[], 2);
    equip_to(&mut state, planisphere, 0, elves);
    assert_eq!(mana(&state, P0, ManaColor::C), 0);
    (state, planisphere, elves)
}

#[test]
fn planisphere_costs_two_and_makes_the_equipped_creature_a_wizard() {
    let mut state = plains();
    let planisphere = put(&mut state, P0, "Astrologian's Planisphere", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::U], 1);
    cast(&mut state, planisphere, &[]);
    settled(&mut state);
    assert_eq!(zone(&state, planisphere), Zone::Battlefield);
    assert_eq!(mana(&state, P0, ManaColor::U), 0);
    let elves = put(&mut state, P0, "Llanowar Elves", Zone::Battlefield);
    let other = put(&mut state, P0, "Llanowar Elves", Zone::Battlefield);
    pool(&mut state, P0, &[], 2);
    equip_to(&mut state, planisphere, 0, elves);
    assert!(engine::has_effective_subtype(
        &state,
        elves,
        Subtype::Wizard
    ));
    assert!(engine::has_effective_subtype(&state, elves, Subtype::Elf));
    assert!(!engine::has_effective_subtype(
        &state,
        other,
        Subtype::Wizard
    ));
    assert_eq!(power_toughness(&state, elves), (1, 1));
}

#[test]
fn planisphere_job_select_makes_a_hero_and_attaches_to_it() {
    // "Job select (When this Equipment enters, create a 1/1 colorless Hero
    // creature token, then attach this to it.)" onto an empty battlefield.
    let mut state = plains();
    let planisphere = put(&mut state, P0, "Astrologian's Planisphere", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::U], 1);
    cast(&mut state, planisphere, &[]);
    settled(&mut state);
    assert_eq!(zone(&state, planisphere), Zone::Battlefield);
    let heroes = named(&state, P0, "Hero Token");
    assert_eq!(heroes.len(), 1, "one Hero token");
    let hero = heroes[0];
    assert!(state.objects.get(hero).v4.is_token);
    assert_eq!(attached_to(&state, planisphere), Some(hero));
    assert_eq!(power_toughness(&state, hero), (1, 1));
    assert!(def("Hero Token").colors.is_empty(), "colorless");
    assert!(engine::has_effective_subtype(&state, hero, Subtype::Hero));
    assert!(
        engine::has_effective_subtype(&state, hero, Subtype::Wizard),
        "the equipped Hero is a Wizard"
    );

    // The granted trigger works on the Hero.
    let bolt = put(&mut state, P0, "Lightning Bolt", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::R], 0);
    cast(&mut state, bolt, &[Target::Player(P1)]);
    settled(&mut state);
    assert_eq!(life(&state, P1), 17);
    assert_eq!(plus_one_counters(&state, hero), 1);
    assert_eq!(power_toughness(&state, hero), (2, 2));
}

#[test]
fn planisphere_puts_a_counter_on_its_creature_when_you_cast_a_noncreature_spell() {
    let (mut state, _planisphere, elves) = planisphere_game();
    let bolt = put(&mut state, P0, "Lightning Bolt", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::R], 0);
    cast(&mut state, bolt, &[Target::Player(P1)]);
    settled(&mut state);
    assert_eq!(life(&state, P1), 17);
    assert_eq!(plus_one_counters(&state, elves), 1);
    assert_eq!(power_toughness(&state, elves), (2, 2));
    // Each noncreature spell does it again.
    let second = put(&mut state, P0, "Lightning Bolt", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::R], 0);
    cast(&mut state, second, &[Target::Player(P1)]);
    settled(&mut state);
    assert_eq!(plus_one_counters(&state, elves), 2);
}

#[test]
fn planisphere_ignores_creature_spells_and_the_opponents_spells() {
    let (mut state, _planisphere, elves) = planisphere_game();
    let mystic = put(&mut state, P0, "Elvish Mystic", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::G], 0);
    cast(&mut state, mystic, &[]);
    settled(&mut state);
    assert_eq!(plus_one_counters(&state, elves), 0, "a creature spell");
    opponent_bolts(&mut state, Target::Player(P0));
    settled(&mut state);
    assert_eq!(life(&state, P0), 17);
    assert_eq!(plus_one_counters(&state, elves), 0, "the opponent's spell");
}

#[test]
fn planisphere_counts_only_the_creature_it_equips() {
    let (mut state, planisphere, elves) = planisphere_game();
    let other = put(&mut state, P0, "Llanowar Elves", Zone::Battlefield);
    pool(&mut state, P0, &[], 2);
    equip_to(&mut state, planisphere, 0, other);
    let bolt = put(&mut state, P0, "Lightning Bolt", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::R], 0);
    cast(&mut state, bolt, &[Target::Player(P1)]);
    settled(&mut state);
    assert_eq!(plus_one_counters(&state, elves), 0, "no longer equipped");
    assert_eq!(plus_one_counters(&state, other), 1);
    assert!(!engine::has_effective_subtype(
        &state,
        elves,
        Subtype::Wizard
    ));
}

#[test]
fn planisphere_does_nothing_unattached() {
    let mut state = plains();
    put(
        &mut state,
        P0,
        "Astrologian's Planisphere",
        Zone::Battlefield,
    );
    let elves = put(&mut state, P0, "Llanowar Elves", Zone::Battlefield);
    let bolt = put(&mut state, P0, "Lightning Bolt", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::R], 0);
    cast(&mut state, bolt, &[Target::Player(P1)]);
    settled(&mut state);
    assert_eq!(plus_one_counters(&state, elves), 0);
}

#[test]
fn planisphere_puts_a_counter_when_you_draw_your_third_card_each_turn() {
    let (mut state, _planisphere, elves) = planisphere_game();
    let stones: Vec<ObjectId> = (0..4)
        .map(|_| put(&mut state, P0, "Mind Stone", Zone::Battlefield))
        .collect();
    for (index, &stone) in stones.iter().enumerate() {
        pool(&mut state, P0, &[], 1);
        activate(&mut state, stone, 0, &[]);
        settled(&mut state);
        assert_eq!(hand_len(&state, P0), index + 1);
        let expected = i32::from(index >= 2);
        assert_eq!(
            plus_one_counters(&state, elves),
            expected,
            "after draw {}",
            index + 1
        );
    }
}

#[test]
fn planisphere_triggers_for_both_halves_of_one_ancestral_recall() {
    // Casting it is a noncreature spell; the third of its three draws is the
    // third card of the turn.
    let (mut state, _planisphere, elves) = planisphere_game();
    let recall = put(&mut state, P0, "Ancestral Recall", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::U], 0);
    cast(&mut state, recall, &[Target::Player(P0)]);
    settled(&mut state);
    assert_eq!(hand_len(&state, P0), 3);
    assert_eq!(plus_one_counters(&state, elves), 2);
    assert_eq!(power_toughness(&state, elves), (3, 3));
}

// ---- Smuggler's Copter ---------------------------------------------------------------

#[test]
fn smugglers_copter_costs_two_and_crews_for_one_into_a_three_three_flier() {
    let mut state = plains();
    let copter = put(&mut state, P0, "Smuggler's Copter", Zone::Hand);
    pool(&mut state, P0, &[], 2);
    cast(&mut state, copter, &[]);
    settled(&mut state);
    assert_eq!(zone(&state, copter), Zone::Battlefield);
    assert_eq!(mana(&state, P0, ManaColor::C), 0);
    assert!(!engine::object_has_type(&state, copter, CardType::Creature));
    assert!(!activatable(&mut state, copter, 0), "nobody to crew");
    let wall = put(&mut state, P0, "Wall of Roots", Zone::Battlefield);
    assert!(!activatable(&mut state, copter, 0), "power 0 is not enough");
    let elves = put(&mut state, P0, "Llanowar Elves", Zone::Battlefield);
    state.objects.get_mut(elves).summoning_sick = true;
    assert!(
        activatable(&mut state, copter, 0),
        "a summoning-sick creature crews"
    );
    crew(&mut state, copter, 0, &[elves]);
    assert!(is_tapped(&state, elves));
    assert!(!is_tapped(&state, wall));
    assert!(engine::object_has_type(&state, copter, CardType::Creature));
    assert!(engine::object_has_type(&state, copter, CardType::Artifact));
    assert_eq!(power_toughness(&state, copter), (3, 3));
    assert!(keyword(&state, copter, Keywords::FLYING));
}

/// A Copter crewed by a Llanowar Elves, with a land in hand and cards to draw.
fn copter_game() -> (GameState, ObjectId, ObjectId) {
    let mut state = plains();
    let copter = put(&mut state, P0, "Smuggler's Copter", Zone::Battlefield);
    let elves = put(&mut state, P0, "Llanowar Elves", Zone::Battlefield);
    put(&mut state, P0, "Plains", Zone::Hand);
    crew(&mut state, copter, 0, &[elves]);
    (state, copter, elves)
}

#[test]
fn smugglers_copter_losing_crew_returns_rancor_and_repeats_cleanup() {
    for controller in [P0, P1] {
        let mut state = plains();
        let copter = put(
            &mut state,
            controller,
            "Smuggler's Copter",
            Zone::Battlefield,
        );
        let first = put(&mut state, controller, "Llanowar Elves", Zone::Battlefield);
        let second = put(&mut state, controller, "Llanowar Elves", Zone::Battlefield);
        if controller == P1 {
            act(&mut state, Action::Pass);
        }
        crew(&mut state, copter, 0, &[first]);
        assert!(is_tapped(&state, first));
        assert!(engine::object_has_type(&state, copter, CardType::Creature));

        for _ in 0..7 {
            put(&mut state, P0, "Plains", Zone::Hand);
        }
        let rancor = put(&mut state, P0, "Rancor", Zone::Hand);
        pool(&mut state, P0, &[ManaColor::G], 0);
        cast(&mut state, rancor, &[Target::Object(copter)]);
        settled(&mut state);
        assert!(state.objects.get(copter).attachments.contains(&rancor));
        assert_eq!(hand_len(&state, P0), 7);

        pass_until(&mut state, |s| {
            s.step == Step::Cleanup || s.active_player == P1
        });
        assert_eq!((state.step, state.active_player), (Step::Cleanup, P0));
        assert_eq!(state.priority_player, P0);
        assert!(!engine::object_has_type(&state, copter, CardType::Creature));
        assert!(engine::object_has_type(&state, copter, CardType::Artifact));
        assert_eq!(zone(&state, rancor), Zone::Graveyard);
        assert_eq!(state.stack.len(), 1);
        assert_eq!(state.stack[0].source, rancor);
        settled(&mut state);
        assert_eq!((state.step, state.active_player), (Step::Cleanup, P0));
        assert_eq!(zone(&state, rancor), Zone::Hand);
        assert_eq!(hand_len(&state, P0), 8);

        // A new Crew effect lasts through the next hand-size discard.
        if controller == P1 {
            act(&mut state, Action::Pass);
        }
        crew(&mut state, copter, 0, &[second]);
        assert!(is_tapped(&state, second));
        pass_until(&mut state, |s| {
            s.engine.pending_discard.is_some() || s.active_player == P1
        });
        assert_eq!((state.step, state.active_player), (Step::Cleanup, P0));
        assert!(matches!(
            next(&mut state),
            Decision::Discard { player: P0, count: 1, choices } if choices.contains(&rancor)
        ));
        assert!(engine::object_has_type(&state, copter, CardType::Creature));
        act(&mut state, Action::Discard(vec![rancor]));
        priority(&mut state);
        assert_eq!(state.active_player, P1);
        assert_eq!(zone(&state, rancor), Zone::Graveyard);
        assert!(!engine::object_has_type(&state, copter, CardType::Creature));
    }
}

#[test]
fn smugglers_copter_without_an_aura_only_stages_cleanup_for_the_crewed_incarnation() {
    for blink in [false, true] {
        let (mut state, copter, _) = copter_game();
        assert!(engine::object_has_type(&state, copter, CardType::Creature));
        if blink {
            let original = state.objects.get(copter).zone_change_count;
            let ephemerate = put(&mut state, P0, "Ephemerate", Zone::Hand);
            pool(&mut state, P0, &[ManaColor::W], 0);
            cast(&mut state, ephemerate, &[Target::Object(copter)]);
            settled(&mut state);
            assert_eq!(zone(&state, copter), Zone::Battlefield);
            assert_ne!(state.objects.get(copter).zone_change_count, original);
            assert!(!engine::object_has_type(&state, copter, CardType::Creature));
        }
        pass_until(&mut state, |s| {
            s.step == Step::Cleanup || s.active_player == P1
        });
        assert_eq!(state.active_player, P1);
        assert!(!engine::object_has_type(&state, copter, CardType::Creature));
        let staged =
            state.engine.event_history.iter().any(|record| {
                matches!(record, event::CommittedEvent::OrdinaryCleanupStageV1 { .. })
            });
        assert_eq!(staged, !blink);
    }
}

#[test]
fn smugglers_copter_may_loot_when_it_attacks() {
    let (mut state, copter, _elves) = copter_game();
    attack_with(&mut state, vec![copter], |_, decision| match decision {
        Decision::ChooseEffectOption { .. } => Some(Action::ChooseEffectOption(1)),
        _ => None,
    });
    assert_eq!(life(&state, P1), 17);
    assert_eq!(library_len(&state, P0), 19, "it drew");
    assert_eq!(hand_len(&state, P0), 1, "and discarded");
    assert_eq!(state.players[0].graveyard.len(), 1);
}

#[test]
fn smugglers_copter_nested_loot_completes_after_each_miracle_card() {
    for miracle_name in [
        "Terminus",
        "Metamorphosis Fanatic",
        "Triumph of Saint Katherine",
    ] {
        let (mut state, copter, _elves) = copter_game();
        let miracle = put(&mut state, P0, miracle_name, Zone::Library);
        attack_with(&mut state, vec![copter], |_, decision| match decision {
            Decision::ChooseEffectOption { source, .. } if *source == copter => {
                Some(Action::ChooseEffectOption(1))
            }
            Decision::ChooseEffectOption { source, .. } if *source == miracle => {
                Some(Action::ChooseEffectOption(0))
            }
            _ => None,
        });
        assert!(hand_contains(&state, P0, miracle));
        assert_eq!(library_len(&state, P0), 20, "the nested loot drew");
        assert_eq!(state.players[0].graveyard.len(), 1, "and discarded");
        assert!(state.engine.pending_effect.is_none());
        assert!(state.engine.halted.is_none());
    }
}

/// The hand `player` holds now, bound as a resolution discard binds it.
fn bound_hand(state: &GameState, player: PlayerId) -> Vec<mtg_kernel::effect::EffectObjectBinding> {
    state.players[player.index()]
        .hand
        .iter()
        .map(|&object| mtg_kernel::effect::EffectObjectBinding {
            object,
            expected_zone: Zone::Hand,
            expected_zone_change_count: state.objects.get(object).zone_change_count,
        })
        .collect()
}

#[test]
fn smugglers_copter_refuses_a_restored_loot_discard_its_resolution_never_reached() {
    // The loot's terminal discard waits inside the resolution only after its
    // option was chosen and its card drawn. A restored snapshot that stages
    // that discard while Copter's choice is still open (no option chosen,
    // no card drawn), with captures deferred, is refused.
    let (mut state, copter, _elves) = copter_game();
    let miracle = put(&mut state, P0, "Metamorphosis Fanatic", Zone::Library);
    let mut choosing = None;
    let mut discarding = None;
    attack_with(&mut state, vec![copter], |state, decision| match decision {
        Decision::ChooseEffectOption { source, .. } if *source == copter => {
            choosing.get_or_insert_with(|| state.clone());
            Some(Action::ChooseEffectOption(1))
        }
        Decision::ChooseEffectOption { source, .. } if *source == miracle => {
            Some(Action::ChooseEffectOption(0))
        }
        Decision::Discard { .. } => {
            discarding.get_or_insert_with(|| state.clone());
            None
        }
        _ => None,
    });
    let choosing = choosing.expect("Copter offers its loot inside its resolution");
    let discarding = discarding.expect("the loot's discard waits inside its resolution");
    let reached = discarding.engine.pending_discard.clone().unwrap();
    assert!(matches!(
        engine::advance_until_decision(&mut discarding.clone()),
        Decision::Discard { .. }
    ));
    let engine::DiscardResume::FinishEffectContinuation {
        stack_item_id,
        path,
        ..
    } = reached.resume.clone()
    else {
        panic!("the loot's discard resumes its resolution");
    };
    let mut forged = choosing.clone();
    let mut continuation = forged
        .engine
        .pending_effect
        .clone()
        .expect("Copter's choice waits inside its resolution");
    assert_eq!(continuation.resolving_item.v4.stack_item_id, stack_item_id);
    continuation.choice = None;
    continuation.frames = discarding
        .engine
        .pending_effect
        .as_ref()
        .unwrap()
        .frames
        .clone();
    forged.engine.pending_effect = Some(continuation);
    // The snapshot predates the draw, so it may hold no Eternal state yet.
    forged
        .eternal_v1
        .get_or_insert_with(Default::default)
        .e7b
        .dredge_deferring = true;
    forged.engine.pending_discard = Some(engine::PendingDiscard {
        player: P0,
        count: reached.count,
        resume: engine::DiscardResume::FinishEffectContinuation {
            stack_item_id,
            path,
            original_hand: bound_hand(&forged, P0),
        },
    });
    assert!(matches!(
        engine::advance_until_decision(&mut forged),
        Decision::Halted { .. }
    ));
}

#[test]
fn smugglers_copter_may_decline_to_loot() {
    let (mut state, copter, _elves) = copter_game();
    attack_with(&mut state, vec![copter], |_, _| None);
    assert_eq!(life(&state, P1), 17);
    assert_eq!(library_len(&state, P0), 20);
    assert_eq!(hand_len(&state, P0), 1);
    assert!(state.players[0].graveyard.is_empty());
}

#[test]
fn smugglers_copter_loots_when_it_blocks() {
    let mut state = plains();
    let attacker = put(&mut state, P0, "Thraben Inspector", Zone::Battlefield);
    let copter = put(&mut state, P1, "Smuggler's Copter", Zone::Battlefield);
    put(&mut state, P1, "Llanowar Elves", Zone::Battlefield);
    put(&mut state, P1, "Plains", Zone::Hand);
    let mut crewed = false;
    attack_with(&mut state, vec![attacker], |_, decision| match decision {
        // P1 crews in the declare attackers step, before blockers.
        Decision::CastSpellOrPass {
            player: P1,
            activatable_abilities,
            ..
        } if !crewed && activatable_abilities.contains(&(copter, 0)) => {
            crewed = true;
            Some(Action::ActivateAbility(copter, 0))
        }
        Decision::DeclareBlockers { player: P1, .. } => {
            Some(Action::DeclareBlockers(vec![(copter, attacker)]))
        }
        Decision::ChooseEffectOption { .. } => Some(Action::ChooseEffectOption(1)),
        _ => None,
    });
    assert!(crewed);
    assert_eq!(zone(&state, attacker), Zone::Graveyard, "3 damage kills it");
    assert_eq!(life(&state, P0), 20);
    assert_eq!(library_len(&state, P1), 19, "the blocking Copter drew");
    assert_eq!(hand_len(&state, P1), 1, "and discarded");
    assert_eq!(state.players[1].graveyard.len(), 1);
}

#[test]
fn smugglers_copter_loot_draw_offers_competing_draw_replacements() {
    // The loot's draw sits inside the "you may" choice, below the root of
    // the trigger's program. Its controller draws from an empty library
    // with Jace, Wielder of Mysteries while the opponent controls
    // Hullbreacher, so the drawing player chooses which replacement applies.
    let mut state = game(&[]);
    let copter = put(&mut state, P0, "Smuggler's Copter", Zone::Battlefield);
    let elves = put(&mut state, P0, "Llanowar Elves", Zone::Battlefield);
    put(&mut state, P0, "Plains", Zone::Hand);
    put(&mut state, P1, "Hullbreacher", Zone::Battlefield);
    let jace = put(&mut state, P0, "Jace, Wielder of Mysteries", Zone::Hand);
    event::propose_and_commit(
        &mut state,
        ProposedEvent::zone_change(jace, Zone::Battlefield),
    );
    crew(&mut state, copter, 0, &[elves]);
    pass_until(&mut state, |state| state.step == Step::DeclareAttackers);
    act(&mut state, Action::DeclareAttackers(vec![copter]));
    let mut offered = None;
    let mut winner = None;
    for _ in 0..100 {
        match next(&mut state) {
            Decision::GameOver { winner: won } => {
                winner = Some(won);
                break;
            }
            Decision::ChooseEffectOption { .. } => act(&mut state, Action::ChooseEffectOption(1)),
            Decision::ChooseEffectTargets {
                player,
                legal_targets,
                can_finish,
                ..
            } if legal_targets.contains(&Target::Object(jace)) => {
                offered = Some((player, legal_targets, can_finish));
                act(&mut state, Action::ChooseEffectTarget(Target::Object(jace)));
            }
            Decision::CastSpellOrPass { .. } => act(&mut state, Action::Pass),
            Decision::DeclareBlockers { .. } => {
                act(&mut state, Action::DeclareBlockers(Vec::new()))
            }
            Decision::OrderTriggers { pending, .. } => act(
                &mut state,
                Action::OrderTriggers((0..pending.len()).collect()),
            ),
            other => act(&mut state, first_answer(other)),
        }
    }
    assert_eq!(
        offered,
        Some((P0, vec![Target::Object(jace)], true)),
        "the drawing player chooses between Jace and Hullbreacher"
    );
    assert_eq!(winner, Some(Some(P0)), "Jace's replacement wins the game");
    assert!(named(&state, P1, "Treasure Token").is_empty());
}

// ---- Esika's Chariot -----------------------------------------------------------------

#[test]
fn esikas_chariot_makes_two_two_two_green_cats_that_can_crew_it_at_once() {
    let mut state = plains();
    let chariot = put(&mut state, P0, "Esika's Chariot", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::G], 3);
    cast(&mut state, chariot, &[]);
    settled(&mut state);
    assert_eq!(zone(&state, chariot), Zone::Battlefield);
    assert_eq!(mana(&state, P0, ManaColor::G), 0);
    assert_eq!(mana(&state, P0, ManaColor::C), 0);
    let cats = named(&state, P0, "Green Cat Token");
    assert_eq!(cats.len(), 2);
    for &cat in &cats {
        assert_eq!(power_toughness(&state, cat), (2, 2));
        assert!(engine::has_effective_subtype(&state, cat, Subtype::Cat));
    }
    assert!(!engine::object_has_type(
        &state,
        chariot,
        CardType::Creature
    ));
    // Crew 4: one Cat is short, and both (summoning-sick) Cats do it.
    let mut one = state.clone();
    tap(&mut one, cats[1]);
    assert!(!activatable(&mut one, chariot, 0), "2 power is not 4");
    crew(&mut state, chariot, 0, &cats);
    assert!(engine::object_has_type(&state, chariot, CardType::Creature));
    assert_eq!(power_toughness(&state, chariot), (4, 4));
    assert!(cats.iter().all(|&cat| is_tapped(&state, cat)));
}

/// An uncrewed Chariot, two Cats and a Treasure of P0's, and P1's Soldier.
fn chariot_game() -> (GameState, ObjectId, Vec<ObjectId>, ObjectId, ObjectId) {
    let mut state = plains();
    let chariot = put(&mut state, P0, "Esika's Chariot", Zone::Battlefield);
    let cats = vec![
        token(&mut state, P0, "Green Cat Token"),
        token(&mut state, P0, "Green Cat Token"),
    ];
    let treasure = token(&mut state, P0, "Treasure Token");
    let soldier = token(&mut state, P1, "Soldier Token");
    put(&mut state, P0, "Llanowar Elves", Zone::Battlefield);
    crew(&mut state, chariot, 0, &cats);
    (state, chariot, cats, treasure, soldier)
}

#[test]
fn esikas_chariot_copies_a_token_you_control_when_it_attacks() {
    let (mut state, chariot, cats, treasure, soldier) = chariot_game();
    let mut offered: Vec<Target> = Vec::new();
    attack_with(&mut state, vec![chariot], |_, decision| match decision {
        Decision::ChooseTargets {
            player: P0,
            legal_targets,
            ..
        } => {
            offered = legal_targets.clone();
            Some(Action::ChooseTarget(Target::Object(treasure)))
        }
        _ => None,
    });
    // Only P0's tokens: not the Chariot, a land, a nontoken creature or the
    // opponent's token.
    assert_eq!(offered.len(), 3, "{offered:?}");
    for token in [cats[0], cats[1], treasure] {
        assert!(offered.contains(&Target::Object(token)));
    }
    assert!(!offered.contains(&Target::Object(soldier)));
    assert_eq!(named(&state, P0, "Treasure Token").len(), 2);
    assert_eq!(named(&state, P0, "Green Cat Token").len(), 2);
    assert_eq!(life(&state, P1), 16, "the Chariot dealt 4");
}

#[test]
fn esikas_chariot_copies_a_cat_into_a_two_two_cat() {
    let (mut state, chariot, cats, _treasure, _soldier) = chariot_game();
    attack_with(&mut state, vec![chariot], |_, decision| match decision {
        Decision::ChooseTargets {
            player: P0,
            legal_targets,
            ..
        } if legal_targets.contains(&Target::Object(cats[0])) => {
            Some(Action::ChooseTarget(Target::Object(cats[0])))
        }
        _ => None,
    });
    let after = named(&state, P0, "Green Cat Token");
    assert_eq!(after.len(), 3);
    let copy = after
        .iter()
        .copied()
        .find(|cat| !cats.contains(cat))
        .expect("a new Cat");
    assert_eq!(power_toughness(&state, copy), (2, 2));
}

#[test]
fn esikas_chariot_copy_does_nothing_when_its_target_is_gone() {
    let (mut state, chariot, cats, _treasure, _soldier) = chariot_game();
    pass_until(&mut state, |state| state.step == Step::DeclareAttackers);
    act(&mut state, Action::DeclareAttackers(vec![chariot]));
    // The attack trigger copies the first Cat and waits on the stack.
    run_until(
        &mut state,
        |state| !state.stack.is_empty(),
        |_, decision| match decision {
            Decision::ChooseTargets {
                player: P0,
                legal_targets,
                ..
            } if legal_targets.contains(&Target::Object(cats[0])) => {
                Some(Action::ChooseTarget(Target::Object(cats[0])))
            }
            _ => None,
        },
    );
    assert_eq!(state.stack.len(), 1, "the copy trigger");
    // P0 passes; P1 bolts the Cat in response. The mana is added now: a mana
    // pool empties as each step ends.
    act(&mut state, Action::Pass);
    let bolt = put(&mut state, P1, "Lightning Bolt", Zone::Hand);
    pool(&mut state, P1, &[ManaColor::R], 0);
    cast(&mut state, bolt, &[Target::Object(cats[0])]);
    run_until(
        &mut state,
        |state| {
            state.step == Step::Main2
                && state.stack.is_empty()
                && state.engine.pending_triggers.is_empty()
                && state.engine.pending_effect.is_none()
        },
        |_, _| None,
    );
    assert_eq!(zone(&state, bolt), Zone::Graveyard, "the Bolt resolved");
    let after = named(&state, P0, "Green Cat Token");
    assert_eq!(after, vec![cats[1]], "the target died, so no copy");
}

#[test]
fn esikas_chariot_attack_trigger_needs_a_token_to_target() {
    let mut state = plains();
    let chariot = put(&mut state, P0, "Esika's Chariot", Zone::Battlefield);
    let crew_member = put(&mut state, P0, "Wurmcoil Engine", Zone::Battlefield);
    crew(&mut state, chariot, 0, &[crew_member]);
    attack_with(&mut state, vec![chariot], |_, _| None);
    assert_eq!(life(&state, P1), 16);
    assert!(named(&state, P0, "Green Cat Token").is_empty());
}

// ---- Public sessions -----------------------------------------------------------------

#[test]
fn c4c_decks_finish_and_replay_through_public_sessions_both_seats() {
    let colored = deck(&[
        ("Plains", 6),
        ("Island", 5),
        ("Forest", 5),
        ("Mind Stone", 2),
        ("Sol Ring", 2),
        ("Llanowar Elves", 3),
        ("Thraben Inspector", 3),
        ("Sacred Cat", 3),
        ("Skullclamp", 2),
        ("Sword of the Meek", 2),
        ("Umezawa's Jitte", 3),
        ("Nettlecyst", 2),
        ("Kaldra Compleat", 2),
        ("Glimmer Lens", 3),
        ("Iron Man Armor", 2),
        ("Astrologian's Planisphere", 3),
        ("Smuggler's Copter", 3),
        ("Esika's Chariot", 3),
    ]);
    let colorless = deck(&[
        ("Mountain", 8),
        ("Swamp", 8),
        ("Mind Stone", 3),
        ("Sol Ring", 4),
        ("Jackal Pup", 4),
        ("Hypnotic Specter", 3),
        ("Skullclamp", 4),
        ("Sword of the Meek", 3),
        ("Umezawa's Jitte", 4),
        ("Nettlecyst", 4),
        ("Kaldra Compleat", 4),
        ("Iron Man Armor", 3),
        ("Smuggler's Copter", 4),
    ]);

    let mut casts = std::collections::BTreeMap::<u16, usize>::new();
    let mut games = Vec::new();
    for (pair, first_seed) in [
        ([colored.clone(), colorless.clone()], 0x4334_4300_u64),
        ([colorless, colored], 0x4334_4310),
    ] {
        for seed in first_seed..first_seed + 3 {
            for policy in [Policy::Ranked, Policy::Random(seed + 0x100)] {
                games.push((pair.clone(), seed, policy));
            }
        }
    }
    // The games run on worker threads (`in_parallel`); the totals add their
    // casts in this loop's order.
    let cast_cards = in_parallel(&games, |(pair, seed, policy)| {
        let game = play_observed(pair.clone(), None, *seed, *policy, &mut |_, _| {});
        let replay = play_observed(pair.clone(), None, *seed, *policy, &mut |_, _| {});
        assert_eq!(
            game.transcript_sha256, replay.transcript_sha256,
            "seed={seed} policy={policy:?}"
        );
        game.cast_cards
    });
    for game_cast_cards in &cast_cards {
        for seat in game_cast_cards {
            for (&card, &count) in seat {
                *casts.entry(card).or_default() += count;
            }
        }
    }
    for name in C4C_CARDS {
        assert!(
            casts.get(&id(name)).copied().unwrap_or(0) > 0,
            "{name} was never cast"
        );
    }
}
