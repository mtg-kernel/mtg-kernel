//! Vintage Cube wave C5b: native rules and public-session tests for the
//! token makers and mana creatures.
#![cfg(feature = "eternal-fixtures")]
#![allow(dead_code)]

use crate::eternal_catalog_v1::{play_observed, Policy};
use mtg_kernel::card_def::{
    card_id_by_name, CardCapability, CardDef, CardType, Keywords, Subtype, Supertype, CARD_DEFS,
};
use mtg_kernel::engine::{self, Action, Decision, OptionalCostChoice};
use mtg_kernel::event::{self, ProposedEvent};
use mtg_kernel::ids::{ObjectId, PlayerId};
use mtg_kernel::limited_session_v1::{CustomCardCountV1, CustomDeckV1};
use mtg_kernel::mana::ManaColor;
use mtg_kernel::state::{GameObject, GameState, ObjectStateV4, StackItemKind, Step, Target, Zone};

const P0: PlayerId = PlayerId::P0;
const P1: PlayerId = PlayerId::P1;

const C5B_CARDS: [&str; 6] = [
    "Worldspine Wurm",
    "Myr Battlesphere",
    "Mole Man, Moloid Master",
    "Torsten, Founder of Benalia",
    "Titania, Protector of Argoth",
    "Otharri, Suns' Glory",
];

const C5B_TOKENS: [&str; 4] = [
    "Green Wurm Token",
    "Myr Token",
    "Moloid Token",
    "Green Elemental Token",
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
        0x4355_4245_0000 + 0x3562,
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
fn c5b_cards_are_full() {
    for name in C5B_CARDS {
        let card = def(name);
        assert_eq!(card.capability, CardCapability::Full, "{name}");
        assert!(card.is_executable(), "{name}");
    }
}

#[test]
fn c5b_tokens_are_full() {
    for name in C5B_TOKENS {
        let card = def(name);
        assert_eq!(card.capability, CardCapability::Full, "{name}");
        assert!(card.is_token, "{name}");
    }
}

// ---- Helpers of this wave ------------------------------------------------------------

fn tap(state: &mut GameState, object: ObjectId) {
    state.objects.get_mut(object).tapped = true;
}

fn is_tapped(state: &GameState, object: ObjectId) -> bool {
    state.objects.get(object).tapped
}

fn hand_len(state: &GameState, player: PlayerId) -> usize {
    state.players[player.index()].hand.len()
}

fn library_len(state: &GameState, player: PlayerId) -> usize {
    state.players[player.index()].library.len()
}

fn to_graveyard(state: &mut GameState, object: ObjectId) {
    event::propose_and_commit(state, ProposedEvent::zone_change(object, Zone::Graveyard));
}

fn to_exile(state: &mut GameState, object: ObjectId) {
    event::propose_and_commit(state, ProposedEvent::zone_change(object, Zone::Exile));
}

fn card_name(state: &GameState, object: ObjectId) -> &'static str {
    CARD_DEFS[state.objects.get(object).card_def as usize].name
}

/// The names of `player`'s library, top first.
fn library_names(state: &GameState, player: PlayerId) -> Vec<&'static str> {
    state.players[player.index()]
        .library
        .iter()
        .map(|&object| card_name(state, object))
        .collect()
}

/// The names of `player`'s hand, sorted.
fn hand_names(state: &GameState, player: PlayerId) -> Vec<&'static str> {
    sorted(
        state.players[player.index()]
            .hand
            .iter()
            .map(|&object| card_name(state, object))
            .collect(),
    )
}

fn sorted(mut names: Vec<&'static str>) -> Vec<&'static str> {
    names.sort_unstable();
    names
}

/// Plays on until a triggered ability is on the stack with its targets
/// chosen and its controller holds priority.
fn until_trigger_on_stack(state: &mut GameState) {
    for _ in 0..50 {
        match next(state) {
            Decision::CastSpellOrPass { .. }
                if state
                    .stack
                    .iter()
                    .any(|item| item.kind == StackItemKind::TriggeredAbility) =>
            {
                return
            }
            Decision::CastSpellOrPass { .. } => act(state, Action::Pass),
            Decision::OrderTriggers { pending, .. } => {
                act(state, Action::OrderTriggers((0..pending.len()).collect()))
            }
            other => act(state, first_answer(other)),
        }
    }
    panic!("the trigger never reached the stack");
}

/// Settles, answering a selection by choosing the offered objects named in
/// `names` (one at a time, in the order offered) and then finishing.
fn settle_picking(state: &mut GameState, names: &[&str]) {
    settle_with(state, |state, decision| match decision {
        Decision::ChooseEffectTargets { legal_targets, .. } => {
            let wanted = legal_targets.iter().copied().find(|target| match target {
                Target::Object(object) => names.contains(&card_name(state, *object)),
                _ => false,
            });
            match wanted {
                Some(target) => Action::ChooseEffectTarget(target),
                None => Action::FinishEffectSelection,
            }
        }
        other => first_answer(other),
    });
}

/// An attack answer that picks the first `count` offered objects of a
/// selection, then finishes.
fn choose_first(count: usize) -> impl FnMut(&GameState, &Decision) -> Option<Action> {
    move |_, decision| match decision {
        Decision::ChooseEffectTargets {
            selected_count,
            legal_targets,
            ..
        } => {
            if usize::from(*selected_count) < count {
                Some(Action::ChooseEffectTarget(legal_targets[0]))
            } else {
                Some(Action::FinishEffectSelection)
            }
        }
        _ => None,
    }
}

// ---- Characteristics -----------------------------------------------------------------

#[test]
fn c5b_creatures_have_their_printed_characteristics() {
    let wurm = def("Worldspine Wurm");
    assert_eq!(wurm.types, &[CardType::Creature]);
    assert_eq!(wurm.subtypes, &[Subtype::Wurm]);
    assert!(wurm.supertypes.is_empty());
    assert_eq!((wurm.cost.generic, wurm.cost.pips.len()), (8, 3));
    assert_eq!(wurm.mana_value, 11);
    assert_eq!(wurm.colors, &[ManaColor::G]);
    assert_eq!((wurm.power, wurm.toughness), (Some(15), Some(15)));
    assert!(wurm.keywords.has(Keywords::TRAMPLE));

    let sphere = def("Myr Battlesphere");
    assert_eq!(sphere.types, &[CardType::Artifact, CardType::Creature]);
    assert_eq!(sphere.subtypes, &[Subtype::Myr, Subtype::Construct]);
    assert_eq!((sphere.cost.generic, sphere.cost.pips.len()), (7, 0));
    assert_eq!(sphere.mana_value, 7);
    assert!(sphere.colors.is_empty());
    assert_eq!((sphere.power, sphere.toughness), (Some(4), Some(7)));

    let mole_man = def("Mole Man, Moloid Master");
    assert_eq!(mole_man.types, &[CardType::Creature]);
    assert_eq!(mole_man.subtypes, &[Subtype::Human, Subtype::Villain]);
    assert_eq!(mole_man.supertypes, &[Supertype::Legendary]);
    assert_eq!((mole_man.cost.generic, mole_man.cost.pips.len()), (2, 1));
    assert_eq!(mole_man.colors, &[ManaColor::G]);
    assert_eq!((mole_man.power, mole_man.toughness), (Some(1), Some(1)));

    let torsten = def("Torsten, Founder of Benalia");
    assert_eq!(torsten.types, &[CardType::Creature]);
    assert_eq!(torsten.subtypes, &[Subtype::Human, Subtype::Soldier]);
    assert_eq!(torsten.supertypes, &[Supertype::Legendary]);
    assert_eq!((torsten.cost.generic, torsten.cost.pips.len()), (5, 2));
    assert_eq!(torsten.mana_value, 7);
    assert_eq!(torsten.colors.len(), 2);
    assert!(torsten.colors.contains(&ManaColor::G) && torsten.colors.contains(&ManaColor::W));
    assert_eq!((torsten.power, torsten.toughness), (Some(7), Some(7)));

    let titania = def("Titania, Protector of Argoth");
    assert_eq!(titania.types, &[CardType::Creature]);
    assert_eq!(titania.subtypes, &[Subtype::Elemental]);
    assert_eq!(titania.supertypes, &[Supertype::Legendary]);
    assert_eq!((titania.cost.generic, titania.cost.pips.len()), (3, 2));
    assert_eq!(titania.colors, &[ManaColor::G]);
    assert_eq!((titania.power, titania.toughness), (Some(5), Some(3)));

    let otharri = def("Otharri, Suns' Glory");
    assert_eq!(otharri.types, &[CardType::Creature]);
    assert_eq!(otharri.subtypes, &[Subtype::Phoenix]);
    assert_eq!(otharri.supertypes, &[Supertype::Legendary]);
    assert_eq!((otharri.cost.generic, otharri.cost.pips.len()), (3, 2));
    assert_eq!(otharri.mana_value, 5);
    assert_eq!(otharri.colors.len(), 2);
    assert!(otharri.colors.contains(&ManaColor::R) && otharri.colors.contains(&ManaColor::W));
    assert_eq!((otharri.power, otharri.toughness), (Some(3), Some(3)));
    assert!(otharri.keywords.has(Keywords::FLYING));
    assert!(otharri.keywords.has(Keywords::LIFELINK));
    assert!(otharri.keywords.has(Keywords::HASTE));
    assert_eq!(otharri.activated_abilities.len(), 1, "the graveyard return");

    // Their printed triggered abilities.
    let trigger_count = |name: &str| mtg_kernel::trigger::triggers_for(id(name)).len();
    assert_eq!(trigger_count("Worldspine Wurm"), 2, "dies and shuffle");
    assert_eq!(trigger_count("Myr Battlesphere"), 2, "enters and attacks");
    assert_eq!(trigger_count("Mole Man, Moloid Master"), 1, "landfall");
    assert_eq!(trigger_count("Torsten, Founder of Benalia"), 2);
    assert_eq!(trigger_count("Titania, Protector of Argoth"), 2);
    assert_eq!(trigger_count("Otharri, Suns' Glory"), 1, "attacks");
    assert_eq!(trigger_count("Moloid Token"), 1, "attacks");
}

#[test]
fn c5b_tokens_have_their_printed_characteristics() {
    for (name, color, subtypes, types, power, toughness) in [
        (
            "Green Wurm Token",
            Some(ManaColor::G),
            &[Subtype::Wurm][..],
            &[CardType::Creature][..],
            5,
            5,
        ),
        (
            "Myr Token",
            None,
            &[Subtype::Myr][..],
            &[CardType::Artifact, CardType::Creature][..],
            1,
            1,
        ),
        (
            "Moloid Token",
            Some(ManaColor::G),
            &[Subtype::Minion][..],
            &[CardType::Creature][..],
            1,
            1,
        ),
        (
            "Green Elemental Token",
            Some(ManaColor::G),
            &[Subtype::Elemental][..],
            &[CardType::Creature][..],
            5,
            3,
        ),
    ] {
        let token = def(name);
        assert!(token.is_token, "{name}");
        assert_eq!(token.types, types, "{name}");
        assert_eq!(token.subtypes, subtypes, "{name}");
        assert_eq!(token.colors.first().copied(), color, "{name}");
        assert_eq!(token.colors.len(), usize::from(color.is_some()), "{name}");
        assert_eq!(
            (token.power, token.toughness),
            (Some(power), Some(toughness)),
            "{name}"
        );
    }
    assert!(def("Green Wurm Token").keywords.has(Keywords::TRAMPLE));
    assert_eq!(def("Moloid Token").object_name, "Moloid");
}

// ---- Worldspine Wurm -----------------------------------------------------------------

#[test]
fn worldspine_wurm_dying_makes_three_trampling_wurms_and_shuffles_into_the_library() {
    let mut state = plains();
    let wurm = put(&mut state, P0, "Worldspine Wurm", Zone::Battlefield);
    to_graveyard(&mut state, wurm);
    settled(&mut state);
    let wurms = named(&state, P0, "Green Wurm Token");
    assert_eq!(wurms.len(), 3);
    for &token in &wurms {
        assert_eq!(power_toughness(&state, token), (5, 5));
        assert!(keyword(&state, token, Keywords::TRAMPLE));
        assert!(engine::has_effective_subtype(&state, token, Subtype::Wurm));
    }
    assert_eq!(
        zone(&state, wurm),
        Zone::Library,
        "shuffled into its owner's library"
    );
    assert_eq!(library_len(&state, P0), 21);
    assert!(state.players[0].graveyard.is_empty());
}

#[test]
fn worldspine_wurm_milled_or_discarded_is_only_shuffled_back() {
    for from in [Zone::Library, Zone::Hand] {
        let mut state = plains();
        let wurm = put(&mut state, P0, "Worldspine Wurm", from);
        to_graveyard(&mut state, wurm);
        settled(&mut state);
        assert_eq!(zone(&state, wurm), Zone::Library, "{from:?}");
        assert!(named(&state, P0, "Green Wurm Token").is_empty(), "{from:?}");
        assert_eq!(library_len(&state, P0), 21, "{from:?}");
        assert!(state.players[0].graveyard.is_empty(), "{from:?}");
    }
}

#[test]
fn worldspine_wurm_exiled_makes_nothing_and_stays_exiled() {
    let mut state = plains();
    let wurm = put(&mut state, P0, "Worldspine Wurm", Zone::Battlefield);
    to_exile(&mut state, wurm);
    settled(&mut state);
    assert_eq!(zone(&state, wurm), Zone::Exile);
    assert!(named(&state, P0, "Green Wurm Token").is_empty());
}

#[test]
fn worldspine_wurm_costs_eleven_and_has_trample_and_fifteen_power() {
    let mut state = plains();
    let wurm = put(&mut state, P0, "Worldspine Wurm", Zone::Hand);
    pool(
        &mut state,
        P0,
        &[ManaColor::G, ManaColor::G, ManaColor::G],
        7,
    );
    assert!(!castable(&mut state, wurm), "it costs eleven");
    pool(&mut state, P0, &[], 1);
    cast(&mut state, wurm, &[]);
    settled(&mut state);
    assert_eq!(zone(&state, wurm), Zone::Battlefield);
    assert_eq!(power_toughness(&state, wurm), (15, 15));
    assert!(keyword(&state, wurm, Keywords::TRAMPLE));
}

// ---- Myr Battlesphere ----------------------------------------------------------------

/// P0's Battlesphere and `myr` untapped Myr tokens.
fn battlesphere_game(myr: usize) -> (GameState, ObjectId, Vec<ObjectId>) {
    let mut state = plains();
    let sphere = put(&mut state, P0, "Myr Battlesphere", Zone::Battlefield);
    let tokens = (0..myr)
        .map(|_| token(&mut state, P0, "Myr Token"))
        .collect();
    (state, sphere, tokens)
}

#[test]
fn myr_battlesphere_makes_four_untapped_myr_when_it_enters() {
    let mut state = plains();
    let sphere = put(&mut state, P0, "Myr Battlesphere", Zone::Hand);
    pool(&mut state, P0, &[], 7);
    cast(&mut state, sphere, &[]);
    settled(&mut state);
    assert_eq!(zone(&state, sphere), Zone::Battlefield);
    assert_eq!(power_toughness(&state, sphere), (4, 7));
    let myr = named(&state, P0, "Myr Token");
    assert_eq!(myr.len(), 4);
    for &token in &myr {
        assert_eq!(power_toughness(&state, token), (1, 1));
        assert!(!is_tapped(&state, token));
        assert!(engine::object_has_type(&state, token, CardType::Artifact));
        assert!(engine::has_effective_subtype(&state, token, Subtype::Myr));
    }
}

#[test]
fn myr_battlesphere_taps_chosen_myr_for_power_and_damage() {
    let (mut state, sphere, myr) = battlesphere_game(3);
    attack_with(&mut state, vec![sphere], choose_first(2));
    assert_eq!(
        myr.iter()
            .filter(|&&token| is_tapped(&state, token))
            .count(),
        2
    );
    assert_eq!(power_toughness(&state, sphere), (6, 7));
    // 2 damage from the trigger and 6 combat damage.
    assert_eq!(life(&state, P1), 12);
}

#[test]
fn myr_battlesphere_may_tap_every_untapped_myr() {
    let (mut state, sphere, myr) = battlesphere_game(3);
    attack_with(&mut state, vec![sphere], choose_first(3));
    assert!(myr.iter().all(|&token| is_tapped(&state, token)));
    assert_eq!(power_toughness(&state, sphere), (7, 7));
    assert_eq!(life(&state, P1), 20 - 3 - 7);
}

#[test]
fn myr_battlesphere_may_tap_no_myr() {
    let (mut state, sphere, myr) = battlesphere_game(3);
    attack_with(&mut state, vec![sphere], choose_first(0));
    assert!(myr.iter().all(|&token| !is_tapped(&state, token)));
    assert_eq!(power_toughness(&state, sphere), (4, 7));
    assert_eq!(life(&state, P1), 16);
}

#[test]
fn myr_battlesphere_offers_only_untapped_myr() {
    let (mut state, sphere, myr) = battlesphere_game(3);
    tap(&mut state, myr[0]);
    let mut offered: Option<Vec<Target>> = None;
    attack_with(&mut state, vec![sphere], |_, decision| match decision {
        Decision::ChooseEffectTargets { legal_targets, .. } => {
            offered.get_or_insert_with(|| legal_targets.clone());
            Some(Action::FinishEffectSelection)
        }
        _ => None,
    });
    let offered = offered.expect("a choice of Myr");
    // The attacking Battlesphere is tapped by attacking and can't pay.
    assert_eq!(offered.len(), 2, "{offered:?}");
    assert!(!offered.contains(&Target::Object(myr[0])));
    assert!(offered.contains(&Target::Object(myr[1])));
    assert!(offered.contains(&Target::Object(myr[2])));
    assert!(!offered.contains(&Target::Object(sphere)));
    assert_eq!(life(&state, P1), 16);
}

#[test]
fn myr_battlesphere_asks_nothing_without_untapped_myr() {
    let (mut state, sphere, _) = battlesphere_game(0);
    let mut asked = false;
    attack_with(&mut state, vec![sphere], |_, decision| {
        if matches!(decision, Decision::ChooseEffectTargets { .. }) {
            asked = true;
        }
        None
    });
    assert!(!asked);
    assert_eq!(life(&state, P1), 16);
}

#[test]
fn myr_battlesphere_counts_only_your_own_myr() {
    let (mut state, sphere, myr) = battlesphere_game(1);
    let theirs = token(&mut state, P1, "Myr Token");
    attack_with(&mut state, vec![sphere], choose_first(5));
    assert!(is_tapped(&state, myr[0]));
    assert!(!is_tapped(&state, theirs));
    assert_eq!(life(&state, P1), 20 - 1 - 5);
}

// ---- Mole Man, Moloid Master ---------------------------------------------------------

#[test]
fn mole_man_makes_a_moloid_for_each_land_that_enters() {
    let mut state = plains();
    put(&mut state, P0, "Mole Man, Moloid Master", Zone::Battlefield);
    let forest = put(&mut state, P0, "Forest", Zone::Hand);
    play_land(&mut state, forest);
    assert_eq!(zone(&state, forest), Zone::Battlefield);
    let moloids = named(&state, P0, "Moloid Token");
    assert_eq!(moloids.len(), 1);
    let moloid = moloids[0];
    assert_eq!(power_toughness(&state, moloid), (1, 1));
    assert!(engine::has_effective_subtype(
        &state,
        moloid,
        Subtype::Minion
    ));
    assert_eq!(state.objects.get(moloid).name, "Moloid");
}

#[test]
fn mole_man_ignores_lands_your_opponent_controls() {
    let mut state = plains();
    put(&mut state, P0, "Mole Man, Moloid Master", Zone::Battlefield);
    let forest = put(&mut state, P1, "Forest", Zone::Hand);
    event::propose_and_commit(
        &mut state,
        ProposedEvent::zone_change(forest, Zone::Battlefield),
    );
    settled(&mut state);
    assert!(named(&state, P0, "Moloid Token").is_empty());
    assert!(named(&state, P1, "Moloid Token").is_empty());
}

#[test]
fn mole_man_plays_lands_from_the_graveyard_as_the_land_drop() {
    let mut state = plains();
    put(&mut state, P0, "Mole Man, Moloid Master", Zone::Battlefield);
    let forest = put(&mut state, P0, "Forest", Zone::Graveyard);
    let mountain = put(&mut state, P0, "Mountain", Zone::Graveyard);
    let elves = put(&mut state, P0, "Llanowar Elves", Zone::Graveyard);
    match next(&mut state) {
        Decision::CastSpellOrPass { land_drops, .. } => {
            assert!(land_drops.contains(&forest));
            assert!(land_drops.contains(&mountain));
            assert!(!land_drops.contains(&elves), "only land cards");
        }
        other => panic!("expected priority, got {other:?}"),
    }
    play_land(&mut state, forest);
    assert_eq!(zone(&state, forest), Zone::Battlefield);
    assert_eq!(state.players[0].lands_played_this_turn, 1);
    assert_eq!(named(&state, P0, "Moloid Token").len(), 1, "landfall");
    // It is the land drop: Mole Man grants no extra one.
    match next(&mut state) {
        Decision::CastSpellOrPass { land_drops, .. } => assert!(land_drops.is_empty()),
        other => panic!("expected priority, got {other:?}"),
    }
}

#[test]
fn lands_in_the_graveyard_are_not_playable_without_mole_man() {
    let mut state = plains();
    let forest = put(&mut state, P0, "Forest", Zone::Graveyard);
    match next(&mut state) {
        Decision::CastSpellOrPass { land_drops, .. } => assert!(!land_drops.contains(&forest)),
        other => panic!("expected priority, got {other:?}"),
    }
}

#[test]
fn a_moloid_may_mill_a_card_when_it_attacks() {
    let mut state = plains();
    let moloid = token(&mut state, P0, "Moloid Token");
    attack_with(&mut state, vec![moloid], |_, decision| match decision {
        Decision::ChooseEffectOption { .. } => Some(Action::ChooseEffectOption(1)),
        _ => None,
    });
    assert_eq!(library_len(&state, P0), 19);
    assert_eq!(state.players[0].graveyard.len(), 1);
    assert_eq!(life(&state, P1), 19);
}

#[test]
fn a_moloid_may_decline_to_mill() {
    let mut state = plains();
    let moloid = token(&mut state, P0, "Moloid Token");
    attack_with(&mut state, vec![moloid], |_, _| None);
    assert_eq!(library_len(&state, P0), 20);
    assert!(state.players[0].graveyard.is_empty());
    assert_eq!(life(&state, P1), 19);
}

// ---- Torsten, Founder of Benalia -----------------------------------------------------

/// A library whose top seven are a creature, a land, an instant, a land,
/// an instant, a creature and an instant, then thirteen Plains.
fn torsten_library() -> Vec<&'static str> {
    let mut library = vec![
        "Llanowar Elves",
        "Plains",
        "Lightning Bolt",
        "Forest",
        "Counterspell",
        "Thraben Inspector",
        "Shock",
    ];
    library.extend(["Plains"; 13]);
    library
}

fn cast_torsten(state: &mut GameState) -> ObjectId {
    let torsten = put(state, P0, "Torsten, Founder of Benalia", Zone::Hand);
    pool(state, P0, &[ManaColor::G, ManaColor::W], 5);
    cast(state, torsten, &[]);
    torsten
}

#[test]
fn torsten_puts_chosen_creatures_and_lands_in_hand_and_the_rest_on_the_bottom() {
    let mut state = game(&torsten_library());
    let torsten = cast_torsten(&mut state);
    settle_picking(&mut state, &["Llanowar Elves", "Forest"]);
    assert_eq!(zone(&state, torsten), Zone::Battlefield);
    assert_eq!(hand_names(&state, P0), vec!["Forest", "Llanowar Elves"]);
    assert_eq!(library_len(&state, P0), 18);
    let library = library_names(&state, P0);
    assert!(library[..13].iter().all(|&name| name == "Plains"));
    assert_eq!(
        sorted(library[13..].to_vec()),
        sorted(vec![
            "Plains",
            "Lightning Bolt",
            "Counterspell",
            "Thraben Inspector",
            "Shock"
        ])
    );
}

#[test]
fn torsten_offers_only_creature_and_land_cards() {
    let mut state = game(&torsten_library());
    cast_torsten(&mut state);
    let mut offered: Vec<Target> = Vec::new();
    let mut bounds = (0, 0);
    settle_with(&mut state, |_, decision| match decision {
        Decision::ChooseEffectTargets {
            legal_targets,
            min_targets,
            max_targets,
            ..
        } => {
            bounds = (min_targets, max_targets);
            offered = legal_targets;
            Action::FinishEffectSelection
        }
        other => first_answer(other),
    });
    assert_eq!(bounds, (0, 4));
    assert_eq!(offered.len(), 4);
}

#[test]
fn torsten_may_take_nothing_and_every_revealed_card_goes_to_the_bottom() {
    let mut state = game(&torsten_library());
    cast_torsten(&mut state);
    settle_picking(&mut state, &[]);
    assert_eq!(hand_len(&state, P0), 0);
    assert_eq!(library_len(&state, P0), 20);
    let library = library_names(&state, P0);
    assert!(library[..13].iter().all(|&name| name == "Plains"));
    assert_eq!(
        sorted(library[13..].to_vec()),
        sorted(torsten_library()[..7].to_vec())
    );
}

#[test]
fn torsten_may_take_every_creature_and_land() {
    let mut state = game(&torsten_library());
    cast_torsten(&mut state);
    settle_picking(
        &mut state,
        &["Llanowar Elves", "Plains", "Forest", "Thraben Inspector"],
    );
    assert_eq!(
        hand_names(&state, P0),
        vec!["Forest", "Llanowar Elves", "Plains", "Thraben Inspector"]
    );
    assert_eq!(library_len(&state, P0), 16);
    let library = library_names(&state, P0);
    assert!(library[..13].iter().all(|&name| name == "Plains"));
    assert_eq!(
        sorted(library[13..].to_vec()),
        sorted(vec!["Lightning Bolt", "Counterspell", "Shock"])
    );
}

#[test]
fn torsten_reveals_a_short_library_entirely() {
    let mut state = game(&["Llanowar Elves", "Plains", "Lightning Bolt"]);
    cast_torsten(&mut state);
    settle_picking(&mut state, &["Llanowar Elves"]);
    assert_eq!(hand_names(&state, P0), vec!["Llanowar Elves"]);
    assert_eq!(
        sorted(library_names(&state, P0)),
        vec!["Lightning Bolt", "Plains"]
    );
}

#[test]
fn torsten_with_no_creature_or_land_among_the_seven_asks_nothing() {
    let mut library = vec![
        "Lightning Bolt",
        "Counterspell",
        "Shock",
        "Lightning Bolt",
        "Counterspell",
        "Shock",
        "Lightning Bolt",
    ];
    library.extend(["Plains"; 13]);
    let mut state = game(&library);
    cast_torsten(&mut state);
    settled(&mut state);
    assert_eq!(hand_len(&state, P0), 0);
    assert_eq!(library_len(&state, P0), 20);
    let names = library_names(&state, P0);
    assert!(names[..13].iter().all(|&name| name == "Plains"));
}

#[test]
fn torsten_dying_makes_seven_soldiers() {
    let mut state = plains();
    let torsten = put(
        &mut state,
        P0,
        "Torsten, Founder of Benalia",
        Zone::Battlefield,
    );
    assert_eq!(power_toughness(&state, torsten), (7, 7));
    to_graveyard(&mut state, torsten);
    settled(&mut state);
    assert_eq!(zone(&state, torsten), Zone::Graveyard);
    let soldiers = named(&state, P0, "Soldier Token");
    assert_eq!(soldiers.len(), 7);
    for &soldier in &soldiers {
        assert_eq!(power_toughness(&state, soldier), (1, 1));
        assert!(engine::has_effective_subtype(
            &state,
            soldier,
            Subtype::Soldier
        ));
    }
}

// ---- Titania, Protector of Argoth ----------------------------------------------------

fn cast_titania(state: &mut GameState) -> ObjectId {
    let titania = put(state, P0, "Titania, Protector of Argoth", Zone::Hand);
    pool(state, P0, &[ManaColor::G, ManaColor::G], 3);
    cast(state, titania, &[]);
    titania
}

#[test]
fn titania_returns_a_land_from_your_graveyard_untapped() {
    let mut state = plains();
    let forest = put(&mut state, P0, "Forest", Zone::Graveyard);
    let titania = cast_titania(&mut state);
    settle_first(&mut state);
    assert_eq!(zone(&state, titania), Zone::Battlefield);
    assert_eq!(power_toughness(&state, titania), (5, 3));
    assert_eq!(zone(&state, forest), Zone::Battlefield);
    assert!(!is_tapped(&state, forest));
    assert!(state.players[0].battlefield.contains(&forest));
    assert!(state.players[0].graveyard.is_empty());
}

#[test]
fn titania_returns_the_land_you_choose() {
    let mut state = plains();
    let forest = put(&mut state, P0, "Forest", Zone::Graveyard);
    let mountain = put(&mut state, P0, "Mountain", Zone::Graveyard);
    cast_titania(&mut state);
    settle_choosing(&mut state, mountain);
    assert_eq!(zone(&state, mountain), Zone::Battlefield);
    assert_eq!(zone(&state, forest), Zone::Graveyard);
}

#[test]
fn titania_targets_only_land_cards_in_your_own_graveyard() {
    let mut state = plains();
    let forest = put(&mut state, P0, "Forest", Zone::Graveyard);
    put(&mut state, P0, "Llanowar Elves", Zone::Graveyard);
    put(&mut state, P1, "Mountain", Zone::Graveyard);
    cast_titania(&mut state);
    let mut offered: Vec<Target> = Vec::new();
    settle_with(&mut state, |_, decision| match decision {
        Decision::ChooseTargets { legal_targets, .. } => {
            offered = legal_targets.clone();
            Action::ChooseTarget(legal_targets[0])
        }
        other => first_answer(other),
    });
    assert_eq!(offered, vec![Target::Object(forest)]);
}

#[test]
fn titania_does_nothing_without_a_land_card_in_your_graveyard() {
    let mut state = plains();
    let elves = put(&mut state, P0, "Llanowar Elves", Zone::Graveyard);
    let theirs = put(&mut state, P1, "Mountain", Zone::Graveyard);
    let titania = cast_titania(&mut state);
    settled(&mut state);
    assert_eq!(zone(&state, titania), Zone::Battlefield);
    assert_eq!(zone(&state, elves), Zone::Graveyard);
    assert_eq!(zone(&state, theirs), Zone::Graveyard);
}

#[test]
fn titania_does_nothing_when_the_land_has_left_the_graveyard() {
    let mut state = plains();
    let forest = put(&mut state, P0, "Forest", Zone::Graveyard);
    let titania = cast_titania(&mut state);
    until_trigger_on_stack(&mut state);
    to_exile(&mut state, forest);
    settled(&mut state);
    assert_eq!(zone(&state, titania), Zone::Battlefield);
    assert_eq!(zone(&state, forest), Zone::Exile);
    assert!(named(&state, P0, "Forest").is_empty());
}

#[test]
fn titania_makes_a_five_three_elemental_when_a_land_you_control_is_destroyed() {
    let mut state = plains();
    put(
        &mut state,
        P0,
        "Titania, Protector of Argoth",
        Zone::Battlefield,
    );
    let forest = put(&mut state, P0, "Forest", Zone::Battlefield);
    to_graveyard(&mut state, forest);
    settled(&mut state);
    let elementals = named(&state, P0, "Green Elemental Token");
    assert_eq!(elementals.len(), 1);
    assert_eq!(power_toughness(&state, elementals[0]), (5, 3));
    assert!(engine::has_effective_subtype(
        &state,
        elementals[0],
        Subtype::Elemental
    ));
}

#[test]
fn titania_makes_one_elemental_for_each_land_that_dies_at_once() {
    let mut state = plains();
    put(
        &mut state,
        P0,
        "Titania, Protector of Argoth",
        Zone::Battlefield,
    );
    let first = put(&mut state, P0, "Forest", Zone::Battlefield);
    let second = put(&mut state, P0, "Mountain", Zone::Battlefield);
    event::propose_and_commit_batch(
        &mut state,
        vec![
            ProposedEvent::zone_change(first, Zone::Graveyard),
            ProposedEvent::zone_change(second, Zone::Graveyard),
        ],
    );
    settled(&mut state);
    assert_eq!(named(&state, P0, "Green Elemental Token").len(), 2);
}

#[test]
fn titania_sees_a_land_that_dies_together_with_it() {
    let mut state = plains();
    let titania = put(
        &mut state,
        P0,
        "Titania, Protector of Argoth",
        Zone::Battlefield,
    );
    let forest = put(&mut state, P0, "Forest", Zone::Battlefield);
    event::propose_and_commit_batch(
        &mut state,
        vec![
            ProposedEvent::zone_change(titania, Zone::Graveyard),
            ProposedEvent::zone_change(forest, Zone::Graveyard),
        ],
    );
    settled(&mut state);
    assert_eq!(named(&state, P0, "Green Elemental Token").len(), 1);
}

#[test]
fn titania_without_its_abilities_does_not_see_a_land_that_dies_together_with_it() {
    // Dress Down: "Creatures lose all abilities."
    let mut state = plains();
    let titania = put(
        &mut state,
        P0,
        "Titania, Protector of Argoth",
        Zone::Battlefield,
    );
    let forest = put(&mut state, P0, "Forest", Zone::Battlefield);
    let dress = put(&mut state, P0, "Dress Down", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::U], 1);
    cast(&mut state, dress, &[]);
    settled(&mut state);
    assert_eq!(zone(&state, dress), Zone::Battlefield);
    event::propose_and_commit_batch(
        &mut state,
        vec![
            ProposedEvent::zone_change(titania, Zone::Graveyard),
            ProposedEvent::zone_change(forest, Zone::Graveyard),
        ],
    );
    settled(&mut state);
    assert!(named(&state, P0, "Green Elemental Token").is_empty());
}

#[test]
fn titania_ignores_lands_that_leave_any_other_way_and_other_permanents() {
    let mut state = plains();
    put(
        &mut state,
        P0,
        "Titania, Protector of Argoth",
        Zone::Battlefield,
    );
    let exiled = put(&mut state, P0, "Forest", Zone::Battlefield);
    let elves = put(&mut state, P0, "Llanowar Elves", Zone::Battlefield);
    let theirs = put(&mut state, P1, "Mountain", Zone::Battlefield);
    to_exile(&mut state, exiled);
    to_graveyard(&mut state, elves);
    to_graveyard(&mut state, theirs);
    settled(&mut state);
    assert!(named(&state, P0, "Green Elemental Token").is_empty());
    assert!(named(&state, P1, "Green Elemental Token").is_empty());
}

#[test]
fn titania_returning_a_land_that_later_dies_makes_an_elemental() {
    let mut state = plains();
    let forest = put(&mut state, P0, "Forest", Zone::Graveyard);
    cast_titania(&mut state);
    settle_first(&mut state);
    assert_eq!(zone(&state, forest), Zone::Battlefield);
    to_graveyard(&mut state, forest);
    settled(&mut state);
    assert_eq!(named(&state, P0, "Green Elemental Token").len(), 1);
}

#[test]
fn a_land_dying_without_titania_makes_nothing() {
    let mut state = plains();
    let forest = put(&mut state, P0, "Forest", Zone::Battlefield);
    to_graveyard(&mut state, forest);
    settled(&mut state);
    assert!(named(&state, P0, "Green Elemental Token").is_empty());
}

// ---- What a departing double-faced card was (#1823) ----------------------------------

const TITANIA: &str = "Titania, Protector of Argoth";
const WITCH: &str = "Witch Enchanter";
const STUPOR: &str = "Sink into Stupor";
const SWIFT: &str = "Swift Reconfiguration";
const WITNESS: &str = "Witness Protection";

/// The same game after it was saved and loaded.
fn issue1823_reload(state: &GameState) -> GameState {
    let restored: GameState = serde_json::from_slice(&serde_json::to_vec(state).unwrap()).unwrap();
    assert_eq!(state.state_hash(), restored.state_hash());
    restored
}

/// `me`'s first main phase, with Titania under `me`'s control.
fn issue1823_game(me: PlayerId) -> GameState {
    let mut state = plains();
    state.active_player = me;
    state.priority_player = me;
    put(&mut state, me, TITANIA, Zone::Battlefield);
    state
}

/// Puts `name` onto the battlefield under `player`'s control with its land side
/// up.
fn issue1823_land_side(state: &mut GameState, player: PlayerId, name: &str) -> ObjectId {
    let card = put(state, player, name, Zone::Exile);
    event::propose_and_commit(
        state,
        ProposedEvent::transformed_battlefield_return(card, 1, player),
    );
    assert_eq!(state.objects.get(card).v4.face_index, 1, "{name}");
    assert!(engine::object_has_type(state, card, CardType::Land));
    card
}

/// Passes until nothing waits, and declines a search. With `saved`, the game is
/// saved and loaded before every decision, and first of all before the game has
/// looked for triggers.
fn issue1823_finish(state: &mut GameState, saved: bool) {
    for _ in 0..200 {
        if saved {
            *state = issue1823_reload(state);
        }
        let action = match next(state) {
            Decision::CastSpellOrPass { .. }
                if state.stack.is_empty() && state.engine.pending_triggers.is_empty() =>
            {
                return
            }
            Decision::CastSpellOrPass { .. } => Action::Pass,
            Decision::OrderTriggers { pending, .. } => {
                Action::OrderTriggers((0..pending.len()).collect())
            }
            Decision::ChooseEffectOption {
                option_count: 2, ..
            } => Action::ChooseEffectOption(0),
            other => panic!("unexpected {other:?}"),
        };
        act(state, action);
    }
    panic!("the game never settled");
}

fn issue1823_elementals(state: &GameState) -> [usize; 2] {
    [P0, P1].map(|player| named(state, player, "Green Elemental Token").len())
}

/// `count` Elementals for `me` and none for the opponent.
fn issue1823_only(me: PlayerId, count: usize) -> [usize; 2] {
    let mut expected = [0, 0];
    expected[me.index()] = count;
    expected
}

/// The opponent's Wasteland destroys a land side that was played. That was a
/// land, so Titania makes one Elemental.
#[test]
fn issue1823_titania_counts_a_land_side_that_wasteland_destroys() {
    for me in [P0, P1] {
        for name in [WITCH, STUPOR] {
            for saved in [false, true] {
                let context = format!("{name}, {me:?}, saved {saved}");
                let opponent = me.opponent();
                let mut state = issue1823_game(me);
                let wasteland = put(&mut state, opponent, "Wasteland", Zone::Battlefield);
                let land = put(&mut state, me, name, Zone::Hand);
                act(&mut state, Action::PlayLand(land));
                match next(&mut state) {
                    Decision::ChooseEffectOption { source, .. } => assert_eq!(source, land),
                    other => panic!("{context}: {other:?}"),
                }
                act(&mut state, Action::ChooseEffectOption(1));
                pass_until(&mut state, |state| state.priority_player == opponent);
                activate(&mut state, wasteland, 0, &[Target::Object(land)]);
                issue1823_finish(&mut state, saved);
                assert_eq!(zone(&state, land), Zone::Graveyard, "{context}");
                assert_eq!(
                    issue1823_elementals(&state),
                    issue1823_only(me, 1),
                    "{context}"
                );
            }
        }
    }
}

/// Zuran Orb sacrifices a land side. The sacrifice notes what it was.
#[test]
fn issue1823_titania_counts_a_land_side_that_is_sacrificed() {
    for me in [P0, P1] {
        for name in [WITCH, STUPOR] {
            for saved in [false, true] {
                let context = format!("{name}, {me:?}, saved {saved}");
                let mut state = issue1823_game(me);
                let orb = put(&mut state, me, "Zuran Orb", Zone::Battlefield);
                let land = issue1823_land_side(&mut state, me, name);
                activate(&mut state, orb, 0, &[]);
                if let Decision::ChooseCostTargets { candidates, .. } = next(&mut state) {
                    assert_eq!(candidates, [land], "{context}");
                    act(&mut state, Action::ChooseCostTarget(land));
                }
                issue1823_finish(&mut state, saved);
                assert_eq!(zone(&state, land), Zone::Graveyard, "{context}");
                assert_eq!(life(&state, me), 22, "{context}");
                assert_eq!(
                    issue1823_elementals(&state),
                    issue1823_only(me, 1),
                    "{context}"
                );
            }
        }
    }
}

/// Six permanents leave at once, in both orders, and each is judged by what it
/// was: two land sides and a Forest count, the front of Witch Enchanter and an
/// Elf don't. The opponent's land side doesn't count for `me`, and the opponent
/// has no Titania. Titania can also leave with them.
#[test]
fn issue1823_titania_judges_each_permanent_that_leaves_at_once() {
    for me in [P0, P1] {
        for titania_leaves in [false, true] {
            for reversed in [false, true] {
                for saved in [false, true] {
                    let context = format!("{me:?}, {titania_leaves}, {reversed}, saved {saved}");
                    let mut state = issue1823_game(me);
                    let titania = named(&state, me, TITANIA)[0];
                    let mut leaving = vec![
                        put(&mut state, me, WITCH, Zone::Battlefield),
                        issue1823_land_side(&mut state, me, WITCH),
                        issue1823_land_side(&mut state, me.opponent(), WITCH),
                        put(&mut state, me, "Forest", Zone::Battlefield),
                        put(&mut state, me, "Llanowar Elves", Zone::Battlefield),
                        issue1823_land_side(&mut state, me, STUPOR),
                    ];
                    issue1823_finish(&mut state, false);
                    if titania_leaves {
                        leaving.push(titania);
                    }
                    if reversed {
                        leaving.reverse();
                    }
                    let moves = leaving
                        .iter()
                        .map(|&card| ProposedEvent::zone_change(card, Zone::Graveyard))
                        .collect();
                    event::propose_and_commit_batch(&mut state, moves);
                    issue1823_finish(&mut state, saved);
                    for card in leaving {
                        assert_eq!(zone(&state, card), Zone::Graveyard, "{context}");
                    }
                    assert_eq!(
                        issue1823_elementals(&state),
                        issue1823_only(me, 3),
                        "{context}"
                    );
                }
            }
        }
    }
}

/// Boseiju, Who Endures destroys the land side and then asks about the search. A
/// game saved at that question still knows what the permanent was.
#[test]
fn issue1823_titania_counts_a_land_side_across_an_open_question() {
    for me in [P0, P1] {
        for name in [WITCH, STUPOR] {
            for saved in [false, true] {
                let context = format!("{name}, {me:?}, saved {saved}");
                let opponent = me.opponent();
                let mut state = issue1823_game(me);
                let land = issue1823_land_side(&mut state, me, name);
                let boseiju = put(&mut state, opponent, "Boseiju, Who Endures", Zone::Hand);
                pass_until(&mut state, |state| state.priority_player == opponent);
                pool(&mut state, opponent, &[ManaColor::G], 1);
                activate(&mut state, boseiju, 0, &[Target::Object(land)]);
                match settle(&mut state) {
                    Some(Decision::ChooseEffectOption {
                        player,
                        source,
                        option_count,
                    }) => assert_eq!((player, source, option_count), (me, boseiju, 2)),
                    other => panic!("{context}: {other:?}"),
                }
                assert_eq!(zone(&state, land), Zone::Graveyard, "{context}");
                assert_eq!(issue1823_elementals(&state), [0, 0], "{context}");
                issue1823_finish(&mut state, saved);
                assert_eq!(
                    issue1823_elementals(&state),
                    issue1823_only(me, 1),
                    "{context}"
                );
            }
        }
    }
}

/// Swift Reconfiguration makes Witch Enchanter an artifact that is neither a
/// creature nor a land. It doesn't count, whether the Aura stays behind or
/// leaves at the same moment.
#[test]
fn issue1823_titania_ignores_a_front_that_became_a_vehicle() {
    for me in [P0, P1] {
        for aura_first in [None, Some(false), Some(true)] {
            for saved in [false, true] {
                let context = format!("{me:?}, {aura_first:?}, saved {saved}");
                let mut state = issue1823_game(me);
                let witch = put(&mut state, me, WITCH, Zone::Battlefield);
                let swift = put(&mut state, me, "Swift Reconfiguration", Zone::Hand);
                pool(&mut state, me, &[ManaColor::W], 0);
                cast(&mut state, swift, &[Target::Object(witch)]);
                issue1823_finish(&mut state, false);
                assert!(!engine::object_has_type(&state, witch, CardType::Creature));
                assert!(!engine::object_has_type(&state, witch, CardType::Land));
                let leaving = match aura_first {
                    None => vec![witch],
                    Some(false) => vec![witch, swift],
                    Some(true) => vec![swift, witch],
                };
                let moves = leaving
                    .into_iter()
                    .map(|card| ProposedEvent::zone_change(card, Zone::Graveyard))
                    .collect();
                event::propose_and_commit_batch(&mut state, moves);
                issue1823_finish(&mut state, saved);
                assert_eq!(zone(&state, witch), Zone::Graveyard, "{context}");
                assert_eq!(zone(&state, swift), Zone::Graveyard, "{context}");
                assert_eq!(issue1823_elementals(&state), [0, 0], "{context}");
            }
        }
    }
}

/// Abhorrent Oculus manifests a card with a land on its back. Face down it is a
/// 2/2 creature and nothing else (708.2a), so sacrificing it to Goblin Bombardment
/// is no land for Titania.
#[test]
fn issue1823_titania_ignores_a_face_down_card_with_a_land_on_its_back() {
    for me in [P0, P1] {
        for name in [WITCH, STUPOR] {
            for saved in [false, true] {
                let context = format!("{name}, {me:?}, saved {saved}");
                let opponent = me.opponent();
                let mut state = issue1823_game(me);
                put(&mut state, me, "Abhorrent Oculus", Zone::Battlefield);
                let bombardment = put(&mut state, me, "Goblin Bombardment", Zone::Battlefield);
                for _ in 0..2 {
                    put(&mut state, me, name, Zone::Library);
                }
                pass_until(&mut state, |state| {
                    state.active_player == opponent
                        && state.step == Step::Main1
                        && state.priority_player == me
                });
                let hidden: Vec<ObjectId> = state.players[me.index()]
                    .battlefield
                    .iter()
                    .copied()
                    .filter(|&object| state.objects.get(object).v4.face_down_v1.is_some())
                    .collect();
                assert_eq!(hidden.len(), 1, "{context}");
                assert_eq!(state.objects.get(hidden[0]).card_def, id(name), "{context}");
                act(&mut state, Action::ActivateAbility(bombardment, 0));
                for _ in 0..2 {
                    match next(&mut state) {
                        Decision::ChooseTargets { .. } => {
                            act(&mut state, Action::ChooseTarget(Target::Player(opponent)));
                        }
                        Decision::ChooseCostTargets { candidates, .. } => {
                            assert!(candidates.contains(&hidden[0]), "{context}");
                            act(&mut state, Action::ChooseCostTarget(hidden[0]));
                        }
                        other => panic!("{context}: {other:?}"),
                    }
                }
                issue1823_finish(&mut state, saved);
                assert_eq!(zone(&state, hidden[0]), Zone::Graveyard, "{context}");
                assert_eq!(life(&state, opponent), 19, "{context}");
                assert_eq!(issue1823_elementals(&state), [0, 0], "{context}");
            }
        }
    }
}

/// Witch Enchanter is a copy of Enduring Curiosity through Assimilation Aegis and
/// dies. It comes back as itself, but as an enchantment and nothing else. That is
/// no land for Titania when Disenchant destroys it.
#[test]
fn issue1823_titania_ignores_a_front_that_came_back_as_an_enchantment() {
    for me in [P0, P1] {
        for saved in [false, true] {
            let context = format!("{me:?}, saved {saved}");
            let mut state = issue1823_game(me);
            let witch = put(&mut state, me, WITCH, Zone::Battlefield);
            let curiosity = put(
                &mut state,
                me.opponent(),
                "Enduring Curiosity",
                Zone::Battlefield,
            );
            let aegis = put(&mut state, me, "Assimilation Aegis", Zone::Hand);
            pool(&mut state, me, &[ManaColor::U, ManaColor::W], 1);
            cast(&mut state, aegis, &[]);
            settle_choosing(&mut state, curiosity);
            assert_eq!(zone(&state, curiosity), Zone::Exile, "{context}");
            pool(&mut state, me, &[ManaColor::W; 2], 0);
            activate(&mut state, aegis, 0, &[Target::Object(witch)]);
            settled(&mut state);
            assert_eq!(state.objects.get(witch).card_def, id("Enduring Curiosity"));
            to_graveyard(&mut state, witch);
            settled(&mut state);
            let live = state.objects.get(witch);
            assert_eq!(
                (live.zone, live.card_def),
                (Zone::Battlefield, id(WITCH)),
                "{context}"
            );
            for (card_type, expected) in [
                (CardType::Enchantment, true),
                (CardType::Creature, false),
                (CardType::Land, false),
            ] {
                assert_eq!(
                    engine::object_has_type(&state, witch, card_type),
                    expected,
                    "{context}"
                );
            }
            let disenchant = put(&mut state, me, "Disenchant", Zone::Hand);
            pool(&mut state, me, &[ManaColor::W], 1);
            cast(&mut state, disenchant, &[Target::Object(witch)]);
            issue1823_finish(&mut state, saved);
            assert_eq!(zone(&state, witch), Zone::Graveyard, "{context}");
            assert_eq!(issue1823_elementals(&state), [0, 0], "{context}");
        }
    }
}

/// The history says which face of Witch Enchanter left only if its controller has
/// a Titania that sees it. So no other game's history changes.
#[test]
fn issue1823_only_a_land_side_that_titania_sees_notes_its_face() {
    for me in [P0, P1] {
        for (titania, expected) in [(None, 0), (Some(me), 1), (Some(me.opponent()), 0)] {
            for batch in [false, true] {
                let context = format!("{me:?}, {titania:?}, batch {batch}");
                let mut state = plains();
                state.active_player = me;
                state.priority_player = me;
                if let Some(player) = titania {
                    put(&mut state, player, TITANIA, Zone::Battlefield);
                }
                let land = issue1823_land_side(&mut state, me, WITCH);
                let front = put(&mut state, me, WITCH, Zone::Battlefield);
                issue1823_finish(&mut state, false);
                if batch {
                    let moves = [front, land]
                        .map(|card| ProposedEvent::zone_change(card, Zone::Graveyard))
                        .to_vec();
                    event::propose_and_commit_batch(&mut state, moves);
                } else {
                    to_graveyard(&mut state, front);
                    to_graveyard(&mut state, land);
                }
                assert_eq!(issue1823_notes(&state), expected, "{context}");
                issue1823_finish(&mut state, false);
                assert_eq!(
                    issue1823_elementals(&state),
                    issue1823_only(me, expected),
                    "{context}"
                );
            }
        }
    }
}

/// How often the game's history says which face of a permanent left.
fn issue1823_notes(state: &GameState) -> usize {
    use mtg_kernel::event::CommittedEvent::LeftBattlefieldFaceV1;
    let history = &state.engine.event_history;
    let faces = history
        .iter()
        .filter(|entry| matches!(entry, LeftBattlefieldFaceV1 { .. }));
    faces.count()
}

/// In `me`'s main phase, Nissa, Who Shakes the World makes a new land side of Witch
/// Enchanter a 3/3 creature that is still a land.
fn issue1823_animate_land_side(state: &mut GameState, me: PlayerId) -> ObjectId {
    let nissa = put(state, me, "Nissa, Who Shakes the World", Zone::Hand);
    pool(state, me, &[ManaColor::G, ManaColor::G], 3);
    cast(state, nissa, &[]);
    settled(state);
    let land = issue1823_land_side(state, me, WITCH);
    activate(state, nissa, 0, &[Target::Object(land)]);
    settled(state);
    for card_type in [CardType::Creature, CardType::Land] {
        assert!(engine::object_has_type(state, land, card_type));
    }
    land
}

/// `me`'s main phase, without Titania, and with such a land.
fn issue1823_animated_land_side(me: PlayerId) -> (GameState, ObjectId) {
    let mut state = plains();
    state.active_player = me;
    state.priority_player = me;
    let land = issue1823_animate_land_side(&mut state, me);
    (state, land)
}

/// As `issue1823_animated_land_side`, with Titania. `me` has cast `aura` on the
/// land, which takes its land type. Returns the game, the land and the Aura.
fn issue1823_land_side_under(me: PlayerId, aura: &str) -> (GameState, ObjectId, ObjectId) {
    let (mut state, land) = issue1823_animated_land_side(me);
    put(&mut state, me, TITANIA, Zone::Battlefield);
    let aura = put(&mut state, me, aura, Zone::Hand);
    pool(&mut state, me, &[ManaColor::W, ManaColor::U], 0);
    cast(&mut state, aura, &[Target::Object(land)]);
    settled(&mut state);
    assert_eq!(zone(&state, aura), Zone::Battlefield);
    assert!(!engine::object_has_type(&state, land, CardType::Land));
    (state, land, aura)
}

/// How an Aura and the land side under it leave together.
#[derive(Clone, Copy, Debug)]
enum Together {
    /// The opponent's Force of Vigor destroys both, one by one.
    ForceOfVigor,
    /// Bolas's Citadel sacrifices ten permanents, one by one.
    Citadel,
    /// One batch.
    Batch,
}

/// Makes `leaving` leave in that order. `me` controls both.
fn issue1823_leave(state: &mut GameState, me: PlayerId, leaving: [ObjectId; 2], how: Together) {
    match how {
        Together::ForceOfVigor => {
            let opponent = me.opponent();
            pass_until(state, |state| state.priority_player == opponent);
            let force = put(state, opponent, "Force of Vigor", Zone::Hand);
            pool(state, opponent, &[ManaColor::G, ManaColor::G], 2);
            cast(state, force, &leaving.map(Target::Object));
        }
        Together::Citadel => {
            let citadel = put(state, me, "Bolas's Citadel", Zone::Battlefield);
            let mut chosen = leaving.to_vec();
            for _ in 0..8 {
                chosen.push(put(state, me, "Myr Enforcer", Zone::Battlefield));
            }
            activate(state, citadel, 0, &[]);
            for card in chosen {
                match next(state) {
                    Decision::ChooseCostTargets { candidates, .. } => {
                        assert!(candidates.contains(&card), "{card:?}");
                        act(state, Action::ChooseCostTarget(card));
                    }
                    other => panic!("unexpected {other:?}"),
                }
            }
        }
        Together::Batch => {
            let moves = leaving.map(|card| ProposedEvent::zone_change(card, Zone::Graveyard));
            event::propose_and_commit_batch(state, moves.to_vec());
        }
    }
}

/// The land side was no land as it left, because an Aura had taken that type. So
/// Titania makes nothing, whichever of the two moves first, and the history
/// doesn't say that a land side left.
#[test]
fn issue1823_titania_ignores_a_land_side_that_leaves_with_the_aura_on_it() {
    for me in [P0, P1] {
        for (name, how) in [
            (SWIFT, Together::ForceOfVigor),
            (SWIFT, Together::Citadel),
            (SWIFT, Together::Batch),
            (WITNESS, Together::Citadel),
            (WITNESS, Together::Batch),
        ] {
            for aura_first in [true, false] {
                for saved in [false, true] {
                    let context = format!("{me:?}, {name}, {how:?}, {aura_first}, saved {saved}");
                    let (mut state, land, aura) = issue1823_land_side_under(me, name);
                    let mut leaving = [aura, land];
                    if !aura_first {
                        leaving.reverse();
                    }
                    issue1823_leave(&mut state, me, leaving, how);
                    issue1823_finish(&mut state, saved);
                    for card in leaving {
                        assert_eq!(zone(&state, card), Zone::Graveyard, "{context}");
                    }
                    assert_eq!(issue1823_elementals(&state), [0, 0], "{context}");
                    assert_eq!(issue1823_notes(&state), 0, "{context}");
                }
            }
        }
    }
}

/// Once Swift Reconfiguration has gone, the land side is a land again. If it then
/// dies, Titania makes one Elemental.
#[test]
fn issue1823_titania_counts_a_land_side_that_became_a_land_again() {
    for me in [P0, P1] {
        for saved in [false, true] {
            let context = format!("{me:?}, saved {saved}");
            let (mut state, land, aura) = issue1823_land_side_under(me, SWIFT);
            to_graveyard(&mut state, aura);
            issue1823_finish(&mut state, saved);
            assert!(engine::object_has_type(&state, land, CardType::Land));
            assert_eq!(issue1823_elementals(&state), [0, 0], "{context}");
            to_graveyard(&mut state, land);
            issue1823_finish(&mut state, saved);
            assert_eq!(
                issue1823_elementals(&state),
                issue1823_only(me, 1),
                "{context}"
            );
            assert_eq!(issue1823_notes(&state), 1, "{context}");
        }
    }
}

/// A card that is a copy of a land side is its own card again in the graveyard, and
/// the history says nothing about its face. Each row is another kind of copy:
/// Thespian's Stage, Phantasmal Image, and a Phyrexian Metamorph that copied
/// Thousand Moons Smithy and turned over to Barracks of the Thousand. (Metamorph
/// shows the front of a card that it copies, so it can't copy a land side itself.)
///
/// The 0 for Image and Metamorph is a LIMIT, not the rule. They left as lands, so
/// Titania should make an Elemental (603.10a, 707.2). She doesn't here, as before.
/// Stage counts because its own card is a land.
#[test]
fn issue1823_a_copy_of_a_land_side_leaves_no_note() {
    const SMITHY: &str = "Thousand Moons Smithy";
    for me in [P0, P1] {
        for (name, elementals) in [
            ("Thespian's Stage", 1),
            ("Phantasmal Image", 0),
            ("Phyrexian Metamorph", 0),
        ] {
            // The build with the December cards refuses this copy.
            if cfg!(feature = "popular-202612-fixtures") && name == "Phantasmal Image" {
                continue;
            }
            for batch in [false, true] {
                let context = format!("{me:?}, {name}, batch {batch}");
                let (mut state, model, shown) = if name == "Phyrexian Metamorph" {
                    let mut state = plains();
                    state.active_player = me;
                    state.priority_player = me;
                    // Smithy is legendary, so the opponent has it.
                    let smithy = put(&mut state, me.opponent(), SMITHY, Zone::Battlefield);
                    (state, smithy, SMITHY)
                } else {
                    let (state, land) = issue1823_animated_land_side(me);
                    (state, land, WITCH)
                };
                let copy = if name == "Thespian's Stage" {
                    let stage = put(&mut state, me, name, Zone::Battlefield);
                    pool(&mut state, me, &[], 2);
                    activate(&mut state, stage, 0, &[Target::Object(model)]);
                    settled(&mut state);
                    stage
                } else {
                    // `model` is the only creature or artifact there.
                    let creature = put(&mut state, me, name, Zone::Hand);
                    pool(&mut state, me, &[ManaColor::U], 3);
                    cast(&mut state, creature, &[]);
                    settle_with(&mut state, |_, decision| match decision {
                        Decision::ChooseEffectOption { .. } => Action::ChooseEffectOption(1),
                        Decision::ChooseEffectTargets { legal_targets, .. } => {
                            assert!(legal_targets.contains(&Target::Object(model)));
                            Action::ChooseEffectTarget(Target::Object(model))
                        }
                        other => first_answer(other),
                    });
                    creature
                };
                if shown == SMITHY {
                    event::propose_and_commit(
                        &mut state,
                        ProposedEvent::transform_in_place(copy, 1),
                    );
                    settled(&mut state);
                }
                let live = state.objects.get(copy);
                assert_eq!(
                    (live.zone, live.card_def, live.v4.face_index),
                    (Zone::Battlefield, id(shown), 1),
                    "{context}"
                );
                assert!(engine::object_has_type(&state, copy, CardType::Land));
                put(&mut state, me, TITANIA, Zone::Battlefield);
                if batch {
                    let moves = vec![ProposedEvent::zone_change(copy, Zone::Graveyard)];
                    event::propose_and_commit_batch(&mut state, moves);
                } else {
                    to_graveyard(&mut state, copy);
                }
                assert_eq!(issue1823_notes(&state), 0, "{context}");
                assert_eq!(state.objects.get(copy).card_def, id(name), "{context}");
                issue1823_finish(&mut state, false);
                assert_eq!(
                    issue1823_elementals(&state),
                    issue1823_only(me, elementals),
                    "{context}"
                );
            }
        }
    }
}

/// What holds for a Titania that dies together with the land side.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Departed {
    /// Nothing special. She sees the land die with her (603.10a).
    Able,
    /// Dress Down has taken her abilities, so there is nothing to trigger.
    NoAbilities,
    /// Abhorrent Oculus manifested her. Face down she has no abilities (708.2a).
    FaceDown,
    /// The opponent owns her. A LIMIT, not the rule: `me` controlled her, so her
    /// ability should trigger for `me` (603.3a, 603.10a). In this engine it
    /// doesn't once she is in the other player's graveyard, as before.
    Owned,
}

/// Puts such a Titania onto the battlefield under `me`'s control.
fn issue1823_titania(state: &mut GameState, me: PlayerId, departed: Departed) -> ObjectId {
    let opponent = me.opponent();
    match departed {
        Departed::Able => put(state, me, TITANIA, Zone::Battlefield),
        Departed::NoAbilities => {
            let titania = put(state, me, TITANIA, Zone::Battlefield);
            let dress = put(state, me, "Dress Down", Zone::Hand);
            pool(state, me, &[ManaColor::U], 1);
            cast(state, dress, &[]);
            settled(state);
            titania
        }
        Departed::FaceDown => {
            put(state, me, "Abhorrent Oculus", Zone::Battlefield);
            for _ in 0..2 {
                put(state, me, TITANIA, Zone::Library);
            }
            let hidden = |state: &GameState| -> Vec<ObjectId> {
                let battlefield = state.players[me.index()].battlefield.iter().copied();
                battlefield
                    .filter(|&card| state.objects.get(card).v4.face_down_v1.is_some())
                    .collect()
            };
            // The Oculus manifests in the opponent's upkeep. Then it is the next
            // main phase of `me`.
            pass_until(state, |state| {
                state.active_player == me
                    && state.step == Step::Main1
                    && state.priority_player == me
                    && !hidden(state).is_empty()
            });
            let hidden = hidden(state);
            assert_eq!(hidden.len(), 1);
            assert_eq!(state.objects.get(hidden[0]).card_def, id(TITANIA));
            hidden[0]
        }
        Departed::Owned => {
            let titania = put(state, opponent, TITANIA, Zone::Exile);
            event::propose_and_commit(
                state,
                ProposedEvent::zone_change_to_battlefield_under_controller(titania, me),
            );
            settle_first(state);
            titania
        }
    }
}

/// Titania and the animated land side are dealt three damage each before the game
/// looks at either, so they die at once. The engine moves them one by one, Titania
/// first. The history says which face left only if her ability triggers.
///
/// The damage has to be dealt by an event. At an open priority the game checks for
/// dead creatures only if something has happened.
///
/// The row `Owned` pins a limit of the engine. The other rows are the rules.
#[test]
fn issue1823_a_titania_that_does_not_trigger_leaves_no_note() {
    for me in [P0, P1] {
        for (departed, expected) in [
            (Departed::Able, 1),
            (Departed::NoAbilities, 0),
            (Departed::FaceDown, 0),
            (Departed::Owned, 0),
        ] {
            for saved in [false, true] {
                let context = format!("{me:?}, {departed:?}, saved {saved}");
                let mut state = plains();
                state.active_player = me;
                state.priority_player = me;
                let titania = issue1823_titania(&mut state, me, departed);
                let land = issue1823_animate_land_side(&mut state, me);
                assert!(titania < land, "{context}: the order of the moves");
                let live = state.objects.get(titania);
                assert_eq!(
                    (live.zone, live.controller),
                    (Zone::Battlefield, me),
                    "{context}"
                );
                let enforcer = put(&mut state, me.opponent(), "Myr Enforcer", Zone::Battlefield);
                for card in [titania, land] {
                    event::propose_and_commit(
                        &mut state,
                        ProposedEvent::damage(enforcer, Target::Object(card), 3),
                    );
                }
                for card in [titania, land] {
                    let live = state.objects.get(card);
                    assert_eq!(
                        (live.zone, live.damage),
                        (Zone::Battlefield, 3),
                        "{context}: both wait for the same check"
                    );
                }
                issue1823_finish(&mut state, saved);
                for card in [titania, land] {
                    assert_eq!(zone(&state, card), Zone::Graveyard, "{context}");
                }
                assert_eq!(issue1823_notes(&state), expected, "{context}");
                assert_eq!(
                    issue1823_elementals(&state),
                    issue1823_only(me, expected),
                    "{context}"
                );
            }
        }
    }
}

/// Reflection of Kiki-Jiki makes a token that is a copy of a land side, and the
/// token dies. It was a land with that side up (707.2, 603.10a), so Titania makes
/// one Elemental, and the history says which face left.
#[test]
fn issue1823_titania_counts_a_token_copy_of_a_land_side() {
    for me in [P0, P1] {
        for batch in [false, true] {
            for saved in [false, true] {
                let context = format!("{me:?}, batch {batch}, saved {saved}");
                let (mut state, land) = issue1823_animated_land_side(me);
                let fable = put(
                    &mut state,
                    me,
                    "Fable of the Mirror-Breaker",
                    Zone::Battlefield,
                );
                event::propose_and_commit(&mut state, ProposedEvent::transform_in_place(fable, 1));
                pool(&mut state, me, &[], 1);
                activate(&mut state, fable, 0, &[Target::Object(land)]);
                settled(&mut state);
                let battlefield = &state.players[me.index()].battlefield;
                let copies: Vec<ObjectId> = battlefield
                    .iter()
                    .copied()
                    .filter(|&card| state.objects.get(card).v4.is_token)
                    .collect();
                assert_eq!(copies.len(), 1, "{context}");
                let token = copies[0];
                let live = state.objects.get(token);
                assert_eq!((live.card_def, live.v4.face_index), (id(WITCH), 1));
                assert!(engine::object_has_type(&state, token, CardType::Land));
                put(&mut state, me, TITANIA, Zone::Battlefield);
                if batch {
                    let moves = vec![ProposedEvent::zone_change(token, Zone::Graveyard)];
                    event::propose_and_commit_batch(&mut state, moves);
                } else {
                    to_graveyard(&mut state, token);
                }
                issue1823_finish(&mut state, saved);
                assert_eq!(
                    issue1823_elementals(&state),
                    issue1823_only(me, 1),
                    "{context}"
                );
                assert_eq!(issue1823_notes(&state), 1, "{context}");
            }
        }
    }
}

/// An ordinary land needs no note. Titania makes exactly one Elemental for it, as
/// before.
#[test]
fn issue1823_titania_counts_an_ordinary_land_once() {
    for me in [P0, P1] {
        for name in ["Forest", "Wasteland"] {
            for batch in [false, true] {
                for saved in [false, true] {
                    let context = format!("{me:?}, {name}, batch {batch}, saved {saved}");
                    let mut state = issue1823_game(me);
                    let land = put(&mut state, me, name, Zone::Battlefield);
                    issue1823_finish(&mut state, false);
                    if batch {
                        let moves = vec![ProposedEvent::zone_change(land, Zone::Graveyard)];
                        event::propose_and_commit_batch(&mut state, moves);
                    } else {
                        to_graveyard(&mut state, land);
                    }
                    issue1823_finish(&mut state, saved);
                    assert_eq!(zone(&state, land), Zone::Graveyard, "{context}");
                    assert_eq!(
                        issue1823_elementals(&state),
                        issue1823_only(me, 1),
                        "{context}"
                    );
                    assert_eq!(issue1823_notes(&state), 0, "{context}");
                }
            }
        }
    }
}

// ---- Otharri, Suns' Glory ------------------------------------------------------------

fn experience(state: &GameState, player: PlayerId) -> u32 {
    mtg_kernel::eternal_cube_c5b_v1::experience_counters(state, player)
}

#[test]
fn otharri_gets_an_experience_counter_and_a_tapped_attacking_rebel() {
    let mut state = plains();
    let otharri = put(&mut state, P0, "Otharri, Suns' Glory", Zone::Battlefield);
    assert_eq!(experience(&state, P0), 0);
    attack_with(&mut state, vec![otharri], |_, _| None);
    assert_eq!(experience(&state, P0), 1);
    assert_eq!(experience(&state, P1), 0);
    let rebels = named(&state, P0, "Rebel Token");
    assert_eq!(rebels.len(), 1);
    assert_eq!(power_toughness(&state, rebels[0]), (2, 2));
    assert!(is_tapped(&state, rebels[0]));
    // 3 flying lifelink damage and 2 from the Rebel that attacks.
    assert_eq!(life(&state, P1), 15);
    assert_eq!(life(&state, P0), 23);
}

#[test]
fn otharri_makes_a_rebel_for_each_experience_counter_you_have() {
    let mut state = plains();
    let otharri = put(&mut state, P0, "Otharri, Suns' Glory", Zone::Battlefield);
    state
        .eternal_v1
        .get_or_insert_with(Default::default)
        .c5b
        .experience = [2, 0];
    attack_with(&mut state, vec![otharri], |_, _| None);
    assert_eq!(experience(&state, P0), 3);
    assert_eq!(named(&state, P0, "Rebel Token").len(), 3);
    assert_eq!(life(&state, P1), 20 - 3 - 6);
}

#[test]
fn otharri_counts_only_its_controllers_experience() {
    let mut state = plains();
    let otharri = put(&mut state, P0, "Otharri, Suns' Glory", Zone::Battlefield);
    state
        .eternal_v1
        .get_or_insert_with(Default::default)
        .c5b
        .experience = [0, 4];
    attack_with(&mut state, vec![otharri], |_, _| None);
    assert_eq!(named(&state, P0, "Rebel Token").len(), 1);
    assert_eq!(experience(&state, P0), 1);
    assert_eq!(experience(&state, P1), 4);
}

#[test]
fn otharri_returns_from_the_graveyard_tapped_by_tapping_an_untapped_rebel() {
    let mut state = plains();
    let otharri = put(&mut state, P0, "Otharri, Suns' Glory", Zone::Graveyard);
    let rebel = token(&mut state, P0, "Rebel Token");
    pool(&mut state, P0, &[ManaColor::R, ManaColor::W], 2);
    assert!(activatable(&mut state, otharri, 0));
    activate(&mut state, otharri, 0, &[]);
    settle_first(&mut state);
    assert_eq!(zone(&state, otharri), Zone::Battlefield);
    assert!(is_tapped(&state, otharri), "it returns tapped");
    assert!(is_tapped(&state, rebel), "the Rebel paid the cost");
    assert_eq!(mana(&state, P0, ManaColor::R), 0);
    assert_eq!(mana(&state, P0, ManaColor::W), 0);
    assert_eq!(mana(&state, P0, ManaColor::C), 0);
}

#[test]
fn otharri_cant_return_without_an_untapped_rebel_or_its_mana() {
    // A tapped Rebel can't pay.
    let mut state = plains();
    let otharri = put(&mut state, P0, "Otharri, Suns' Glory", Zone::Graveyard);
    let rebel = token(&mut state, P0, "Rebel Token");
    tap(&mut state, rebel);
    pool(&mut state, P0, &[ManaColor::R, ManaColor::W], 2);
    assert!(!activatable(&mut state, otharri, 0));

    // Neither can another player's Rebel.
    let mut state = plains();
    let otharri = put(&mut state, P0, "Otharri, Suns' Glory", Zone::Graveyard);
    token(&mut state, P1, "Rebel Token");
    pool(&mut state, P0, &[ManaColor::R, ManaColor::W], 2);
    assert!(!activatable(&mut state, otharri, 0));

    // Three mana is not enough.
    let mut state = plains();
    let otharri = put(&mut state, P0, "Otharri, Suns' Glory", Zone::Graveyard);
    token(&mut state, P0, "Rebel Token");
    pool(&mut state, P0, &[ManaColor::R, ManaColor::W], 1);
    assert!(!activatable(&mut state, otharri, 0));

    // It works only from the graveyard.
    let mut state = plains();
    let otharri = put(&mut state, P0, "Otharri, Suns' Glory", Zone::Battlefield);
    token(&mut state, P0, "Rebel Token");
    pool(&mut state, P0, &[ManaColor::R, ManaColor::W], 2);
    assert!(!activatable(&mut state, otharri, 0));
}

// ---- Public sessions -----------------------------------------------------------------

#[test]
fn c5b_decks_finish_and_replay_through_public_sessions_both_seats() {
    let ramp_heavy = deck(&[
        ("Forest", 8),
        ("Plains", 5),
        ("Mountain", 5),
        ("Sol Ring", 4),
        ("Mind Stone", 4),
        ("Llanowar Elves", 4),
        ("Worldspine Wurm", 4),
        ("Myr Battlesphere", 4),
        ("Mole Man, Moloid Master", 3),
        ("Torsten, Founder of Benalia", 4),
        ("Titania, Protector of Argoth", 4),
        ("Otharri, Suns' Glory", 4),
        ("Thraben Inspector", 4),
        ("Lightning Bolt", 3),
    ]);
    let tempo = deck(&[
        ("Forest", 7),
        ("Plains", 6),
        ("Mountain", 4),
        ("Sol Ring", 4),
        ("Mind Stone", 3),
        ("Llanowar Elves", 4),
        ("Worldspine Wurm", 3),
        ("Myr Battlesphere", 4),
        ("Mole Man, Moloid Master", 4),
        ("Torsten, Founder of Benalia", 3),
        ("Titania, Protector of Argoth", 3),
        ("Otharri, Suns' Glory", 4),
        ("Thraben Inspector", 4),
        ("Shock", 3),
        ("Lightning Bolt", 4),
    ]);

    // Worldspine Wurm costs eleven: a deck of fast mana gets it cast.
    let wurm_ramp = deck(&[
        ("Forest", 16),
        ("Ancient Tomb", 4),
        ("Sol Ring", 4),
        ("Mana Crypt", 4),
        ("Mana Vault", 4),
        ("Grim Monolith", 4),
        ("Basalt Monolith", 4),
        ("Mind Stone", 4),
        ("Llanowar Elves", 4),
        ("Birds of Paradise", 4),
        ("Worldspine Wurm", 4),
        ("Myr Battlesphere", 4),
    ]);

    let mut casts = std::collections::BTreeMap::<u16, usize>::new();
    for (pair, first_seed) in [
        ([ramp_heavy.clone(), tempo.clone()], 0x4335_4200_u64),
        ([tempo.clone(), ramp_heavy], 0x4335_4210),
        ([wurm_ramp.clone(), tempo.clone()], 0x4335_4220),
        ([tempo, wurm_ramp], 0x4335_4230),
    ] {
        for seed in first_seed..first_seed + 3 {
            for policy in [Policy::Ranked, Policy::Random(seed + 0x100)] {
                let game = play_observed(pair.clone(), None, seed, policy, &mut |_, _| {});
                let replay = play_observed(pair.clone(), None, seed, policy, &mut |_, _| {});
                assert_eq!(game.transcript_sha256, replay.transcript_sha256);
                for seat in &game.cast_cards {
                    for (&card, &count) in seat {
                        *casts.entry(card).or_default() += count;
                    }
                }
            }
        }
    }
    for name in C5B_CARDS {
        assert!(
            casts.get(&id(name)).copied().unwrap_or(0) > 0,
            "{name} was never cast"
        );
    }
}
