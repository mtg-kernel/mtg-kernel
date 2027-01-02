//! Vintage Cube wave C5c: native rules and public-session tests for the
//! reanimation spells and enchantments, a sweeper and a land.
#![cfg(feature = "eternal-fixtures")]
#![allow(dead_code)]

use crate::eternal_catalog_v1::{play_observed, Policy};
use mtg_kernel::card_def::{
    card_id_by_name, CardCapability, CardDef, CardType, Keywords, Subtype, CARD_DEFS,
};
use mtg_kernel::engine::{self, Action, Decision, OptionalCostChoice};
use mtg_kernel::event::{self, ProposedEvent};
use mtg_kernel::ids::{ObjectId, PlayerId};
use mtg_kernel::limited_session_v1::{CustomCardCountV1, CustomDeckV1};
use mtg_kernel::mana::{ManaColor, Pip};
use mtg_kernel::state::{
    AbilitySourceContractV4, GameObject, GameState, ObjectStateV4, StackItemKind, Step, Target,
    Zone,
};
use serde_json::Value;
use std::collections::BTreeMap;

const P0: PlayerId = PlayerId::P0;
const P1: PlayerId = PlayerId::P1;

const C5C_CARDS: [&str; 6] = [
    "Corpse Dance",
    "Necromancy",
    "Recurring Nightmare",
    "Aang's Iceberg",
    "Shifting Woodland",
    "Sunfall",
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
        0x4355_4245_0000 + 0x3563,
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
fn c5c_cards_are_full() {
    for name in C5C_CARDS {
        let card = def(name);
        assert_eq!(card.capability, CardCapability::Full, "{name}");
        assert!(card.is_executable(), "{name}");
    }
}

#[test]
fn c5c_cards_have_their_printed_characteristics() {
    let colored = Pip::Colored;
    let (w, b) = (ManaColor::W, ManaColor::B);
    for (name, card_type, generic, pips, color) in [
        ("Corpse Dance", CardType::Instant, 2, vec![colored(b)], b),
        ("Necromancy", CardType::Enchantment, 2, vec![colored(b)], b),
        (
            "Recurring Nightmare",
            CardType::Enchantment,
            2,
            vec![colored(b)],
            b,
        ),
        (
            "Aang's Iceberg",
            CardType::Enchantment,
            2,
            vec![colored(w)],
            w,
        ),
        (
            "Sunfall",
            CardType::Sorcery,
            3,
            vec![colored(w), colored(w)],
            w,
        ),
    ] {
        let card = def(name);
        assert_eq!(card.types, &[card_type], "{name}");
        assert_eq!(card.cost.generic, generic, "{name}");
        assert_eq!(card.cost.x_count, 0, "{name}");
        assert_eq!(card.cost.pips.len(), pips.len(), "{name}");
        for pip in &pips {
            assert!(card.cost.pips.contains(pip), "{name} lacks {pip:?}");
        }
        assert_eq!(
            usize::from(card.mana_value),
            usize::from(generic) + pips.len(),
            "{name}"
        );
        assert_eq!(card.colors.len(), 1, "{name}");
        assert!(card.colors.contains(&color), "{name} is {color:?}");
        assert!(card.subtypes.is_empty(), "{name}: Necromancy is no Aura");
        assert!(card.supertypes.is_empty(), "{name}");
        assert!(card.power.is_none() && card.toughness.is_none(), "{name}");
        assert!(!card.is_land && !card.is_token, "{name}");
    }

    // Shifting Woodland: a land with no cost, color or subtype, and its one
    // activated ability (the delirium copy).
    let woodland = def("Shifting Woodland");
    assert_eq!(woodland.types, &[CardType::Land]);
    assert!(woodland.is_land && !woodland.is_token);
    assert!(woodland.colors.is_empty());
    assert!(woodland.subtypes.is_empty(), "it is not a Forest itself");
    assert_eq!(woodland.mana_value, 0);
    assert_eq!(woodland.activated_abilities.len(), 1);

    // Flash: Necromancy is cast as though it had flash; the Iceberg has it.
    for (name, flash) in [
        ("Aang's Iceberg", true),
        ("Necromancy", true),
        ("Corpse Dance", false),
        ("Recurring Nightmare", false),
        ("Sunfall", false),
        ("Shifting Woodland", false),
    ] {
        assert_eq!(def(name).keywords.has(Keywords::FLASH), flash, "{name}");
        assert!(!def(name).keywords.has(Keywords::HASTE), "{name}");
    }

    // Buyback {2} is the one optional additional cost.
    let dance = def("Corpse Dance");
    let kicker = dance.kicker_cost.as_ref().expect("buyback {2}");
    assert_eq!((kicker.generic, kicker.pips.len()), (2, 0));
    for name in [
        "Necromancy",
        "Recurring Nightmare",
        "Aang's Iceberg",
        "Sunfall",
    ] {
        assert!(def(name).kicker_cost.is_none(), "{name}");
    }

    // Recurring Nightmare's one ability, and the Iceberg's four waterbend
    // payments (none to three permanents tapped to help).
    assert_eq!(def("Recurring Nightmare").activated_abilities.len(), 1);
    assert!(def("Recurring Nightmare").activated_abilities[0].sorcery_speed_only);
    assert_eq!(def("Aang's Iceberg").activated_abilities.len(), 4);
}

// ---- Helpers of this wave --------------------------------------------------------

/// Settles, answering a buyback (kicker) offer with `kicked`.
fn settle_kicked(state: &mut GameState, kicked: bool) {
    settle_with(state, |_, decision| match decision {
        Decision::ChooseKicker { .. } => Action::ChooseKicker(kicked),
        other => first_answer(other),
    });
}

/// Settles, declining every "up to one" target.
fn settle_declining_targets(state: &mut GameState) {
    settle_with(state, |_, decision| match decision {
        Decision::ChooseTargets {
            can_finish: true, ..
        } => Action::FinishEffectSelection,
        other => first_answer(other),
    });
}

/// Finishes the pending activation: each cost choice takes the first of
/// `prefer` that is offered (else the first candidate), and the ability is on
/// the stack with its costs paid once priority comes back.
fn finish_activation(state: &mut GameState, prefer: &[ObjectId]) {
    for _ in 0..20 {
        match next(state) {
            Decision::ChooseCostTargets { candidates, .. } => {
                let pick = prefer
                    .iter()
                    .copied()
                    .find(|object| candidates.contains(object))
                    .unwrap_or(candidates[0]);
                act(state, Action::ChooseCostTarget(pick));
            }
            Decision::CastSpellOrPass { .. } => return,
            other => panic!("unexpected choice: {other:?}"),
        }
    }
    panic!("the activation never finished");
}

fn graveyard_of(state: &GameState, player: PlayerId) -> &[ObjectId] {
    &state.players[player.index()].graveyard
}

fn gone_from_the_battlefield(state: &GameState, object: ObjectId) -> bool {
    state
        .objects
        .try_get(object)
        .is_none_or(|live| live.zone != Zone::Battlefield)
}

/// The targets on offer for `source`'s ability 0.
fn ability_targets(state: &GameState, source: ObjectId) -> Vec<Target> {
    let mut probe = state.clone();
    assert!(activatable(&mut probe, source, 0));
    act(&mut probe, Action::ActivateAbility(source, 0));
    match next(&mut probe) {
        Decision::ChooseTargets { legal_targets, .. } => legal_targets,
        other => panic!("expected targets, got {other:?}"),
    }
}

// ---- Sunfall -------------------------------------------------------------------------

#[test]
fn sunfall_exiles_every_creature_and_incubates_for_the_number_exiled() {
    let mut state = plains();
    let elves = put(&mut state, P0, "Llanowar Elves", Zone::Battlefield);
    let pup = put(&mut state, P1, "Jackal Pup", Zone::Battlefield);
    // An indestructible creature is exiled all the same.
    let angel = put(&mut state, P1, "Darksteel Angel", Zone::Battlefield);
    let servo = token(&mut state, P1, "Servo Token");
    let stone = put(&mut state, P0, "Mind Stone", Zone::Battlefield);
    let sunfall = put(&mut state, P0, "Sunfall", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::W, ManaColor::W], 3);
    cast(&mut state, sunfall, &[]);
    settled(&mut state);

    for creature in [elves, pup, angel] {
        assert_eq!(zone(&state, creature), Zone::Exile);
    }
    assert!(
        gone_from_the_battlefield(&state, servo),
        "a token counts too"
    );
    assert_eq!(zone(&state, stone), Zone::Battlefield, "not a creature");
    assert_eq!(graveyard_of(&state, P0), &[sunfall], "nothing died");
    assert!(graveyard_of(&state, P1).is_empty(), "nothing died");
    // Four creatures were exiled: an Incubator with four counters, under the
    // controller of Sunfall.
    let incubators = named(&state, P0, "Incubator Token");
    assert_eq!(incubators.len(), 1);
    assert_eq!(state.objects.get(incubators[0]).counters.plus1_plus1, 4);
    assert!(named(&state, P1, "Incubator Token").is_empty());
}

#[test]
fn sunfall_with_no_creatures_still_incubates_an_empty_incubator() {
    let mut state = plains();
    let sunfall = put(&mut state, P0, "Sunfall", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::W, ManaColor::W], 3);
    cast(&mut state, sunfall, &[]);
    settled(&mut state);
    let incubators = named(&state, P0, "Incubator Token");
    assert_eq!(incubators.len(), 1, "X is 0, and the Incubator still comes");
    let incubator = incubators[0];
    assert_eq!(state.objects.get(incubator).counters.plus1_plus1, 0);
    assert!(!engine::object_has_type(
        &state,
        incubator,
        CardType::Creature
    ));

    // It can transform into a 0/0 artifact creature, which dies.
    pool(&mut state, P0, &[], 2);
    activate(&mut state, incubator, 0, &[]);
    settled(&mut state);
    assert!(gone_from_the_battlefield(&state, incubator));
}

#[test]
fn sunfall_leaves_noncreature_permanents_and_lands_alone() {
    let mut state = plains();
    let land = put(&mut state, P0, "Plains", Zone::Battlefield);
    let stone = put(&mut state, P1, "Mind Stone", Zone::Battlefield);
    let nightmare = put(&mut state, P1, "Recurring Nightmare", Zone::Battlefield);
    let elves = put(&mut state, P1, "Llanowar Elves", Zone::Battlefield);
    let sunfall = put(&mut state, P0, "Sunfall", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::W, ManaColor::W], 3);
    cast(&mut state, sunfall, &[]);
    settled(&mut state);
    for kept in [land, stone, nightmare] {
        assert_eq!(zone(&state, kept), Zone::Battlefield);
    }
    assert_eq!(zone(&state, elves), Zone::Exile);
    let incubators = named(&state, P0, "Incubator Token");
    assert_eq!(state.objects.get(incubators[0]).counters.plus1_plus1, 1);
}

// ---- Corpse Dance --------------------------------------------------------------------

#[test]
fn corpse_dance_returns_the_top_creature_card_with_haste_and_exiles_it_at_the_end_step() {
    let mut state = plains();
    let angler = put(&mut state, P0, "Gurmag Angler", Zone::Graveyard);
    let elves = put(&mut state, P0, "Llanowar Elves", Zone::Graveyard);
    put(&mut state, P0, "Island", Zone::Graveyard);
    let dance = put(&mut state, P0, "Corpse Dance", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::B], 2);
    cast(&mut state, dance, &[]);
    settled(&mut state);
    assert_eq!(
        zone(&state, elves),
        Zone::Battlefield,
        "the top creature card"
    );
    assert_eq!(state.objects.get(elves).controller, P0);
    assert_eq!(zone(&state, angler), Zone::Graveyard, "only the top one");
    assert!(keyword(&state, elves, Keywords::HASTE));
    assert_eq!(zone(&state, dance), Zone::Graveyard, "no buyback was paid");

    // Exiled at the beginning of the next end step, not before.
    pass_until(&mut state, |state| state.step == Step::End);
    assert_eq!(zone(&state, elves), Zone::Battlefield);
    pass_until(&mut state, |state| state.active_player == P1);
    assert_eq!(zone(&state, elves), Zone::Exile);
    assert_eq!(zone(&state, angler), Zone::Graveyard);
}

#[test]
fn corpse_dance_haste_lets_the_creature_attack_the_turn_it_returns() {
    let mut state = plains();
    let pup = put(&mut state, P0, "Jackal Pup", Zone::Graveyard);
    let dance = put(&mut state, P0, "Corpse Dance", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::B], 2);
    cast(&mut state, dance, &[]);
    settled(&mut state);
    attack_with(&mut state, vec![pup], |_, _| None);
    assert_eq!(life(&state, P1), 18);
    pass_until(&mut state, |state| state.active_player == P1);
    assert_eq!(zone(&state, pup), Zone::Exile);
}

#[test]
fn corpse_dance_with_no_creature_card_does_nothing() {
    let mut state = plains();
    let island = put(&mut state, P0, "Island", Zone::Graveyard);
    let dance = put(&mut state, P0, "Corpse Dance", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::B], 2);
    cast(&mut state, dance, &[]);
    // Three mana cannot also pay buyback, so it is not offered.
    settled(&mut state);
    assert_eq!(zone(&state, dance), Zone::Graveyard);
    assert_eq!(zone(&state, island), Zone::Graveyard);
    assert!(state.players[0].battlefield.is_empty());
}

#[test]
fn corpse_dance_buyback_returns_the_spell_to_hand_even_with_no_creature_card() {
    let mut state = plains();
    let island = put(&mut state, P0, "Island", Zone::Graveyard);
    let dance = put(&mut state, P0, "Corpse Dance", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::B], 4);
    cast(&mut state, dance, &[]);
    settle_kicked(&mut state, true);
    assert_eq!(zone(&state, dance), Zone::Hand, "bought back");
    assert!(hand_contains(&state, P0, dance));
    assert_eq!(zone(&state, island), Zone::Graveyard);
    assert!(state.players[0].battlefield.is_empty());
    assert_eq!(mana(&state, P0, ManaColor::B), 0, "all five mana paid");
}

#[test]
fn corpse_dance_buyback_can_be_declined_and_then_the_spell_goes_to_the_graveyard() {
    let mut state = plains();
    let pup = put(&mut state, P0, "Jackal Pup", Zone::Graveyard);
    let dance = put(&mut state, P0, "Corpse Dance", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::B], 4);
    cast(&mut state, dance, &[]);
    match settle(&mut state) {
        Some(Decision::ChooseKicker { .. }) => act(&mut state, Action::ChooseKicker(false)),
        other => panic!("expected the buyback offer, got {other:?}"),
    }
    settled(&mut state);
    assert_eq!(zone(&state, dance), Zone::Graveyard);
    assert_eq!(zone(&state, pup), Zone::Battlefield);
}

#[test]
fn corpse_dance_buyback_with_a_creature_returns_both_and_the_spell_can_be_cast_again() {
    let mut state = plains();
    let elves = put(&mut state, P0, "Llanowar Elves", Zone::Graveyard);
    let dance = put(&mut state, P0, "Corpse Dance", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::B], 4);
    cast(&mut state, dance, &[]);
    settle_kicked(&mut state, true);
    assert_eq!(zone(&state, elves), Zone::Battlefield);
    assert_eq!(zone(&state, dance), Zone::Hand);

    // Cast again without buyback: no creature card is left to return, and the
    // spell now goes to the graveyard.
    pool(&mut state, P0, &[ManaColor::B], 2);
    cast(&mut state, dance, &[]);
    settle_kicked(&mut state, false);
    assert_eq!(zone(&state, dance), Zone::Graveyard);
    assert_eq!(zone(&state, elves), Zone::Battlefield);
}

#[test]
fn corpse_dance_countered_with_buyback_paid_goes_to_the_graveyard() {
    let mut state = plains();
    let pup = put(&mut state, P0, "Jackal Pup", Zone::Graveyard);
    let dance = put(&mut state, P0, "Corpse Dance", Zone::Hand);
    let counterspell = put(&mut state, P1, "Counterspell", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::B], 4);
    assert!(castable(&mut state, dance));
    act(&mut state, Action::CastSpell(dance));
    match next(&mut state) {
        Decision::ChooseKicker { .. } => act(&mut state, Action::ChooseKicker(true)),
        other => panic!("expected the buyback offer, got {other:?}"),
    }
    assert!(matches!(
        next(&mut state),
        Decision::CastSpellOrPass { player: P0, .. }
    ));
    act(&mut state, Action::Pass);
    pool(&mut state, P1, &[ManaColor::U, ManaColor::U], 0);
    cast(&mut state, counterspell, &[Target::Object(dance)]);
    settled(&mut state);
    assert_eq!(
        zone(&state, dance),
        Zone::Graveyard,
        "countered, not bought back"
    );
    assert_eq!(zone(&state, pup), Zone::Graveyard, "nothing returned");
}

#[test]
fn corpse_dance_cast_in_an_end_step_exiles_at_the_following_end_step() {
    let mut state = plains();
    state.step = Step::End;
    let pup = put(&mut state, P0, "Jackal Pup", Zone::Graveyard);
    let dance = put(&mut state, P0, "Corpse Dance", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::B], 2);
    cast(&mut state, dance, &[]);
    settled(&mut state);
    assert_eq!(zone(&state, pup), Zone::Battlefield);
    // This turn's end step has begun already: the next one is the opponent's.
    pass_until(&mut state, |state| {
        state.active_player == P1 && state.step == Step::Main1
    });
    assert_eq!(zone(&state, pup), Zone::Battlefield);
    pass_until(&mut state, |state| state.active_player == P0);
    assert_eq!(zone(&state, pup), Zone::Exile);
}

// ---- Necromancy ----------------------------------------------------------------------

#[test]
fn necromancy_returns_a_creature_from_any_graveyard_attached_and_it_stays() {
    let mut state = plains();
    let angler = put(&mut state, P1, "Gurmag Angler", Zone::Graveyard);
    let pup = put(&mut state, P0, "Jackal Pup", Zone::Graveyard);
    let necromancy = put(&mut state, P0, "Necromancy", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::B], 2);
    cast(&mut state, necromancy, &[]);
    settle_with(&mut state, |_, decision| match decision {
        Decision::ChooseTargets { legal_targets, .. } => {
            assert!(legal_targets.contains(&Target::Object(angler)), "theirs");
            assert!(legal_targets.contains(&Target::Object(pup)), "mine");
            Action::ChooseTarget(Target::Object(angler))
        }
        other => first_answer(other),
    });
    assert_eq!(zone(&state, necromancy), Zone::Battlefield);
    assert_eq!(zone(&state, angler), Zone::Battlefield);
    assert_eq!(state.objects.get(angler).controller, P0, "under my control");
    assert_eq!(zone(&state, pup), Zone::Graveyard);
    let attached = state.objects.get(necromancy).v4.attached_to;
    assert_eq!(attached.map(|link| link.object), Some(angler), "attached");
    assert!(
        engine::has_effective_subtype(&state, necromancy, mtg_kernel::card_def::Subtype::Aura),
        "it became an Aura"
    );

    // Cast in a main phase with an empty stack: it is not sacrificed.
    pass_until(&mut state, |state| state.active_player == P1);
    assert_eq!(zone(&state, necromancy), Zone::Battlefield);
    assert_eq!(zone(&state, angler), Zone::Battlefield);
}

#[test]
fn necromancy_cast_at_instant_speed_is_sacrificed_at_cleanup_taking_the_creature() {
    let mut state = plains();
    state.step = Step::End;
    let angler = put(&mut state, P0, "Gurmag Angler", Zone::Graveyard);
    let necromancy = put(&mut state, P0, "Necromancy", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::B], 2);
    cast(&mut state, necromancy, &[]);
    settle_choosing(&mut state, angler);
    assert_eq!(zone(&state, necromancy), Zone::Battlefield);
    assert_eq!(zone(&state, angler), Zone::Battlefield);
    pass_until(&mut state, |state| state.active_player == P1);
    assert_eq!(zone(&state, necromancy), Zone::Graveyard, "sacrificed");
    assert_eq!(zone(&state, angler), Zone::Graveyard, "its creature too");
}

#[test]
fn cleanup_rechecks_hand_after_drawing_in_response_to_necromancy() {
    let mut state = plains();
    state.step = Step::End;
    let angler = put(&mut state, P0, "Gurmag Angler", Zone::Graveyard);
    let necromancy = put(&mut state, P0, "Necromancy", Zone::Hand);
    let recall = put(&mut state, P0, "Ancestral Recall", Zone::Hand);
    put(&mut state, P0, "Island", Zone::Battlefield);
    for _ in 0..5 {
        put(&mut state, P0, "Plains", Zone::Hand);
    }
    pool(&mut state, P0, &[ManaColor::B], 2);
    cast(&mut state, necromancy, &[]);
    settle_choosing(&mut state, angler);
    assert_eq!(state.players[0].hand.len(), 6);
    act(&mut state, Action::Pass);
    act(&mut state, Action::Pass);
    assert!(matches!(
        next(&mut state),
        Decision::CastSpellOrPass { player: P0, .. }
    ));
    assert_eq!(state.step, Step::Cleanup);
    assert_eq!(state.stack.last().unwrap().source, necromancy);
    cast(&mut state, recall, &[Target::Player(P0)]);
    settled(&mut state);
    assert_eq!(zone(&state, angler), Zone::Graveyard);
    assert_eq!(state.players[0].hand.len(), 8);
    act(&mut state, Action::Pass);
    act(&mut state, Action::Pass);
    let Decision::Discard {
        player: P0,
        count: 1,
        choices,
    } = next(&mut state)
    else {
        panic!("expected another cleanup step for P0")
    };
    assert_eq!(state.step, Step::Cleanup);
    act(&mut state, Action::Discard(vec![choices[0]]));
    pass_until(&mut state, |s| s.active_player == P1);
    assert_eq!(state.players[0].hand.len(), 7);
}

#[test]
fn necromancy_leaving_the_battlefield_makes_that_creatures_controller_sacrifice_it() {
    let mut state = plains();
    let angler = put(&mut state, P1, "Gurmag Angler", Zone::Graveyard);
    let necromancy = put(&mut state, P0, "Necromancy", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::B], 2);
    cast(&mut state, necromancy, &[]);
    settle_choosing(&mut state, angler);
    assert_eq!(zone(&state, angler), Zone::Battlefield);
    event::propose_and_commit(
        &mut state,
        ProposedEvent::zone_change(necromancy, Zone::Graveyard),
    );
    settled(&mut state);
    assert_eq!(zone(&state, angler), Zone::Graveyard);
    assert!(graveyard_of(&state, P1).contains(&angler), "to its owner");
}

#[test]
fn necromancy_goes_to_the_graveyard_when_its_creature_leaves_as_an_unattached_aura() {
    let mut state = plains();
    let angler = put(&mut state, P1, "Gurmag Angler", Zone::Graveyard);
    let necromancy = put(&mut state, P0, "Necromancy", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::B], 2);
    cast(&mut state, necromancy, &[]);
    settle_choosing(&mut state, angler);
    event::propose_and_commit(&mut state, ProposedEvent::zone_change(angler, Zone::Exile));
    settled(&mut state);
    assert_eq!(zone(&state, angler), Zone::Exile);
    assert_eq!(zone(&state, necromancy), Zone::Graveyard);
}

#[test]
fn necromancy_with_a_vanished_target_stays_as_an_enchantment_and_with_no_target_does_nothing() {
    let mut state = plains();
    let angler = put(&mut state, P1, "Gurmag Angler", Zone::Graveyard);
    let pup = put(&mut state, P0, "Jackal Pup", Zone::Graveyard);
    let necromancy = put(&mut state, P0, "Necromancy", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::B], 2);
    cast(&mut state, necromancy, &[]);
    match settle(&mut state) {
        Some(Decision::ChooseTargets { .. }) => {
            act(&mut state, Action::ChooseTarget(Target::Object(angler)));
        }
        other => panic!("expected the trigger's target, got {other:?}"),
    }
    assert!(matches!(
        next(&mut state),
        Decision::CastSpellOrPass { player: P0, .. }
    ));
    // The card is exiled in response: the trigger finds no legal target.
    event::propose_and_commit(&mut state, ProposedEvent::zone_change(angler, Zone::Exile));
    settled(&mut state);
    assert_eq!(zone(&state, angler), Zone::Exile);
    assert_eq!(zone(&state, pup), Zone::Graveyard, "nothing else returned");
    assert_eq!(zone(&state, necromancy), Zone::Battlefield);
    assert!(state.objects.get(necromancy).v4.attached_to.is_none());
    assert!(!engine::has_effective_subtype(
        &state,
        necromancy,
        mtg_kernel::card_def::Subtype::Aura
    ));
    // Not an Aura: it stays through the whole turn.
    pass_until(&mut state, |state| state.active_player == P1);
    assert_eq!(zone(&state, necromancy), Zone::Battlefield);

    // With no creature card in any graveyard there is no target to choose.
    let mut state = plains();
    put(&mut state, P1, "Island", Zone::Graveyard);
    let necromancy = put(&mut state, P0, "Necromancy", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::B], 2);
    cast(&mut state, necromancy, &[]);
    settled(&mut state);
    assert_eq!(zone(&state, necromancy), Zone::Battlefield);
    assert!(state.objects.get(necromancy).v4.attached_to.is_none());
}

#[test]
fn necromancy_leaving_before_its_trigger_resolves_returns_nothing() {
    let mut state = plains();
    let angler = put(&mut state, P1, "Gurmag Angler", Zone::Graveyard);
    let pup = put(&mut state, P0, "Jackal Pup", Zone::Graveyard);
    let necromancy = put(&mut state, P0, "Necromancy", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::B], 2);
    cast(&mut state, necromancy, &[]);
    match settle(&mut state) {
        Some(Decision::ChooseTargets { .. }) => {
            act(&mut state, Action::ChooseTarget(Target::Object(angler)));
        }
        other => panic!("expected the trigger's target, got {other:?}"),
    }
    assert!(matches!(
        next(&mut state),
        Decision::CastSpellOrPass { player: P0, .. }
    ));
    // "If it's on the battlefield": it is gone, so the ability does nothing.
    event::propose_and_commit(
        &mut state,
        ProposedEvent::zone_change(necromancy, Zone::Graveyard),
    );
    settled(&mut state);
    assert_eq!(zone(&state, necromancy), Zone::Graveyard);
    assert_eq!(zone(&state, angler), Zone::Graveyard);
    assert_eq!(zone(&state, pup), Zone::Graveyard);
}

// ---- Recurring Nightmare ------------------------------------------------------------

#[test]
fn recurring_nightmare_sacrifices_a_creature_and_returns_itself_as_costs() {
    let mut state = plains();
    let nightmare = put(&mut state, P0, "Recurring Nightmare", Zone::Battlefield);
    let pup = put(&mut state, P0, "Jackal Pup", Zone::Battlefield);
    let elves = put(&mut state, P0, "Llanowar Elves", Zone::Battlefield);
    let angler = put(&mut state, P0, "Gurmag Angler", Zone::Graveyard);
    activate(&mut state, nightmare, 0, &[Target::Object(angler)]);
    finish_activation(&mut state, &[pup]);
    // Both costs are paid with the ability on the stack.
    assert_eq!(zone(&state, nightmare), Zone::Hand);
    assert!(hand_contains(&state, P0, nightmare));
    assert_eq!(zone(&state, pup), Zone::Graveyard);
    assert_eq!(zone(&state, elves), Zone::Battlefield, "the other creature");
    settled(&mut state);
    assert_eq!(zone(&state, angler), Zone::Battlefield);
    assert_eq!(state.objects.get(angler).controller, P0);
}

#[test]
fn recurring_nightmare_targets_only_creature_cards_in_its_controllers_graveyard() {
    let mut state = plains();
    let nightmare = put(&mut state, P0, "Recurring Nightmare", Zone::Battlefield);
    put(&mut state, P0, "Jackal Pup", Zone::Battlefield);
    // The target is chosen before the sacrifice, so with no creature card in
    // the graveyard yet there is nothing to target.
    put(&mut state, P0, "Island", Zone::Graveyard);
    assert!(!activatable(&mut state, nightmare, 0));
    // Only a creature card in the controller's own graveyard is a target.
    let theirs = put(&mut state, P1, "Gurmag Angler", Zone::Graveyard);
    assert!(!activatable(&mut state, nightmare, 0), "their graveyard");
    let angler = put(&mut state, P0, "Gurmag Angler", Zone::Graveyard);
    let elves = put(&mut state, P0, "Llanowar Elves", Zone::Graveyard);
    let targets = ability_targets(&state, nightmare);
    assert!(targets.contains(&Target::Object(angler)));
    assert!(targets.contains(&Target::Object(elves)));
    assert!(!targets.contains(&Target::Object(theirs)));
}

#[test]
fn recurring_nightmare_needs_a_creature_to_sacrifice() {
    let mut state = plains();
    let nightmare = put(&mut state, P0, "Recurring Nightmare", Zone::Battlefield);
    put(&mut state, P0, "Gurmag Angler", Zone::Graveyard);
    put(&mut state, P0, "Mind Stone", Zone::Battlefield);
    assert!(!activatable(&mut state, nightmare, 0), "no creature");
    // The opponent's creature cannot be sacrificed.
    put(&mut state, P1, "Jackal Pup", Zone::Battlefield);
    assert!(!activatable(&mut state, nightmare, 0), "theirs");
    put(&mut state, P0, "Jackal Pup", Zone::Battlefield);
    assert!(activatable(&mut state, nightmare, 0));
}

#[test]
fn recurring_nightmare_cannot_be_the_creature_it_sacrifices() {
    // Opalescence: "Each other non-Aura enchantment is a creature." The
    // Nightmare can't pay both of its costs with itself.
    let mut state = plains();
    let nightmare = put(&mut state, P0, "Recurring Nightmare", Zone::Battlefield);
    put(&mut state, P0, "Gurmag Angler", Zone::Graveyard);
    let opalescence = put(&mut state, P0, "Opalescence", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::W, ManaColor::W], 2);
    cast(&mut state, opalescence, &[]);
    settled(&mut state);
    assert_eq!(zone(&state, opalescence), Zone::Battlefield);
    assert!(engine::object_has_type(
        &state,
        nightmare,
        CardType::Creature
    ));
    assert!(
        !activatable(&mut state, nightmare, 0),
        "itself is the only creature"
    );
    put(&mut state, P0, "Jackal Pup", Zone::Battlefield);
    assert!(activatable(&mut state, nightmare, 0));
}

#[test]
fn necromancy_stops_being_an_opalescence_creature_once_it_is_an_aura() {
    // Opalescence animates each other non-Aura enchantment. Necromancy enters
    // as one, then its entry trigger makes it an Aura: no longer a creature.
    let mut state = plains();
    let opalescence = put(&mut state, P0, "Opalescence", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::W, ManaColor::W], 2);
    cast(&mut state, opalescence, &[]);
    settled(&mut state);
    assert_eq!(zone(&state, opalescence), Zone::Battlefield);
    let angler = put(&mut state, P1, "Gurmag Angler", Zone::Graveyard);
    let necromancy = put(&mut state, P0, "Necromancy", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::B], 2);
    cast(&mut state, necromancy, &[]);
    settle_with(&mut state, |_, decision| match decision {
        Decision::ChooseTargets { .. } => Action::ChooseTarget(Target::Object(angler)),
        other => first_answer(other),
    });
    assert_eq!(zone(&state, necromancy), Zone::Battlefield);
    assert_eq!(zone(&state, angler), Zone::Battlefield);
    assert_eq!(
        state
            .objects
            .get(necromancy)
            .v4
            .attached_to
            .map(|link| link.object),
        Some(angler)
    );
    assert!(engine::has_effective_subtype(
        &state,
        necromancy,
        mtg_kernel::card_def::Subtype::Aura
    ));
    assert!(
        !engine::object_has_type(&state, necromancy, CardType::Creature),
        "an Aura is not animated by Opalescence"
    );
}

#[test]
fn recurring_nightmare_is_back_in_hand_even_if_its_target_vanishes() {
    let mut state = plains();
    let nightmare = put(&mut state, P0, "Recurring Nightmare", Zone::Battlefield);
    let pup = put(&mut state, P0, "Jackal Pup", Zone::Battlefield);
    let angler = put(&mut state, P0, "Gurmag Angler", Zone::Graveyard);
    activate(&mut state, nightmare, 0, &[Target::Object(angler)]);
    finish_activation(&mut state, &[pup]);
    event::propose_and_commit(&mut state, ProposedEvent::zone_change(angler, Zone::Exile));
    settled(&mut state);
    assert_eq!(zone(&state, angler), Zone::Exile);
    assert_eq!(zone(&state, nightmare), Zone::Hand, "already returned");
    assert_eq!(zone(&state, pup), Zone::Graveyard, "already sacrificed");
}

#[test]
fn recurring_nightmare_activates_only_as_a_sorcery() {
    let mut state = plains();
    let nightmare = put(&mut state, P0, "Recurring Nightmare", Zone::Battlefield);
    put(&mut state, P0, "Jackal Pup", Zone::Battlefield);
    put(&mut state, P0, "Gurmag Angler", Zone::Graveyard);
    assert!(
        activatable(&mut state, nightmare, 0),
        "main phase, empty stack"
    );
    // Not with something on the stack.
    let bolt = put(&mut state, P0, "Lightning Bolt", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::R], 0);
    cast(&mut state, bolt, &[Target::Player(P1)]);
    assert!(
        !activatable(&mut state, nightmare, 0),
        "the stack is not empty"
    );
    settled(&mut state);
    assert!(activatable(&mut state, nightmare, 0));
    // Not in another step.
    state.step = Step::BeginCombat;
    assert!(
        !activatable(&mut state, nightmare, 0),
        "beginning of combat"
    );
    state.step = Step::End;
    assert!(!activatable(&mut state, nightmare, 0), "end step");
}

// ---- Aang's Iceberg ------------------------------------------------------------------

/// P0 casts the Iceberg at instant speed, exiling the opponent's Jackal Pup.
fn iceberg_exiling_a_pup(state: &mut GameState) -> (ObjectId, ObjectId) {
    state.step = Step::End;
    let pup = put(state, P1, "Jackal Pup", Zone::Battlefield);
    let iceberg = put(state, P0, "Aang's Iceberg", Zone::Hand);
    pool(state, P0, &[ManaColor::W], 2);
    cast(state, iceberg, &[]);
    settle_choosing(state, pup);
    (iceberg, pup)
}

#[test]
fn aangs_iceberg_has_flash_and_exiles_up_to_one_other_nonland_permanent_until_it_leaves() {
    let mut state = plains();
    let land = put(&mut state, P1, "Plains", Zone::Battlefield);
    let elves = put(&mut state, P0, "Llanowar Elves", Zone::Battlefield);
    state.step = Step::End;
    let pup = put(&mut state, P1, "Jackal Pup", Zone::Battlefield);
    let iceberg = put(&mut state, P0, "Aang's Iceberg", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::W], 2);
    cast(&mut state, iceberg, &[]);
    settle_with(&mut state, |_, decision| match decision {
        Decision::ChooseTargets {
            legal_targets,
            can_finish,
            ..
        } => {
            assert!(can_finish, "up to one target");
            assert!(legal_targets.contains(&Target::Object(pup)));
            assert!(
                legal_targets.contains(&Target::Object(elves)),
                "any controller"
            );
            assert!(!legal_targets.contains(&Target::Object(land)), "a nonland");
            assert!(
                !legal_targets.contains(&Target::Object(iceberg)),
                "an other permanent"
            );
            Action::ChooseTarget(Target::Object(pup))
        }
        other => first_answer(other),
    });
    assert_eq!(zone(&state, iceberg), Zone::Battlefield);
    assert_eq!(zone(&state, pup), Zone::Exile);
    assert_eq!(zone(&state, elves), Zone::Battlefield);
    // It returns, under its owner's control, as the Iceberg leaves.
    event::propose_and_commit(
        &mut state,
        ProposedEvent::zone_change(iceberg, Zone::Graveyard),
    );
    settled(&mut state);
    assert_eq!(zone(&state, pup), Zone::Battlefield);
    assert_eq!(state.objects.get(pup).controller, P1);
}

#[test]
fn aangs_iceberg_may_choose_no_target_and_exiles_a_token_for_good() {
    let mut state = plains();
    let pup = put(&mut state, P1, "Jackal Pup", Zone::Battlefield);
    let iceberg = put(&mut state, P0, "Aang's Iceberg", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::W], 2);
    cast(&mut state, iceberg, &[]);
    settle_declining_targets(&mut state);
    assert_eq!(zone(&state, iceberg), Zone::Battlefield);
    assert_eq!(zone(&state, pup), Zone::Battlefield, "nothing exiled");

    // An exiled token ceases to exist and does not come back.
    let mut state = plains();
    let servo = token(&mut state, P1, "Servo Token");
    let iceberg = put(&mut state, P0, "Aang's Iceberg", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::W], 2);
    cast(&mut state, iceberg, &[]);
    settle_choosing(&mut state, servo);
    assert!(gone_from_the_battlefield(&state, servo));
    event::propose_and_commit(
        &mut state,
        ProposedEvent::zone_change(iceberg, Zone::Graveyard),
    );
    settled(&mut state);
    assert!(gone_from_the_battlefield(&state, servo));
    assert!(named(&state, P1, "Servo Token").is_empty());
}

#[test]
fn aangs_iceberg_waterbend_with_mana_sacrifices_it_ends_the_exile_and_scries_two() {
    let mut state = plains();
    let (iceberg, pup) = iceberg_exiling_a_pup(&mut state);
    assert_eq!(zone(&state, pup), Zone::Exile);
    pool(&mut state, P0, &[], 3);
    activate(&mut state, iceberg, 0, &[]);
    match settle(&mut state) {
        Some(Decision::ChooseEffectTargets {
            legal_targets,
            max_targets,
            ..
        }) => {
            assert_eq!(max_targets, 2, "scry 2");
            assert_eq!(legal_targets.len(), 2);
            act(&mut state, Action::FinishEffectSelection);
        }
        other => panic!("expected the scry, got {other:?}"),
    }
    settle_first(&mut state);
    assert_eq!(zone(&state, iceberg), Zone::Graveyard, "sacrificed");
    assert_eq!(zone(&state, pup), Zone::Battlefield, "the exile ended");
}

#[test]
fn aangs_iceberg_waterbend_may_tap_artifacts_and_creatures_even_summoning_sick() {
    let mut state = plains();
    let iceberg = put(&mut state, P0, "Aang's Iceberg", Zone::Battlefield);
    let elves = put(&mut state, P0, "Llanowar Elves", Zone::Battlefield);
    state.objects.get_mut(elves).summoning_sick = true;
    let stone = put(&mut state, P0, "Mind Stone", Zone::Battlefield);
    // Two helpers are not enough to pay {3} without mana.
    assert!(!activatable(&mut state, iceberg, 3));
    let pup = put(&mut state, P0, "Jackal Pup", Zone::Battlefield);
    assert!(activatable(&mut state, iceberg, 3));
    activate(&mut state, iceberg, 3, &[]);
    finish_activation(&mut state, &[elves, stone, pup]);
    for permanent in [elves, stone, pup] {
        assert!(state.objects.get(permanent).tapped, "tapped to help");
    }
    settle_first(&mut state);
    assert_eq!(zone(&state, iceberg), Zone::Graveyard);
    assert_eq!(state.players[0].mana_pool, [0; 6], "no mana was needed");
}

#[test]
fn aangs_iceberg_waterbend_pays_the_rest_with_mana() {
    let mut state = plains();
    let iceberg = put(&mut state, P0, "Aang's Iceberg", Zone::Battlefield);
    let pup = put(&mut state, P0, "Jackal Pup", Zone::Battlefield);
    let their_stone = put(&mut state, P1, "Mind Stone", Zone::Battlefield);
    // One permanent and {2}.
    pool(&mut state, P0, &[], 2);
    activate(&mut state, iceberg, 1, &[]);
    finish_activation(&mut state, &[pup]);
    assert!(state.objects.get(pup).tapped);
    assert!(!state.objects.get(their_stone).tapped, "the opponent's");
    assert_eq!(state.players[0].mana_pool, [0; 6]);
    settle_first(&mut state);
    assert_eq!(zone(&state, iceberg), Zone::Graveyard);

    // Two permanents and {1}.
    let mut state = plains();
    let iceberg = put(&mut state, P0, "Aang's Iceberg", Zone::Battlefield);
    let pup = put(&mut state, P0, "Jackal Pup", Zone::Battlefield);
    let stone = put(&mut state, P0, "Mind Stone", Zone::Battlefield);
    pool(&mut state, P0, &[], 1);
    activate(&mut state, iceberg, 2, &[]);
    finish_activation(&mut state, &[pup, stone]);
    assert!(state.objects.get(pup).tapped && state.objects.get(stone).tapped);
    assert_eq!(state.players[0].mana_pool, [0; 6]);
    settle_first(&mut state);
    assert_eq!(zone(&state, iceberg), Zone::Graveyard);
}

/// Census stop `InvalidEffectContinuation` (cube fence, 2026-11-24, game
/// 1806 shape): the only artifact to tap is a Mox, and the rest is paid with
/// floating mana and a land.
#[test]
fn aangs_iceberg_waterbend_taps_the_only_artifact_and_pays_the_rest() {
    let mut state = plains();
    let iceberg = put(&mut state, P0, "Aang's Iceberg", Zone::Battlefield);
    let mox = put(&mut state, P0, "Mox Jet", Zone::Battlefield);
    put(&mut state, P0, "Island", Zone::Battlefield);
    put(&mut state, P0, "Plains", Zone::Battlefield);
    pool(&mut state, P0, &[ManaColor::W], 0);
    assert!(activatable(&mut state, iceberg, 1));
    activate(&mut state, iceberg, 1, &[]);
    finish_activation(&mut state, &[mox]);
    assert!(state.objects.get(mox).tapped, "tapped to help");
    settle_first(&mut state);
    assert_eq!(zone(&state, iceberg), Zone::Graveyard);
}

/// A waterbend payment is offered only when some choice of its taps leaves
/// the rest payable: a mana rock that must tap for the cost cannot also pay
/// mana for it. Before the fix the payment was offered, and activating it
/// auto-chose the rock and halted at payment (census game 1806 shape).
#[test]
fn aangs_iceberg_waterbend_is_not_offered_when_its_taps_leave_the_mana_unpayable() {
    let mut state = plains();
    let iceberg = put(&mut state, P0, "Aang's Iceberg", Zone::Battlefield);
    put(&mut state, P0, "Mind Stone", Zone::Battlefield);
    put(&mut state, P0, "Plains", Zone::Battlefield);
    // {2} and one tap: the Stone is the only artifact, and the Plains alone
    // cannot pay {2}.
    assert!(!activatable(&mut state, iceberg, 1));
    // {1} and two taps: only one artifact or creature.
    assert!(!activatable(&mut state, iceberg, 2));
}

/// With a creature as well, tapping the creature leaves the Stone and the
/// Plains for {2}: only the creature is offered as the tap. Before the fix
/// the Stone was offered too, and choosing it halted at payment (census
/// choose_cost_target shape, game 9481).
#[test]
fn aangs_iceberg_waterbend_offers_only_taps_that_leave_the_rest_payable() {
    let mut state = plains();
    let iceberg = put(&mut state, P0, "Aang's Iceberg", Zone::Battlefield);
    let stone = put(&mut state, P0, "Mind Stone", Zone::Battlefield);
    put(&mut state, P0, "Plains", Zone::Battlefield);
    let pup = put(&mut state, P0, "Jackal Pup", Zone::Battlefield);
    assert!(activatable(&mut state, iceberg, 1));
    activate(&mut state, iceberg, 1, &[]);
    finish_activation(&mut state, &[stone]);
    assert!(state.objects.get(pup).tapped, "the creature helped");
    settle_first(&mut state);
    assert_eq!(zone(&state, iceberg), Zone::Graveyard);
    assert!(state.objects.get(stone).tapped, "the Stone paid mana");
}

/// Game 9481 shape: a waterbend with mana is on the stack and the Iceberg
/// activates again, tapping an artifact.
#[test]
fn aangs_iceberg_waterbend_can_be_activated_again_while_one_is_on_the_stack() {
    let mut state = plains();
    let iceberg = put(&mut state, P0, "Aang's Iceberg", Zone::Battlefield);
    let stone = put(&mut state, P0, "Mind Stone", Zone::Battlefield);
    pool(&mut state, P0, &[], 5);
    activate(&mut state, iceberg, 0, &[]);
    finish_activation(&mut state, &[]);
    assert!(activatable(&mut state, iceberg, 1));
    activate(&mut state, iceberg, 1, &[]);
    finish_activation(&mut state, &[stone]);
    assert!(state.objects.get(stone).tapped);
    settle_first(&mut state);
    assert_eq!(zone(&state, iceberg), Zone::Graveyard);
}

/// Review round 1, finding 4: under Zirda, the Dawnwaker ("abilities you
/// activate that aren't mana abilities cost {2} less", never below one mana)
/// the waterbend {3} costs {1} in all (601.2f), and a waterbend payment taps
/// at most as many permanents as there is generic mana to pay: one tap pays
/// it all, and two or three taps are not offered.
#[test]
fn aangs_iceberg_waterbend_under_zirda_costs_one_paid_by_one_tap() {
    let mut state = plains();
    let iceberg = put(&mut state, P0, "Aang's Iceberg", Zone::Battlefield);
    let zirda = put(&mut state, P0, "Zirda, the Dawnwaker", Zone::Battlefield);
    // No mana at all: one tap pays the whole {1}.
    assert!(activatable(&mut state, iceberg, 1));
    put(&mut state, P0, "Jackal Pup", Zone::Battlefield);
    put(&mut state, P0, "Jackal Pup", Zone::Battlefield);
    assert!(!activatable(&mut state, iceberg, 2), "two taps for {{1}}");
    assert!(!activatable(&mut state, iceberg, 3), "three taps for {{1}}");
    activate(&mut state, iceberg, 1, &[]);
    finish_activation(&mut state, &[zirda]);
    assert!(state.objects.get(zirda).tapped);
    settle_first(&mut state);
    assert_eq!(zone(&state, iceberg), Zone::Graveyard);
    assert_eq!(state.players[0].mana_pool, [0; 6]);
}

/// Aang's Iceberg through the schema 5 public session: a deck with Icebergs,
/// mana rocks and creatures against a red creature deck, both seats, ranked
/// and random policies; every game ends naturally. (At most two Icebergs:
/// with three, each one's entry can exile the one whose exile returned it,
/// a loop the ranked policy keeps choosing until the decision cap.)
#[test]
fn aangs_iceberg_finishes_public_sessions_both_seats() {
    let icebergs = deck(&[
        ("Plains", 16),
        ("Aang's Iceberg", 2),
        ("Mind Stone", 8),
        ("Mox Pearl", 2),
        ("Jackal Pup", 4),
        ("Mother of Runes", 4),
        ("Swords to Plowshares", 4),
    ]);
    let red = deck(&[
        ("Mountain", 17),
        ("Jackal Pup", 8),
        ("Lightning Bolt", 4),
        ("Chain Lightning", 4),
        ("Mind Stone", 4),
        ("Bonecrusher Giant", 3),
    ]);
    for (pair, first_seed) in [
        ([icebergs.clone(), red.clone()], 0x1CEB_0000_u64),
        ([red, icebergs], 0x1CEB_0010),
    ] {
        for seed in first_seed..first_seed + 4 {
            for policy in [Policy::Ranked, Policy::Random(seed + 0x100)] {
                let game = play_observed(pair.clone(), None, seed, policy, &mut |_, _| {});
                let replay = play_observed(pair.clone(), None, seed, policy, &mut |_, _| {});
                assert_eq!(game.transcript_sha256, replay.transcript_sha256);
            }
        }
    }
}

// ---- Shifting Woodland ---------------------------------------------------------------

/// Four card types in P0's graveyard: a creature, an instant, an artifact and
/// a land, in that order. Returns the creature card.
fn delirium_graveyard(state: &mut GameState) -> ObjectId {
    let angler = put(state, P0, "Gurmag Angler", Zone::Graveyard);
    put(state, P0, "Lightning Bolt", Zone::Graveyard);
    put(state, P0, "Mind Stone", Zone::Graveyard);
    put(state, P0, "Island", Zone::Graveyard);
    angler
}

#[test]
fn shifting_woodland_enters_tapped_unless_you_control_a_forest() {
    let mut state = plains();
    let land = put(&mut state, P0, "Shifting Woodland", Zone::Hand);
    play_land(&mut state, land);
    assert!(state.objects.get(land).tapped, "no Forest");

    // A Forest an opponent controls does not count.
    let mut state = plains();
    put(&mut state, P1, "Forest", Zone::Battlefield);
    let land = put(&mut state, P0, "Shifting Woodland", Zone::Hand);
    play_land(&mut state, land);
    assert!(state.objects.get(land).tapped, "their Forest");

    let mut state = plains();
    put(&mut state, P0, "Forest", Zone::Battlefield);
    let land = put(&mut state, P0, "Shifting Woodland", Zone::Hand);
    play_land(&mut state, land);
    assert!(!state.objects.get(land).tapped, "a Forest");
    act(&mut state, Action::ActivateManaAbility(land));
    assert_eq!(mana(&state, P0, ManaColor::G), 1);
}

#[test]
fn shifting_woodland_needs_delirium_to_activate() {
    let mut state = plains();
    let woodland = put(&mut state, P0, "Shifting Woodland", Zone::Battlefield);
    pool(&mut state, P0, &[ManaColor::G, ManaColor::G], 2);
    // Creature, instant and artifact: three card types.
    put(&mut state, P0, "Gurmag Angler", Zone::Graveyard);
    put(&mut state, P0, "Lightning Bolt", Zone::Graveyard);
    put(&mut state, P0, "Mind Stone", Zone::Graveyard);
    assert!(!activatable(&mut state, woodland, 0), "three types");
    // Only the controller's graveyard counts.
    put(&mut state, P1, "Island", Zone::Graveyard);
    assert!(!activatable(&mut state, woodland, 0), "theirs");
    put(&mut state, P0, "Island", Zone::Graveyard);
    assert!(activatable(&mut state, woodland, 0), "four types");
}

#[test]
fn shifting_woodland_becomes_a_copy_of_the_graveyard_card_until_end_of_turn() {
    let mut state = plains();
    let woodland = put(&mut state, P0, "Shifting Woodland", Zone::Battlefield);
    let angler = delirium_graveyard(&mut state);
    pool(&mut state, P0, &[ManaColor::G, ManaColor::G], 2);
    activate(&mut state, woodland, 0, &[Target::Object(angler)]);
    settled(&mut state);
    // A copy of a nonland card: no longer a land, and without its own ability.
    assert_eq!(
        CARD_DEFS[state.objects.get(woodland).card_def as usize].name,
        "Gurmag Angler"
    );
    assert!(engine::object_has_type(
        &state,
        woodland,
        CardType::Creature
    ));
    assert!(!engine::object_has_type(&state, woodland, CardType::Land));
    assert_eq!(power_toughness(&state, woodland), (5, 5));
    assert_eq!(zone(&state, angler), Zone::Graveyard, "the card stays put");
    assert!(!activatable(&mut state, woodland, 0), "its ability is gone");
    // It reverts as the turn ends.
    pass_until(&mut state, |state| state.active_player == P1);
    assert_eq!(
        CARD_DEFS[state.objects.get(woodland).card_def as usize].name,
        "Shifting Woodland"
    );
    assert!(engine::object_has_type(&state, woodland, CardType::Land));
    assert!(!engine::object_has_type(
        &state,
        woodland,
        CardType::Creature
    ));
}

/// P0 reaches the end step with eight cards. The creature or enchantment
/// targeted by Woodland supplies the fourth graveyard type for delirium.
fn woodland_copy_before_cleanup(controller: PlayerId, name: &str) -> (GameState, ObjectId) {
    let mut state = plains();
    for _ in 0..8 {
        put(&mut state, P0, "Plains", Zone::Hand);
    }
    for _ in 0..4 {
        put(&mut state, controller, "Forest", Zone::Battlefield);
    }
    let woodland = put(
        &mut state,
        controller,
        "Shifting Woodland",
        Zone::Battlefield,
    );
    for card in ["Lightning Bolt", "Mind Stone", "Island"] {
        put(&mut state, controller, card, Zone::Graveyard);
    }
    let target = put(&mut state, controller, name, Zone::Graveyard);
    pass_until(&mut state, |state| {
        state.step == Step::End && state.priority_player == controller
    });
    activate(&mut state, woodland, 0, &[Target::Object(target)]);
    finish_activation(&mut state, &[]);
    let ability = state.stack.last().unwrap();
    assert_eq!(ability.source, woodland);
    assert_eq!(ability.controller, controller);
    assert_eq!(ability.targets, [Target::Object(target)]);
    settled(&mut state);
    assert_eq!(state.step, Step::End);
    assert_eq!(state.active_player, P0);
    assert_eq!(zone(&state, target), Zone::Graveyard);
    assert_eq!(named(&state, controller, name), [woodland]);
    assert_eq!(state.players[P0.index()].hand.len(), 8);
    // Both players pass on the empty stack to enter ordinary cleanup.
    act(&mut state, Action::Pass);
    act(&mut state, Action::Pass);
    (state, woodland)
}

#[test]
fn shifting_woodland_as_tourach_gets_its_cleanup_discard_counter_after_reverting() {
    let (mut state, woodland) = woodland_copy_before_cleanup(P1, "Tourach, Dread Cantor");
    let Decision::Discard {
        player: P0,
        count: 1,
        choices,
    } = next(&mut state)
    else {
        panic!("expected P0 to discard down to seven");
    };
    assert_eq!(state.step, Step::Cleanup);
    assert_eq!(choices, state.players[P0.index()].hand);
    let tourach = AbilitySourceContractV4::capture(&state, woodland);
    assert_eq!(tourach.card_def, id("Tourach, Dread Cantor"));
    assert_eq!(tourach.controller, P1);
    let discarded = choices[0];
    act(&mut state, Action::Discard(vec![discarded]));

    // CR 514.2 ends the copy before anyone gets priority on the trigger.
    assert!(matches!(
        next(&mut state),
        Decision::CastSpellOrPass { player: P0, .. }
    ));
    assert_eq!(state.step, Step::Cleanup);
    assert_eq!(state.players[P0.index()].hand.len(), 7);
    assert_eq!(zone(&state, discarded), Zone::Graveyard);
    assert_eq!(named(&state, P1, "Shifting Woodland"), [woodland]);
    assert!(engine::object_has_type(&state, woodland, CardType::Land));
    assert!(!engine::object_has_type(
        &state,
        woodland,
        CardType::Creature
    ));
    assert_eq!(
        state.objects.get(woodland).zone_change_count,
        tourach.zone_change_count
    );
    assert_eq!(state.objects.get(woodland).counters.plus1_plus1, 0);
    let [trigger] = state.stack.as_slice() else {
        panic!("expected one Tourach trigger");
    };
    assert_eq!(trigger.kind, StackItemKind::TriggeredAbility);
    assert_eq!(trigger.controller, P1);
    assert_eq!(trigger.source, woodland);
    assert_eq!(trigger.v4.ability_source_contract, Some(tourach));
    assert!(trigger.targets.is_empty());
    let mut flickered: GameState =
        serde_json::from_slice(&serde_json::to_vec(&state).unwrap()).unwrap();
    settled(&mut state);
    assert_eq!(named(&state, P1, "Shifting Woodland"), [woodland]);
    assert_eq!(state.objects.get(woodland).counters.plus1_plus1, 1);

    // The same trigger on a restored stack cannot follow the card through
    // a new battlefield entry, even when it still has the same object ID.
    act(&mut flickered, Action::Pass);
    let flicker = put(&mut flickered, P1, "Ghostly Flicker", Zone::Hand);
    let forest = named(&flickered, P1, "Forest")[0];
    pool(&mut flickered, P1, &[ManaColor::U], 2);
    cast(
        &mut flickered,
        flicker,
        &[Target::Object(woodland), Target::Object(forest)],
    );
    settled(&mut flickered);
    assert_eq!(zone(&flickered, woodland), Zone::Battlefield);
    assert_eq!(
        flickered.objects.get(woodland).zone_change_count,
        tourach.zone_change_count + 2
    );
    assert_eq!(flickered.objects.get(woodland).counters.plus1_plus1, 0);
}

#[test]
fn shifting_woodland_as_profts_eidetic_memory_prevents_the_cleanup_discard() {
    let (mut state, woodland) = woodland_copy_before_cleanup(P0, "Proft's Eidetic Memory");
    let hand = state.players[P0.index()].hand.clone();
    assert!(matches!(
        next(&mut state),
        Decision::CastSpellOrPass { player: P1, .. }
    ));
    assert_eq!(state.active_player, P1);
    assert_eq!(state.players[P0.index()].hand, hand);
    assert_eq!(named(&state, P0, "Shifting Woodland"), [woodland]);
    assert!(engine::object_has_type(&state, woodland, CardType::Land));
}

#[test]
fn shifting_woodland_copying_a_land_card_taps_for_that_lands_mana() {
    let mut state = plains();
    let woodland = put(&mut state, P0, "Shifting Woodland", Zone::Battlefield);
    delirium_graveyard(&mut state);
    let island = state.players[0].graveyard[3];
    assert_eq!(state.objects.get(island).name, "Island");
    pool(&mut state, P0, &[ManaColor::G, ManaColor::G], 2);
    activate(&mut state, woodland, 0, &[Target::Object(island)]);
    settled(&mut state);
    assert_eq!(
        CARD_DEFS[state.objects.get(woodland).card_def as usize].name,
        "Island"
    );
    assert!(engine::object_has_type(&state, woodland, CardType::Land));
    act(&mut state, Action::ActivateManaAbility(woodland));
    assert_eq!(mana(&state, P0, ManaColor::U), 1);
    assert_eq!(
        mana(&state, P0, ManaColor::G),
        0,
        "not its own mana any more"
    );
}

#[test]
fn shifting_woodland_copy_does_nothing_if_its_target_vanishes() {
    let mut state = plains();
    let woodland = put(&mut state, P0, "Shifting Woodland", Zone::Battlefield);
    let angler = delirium_graveyard(&mut state);
    pool(&mut state, P0, &[ManaColor::G, ManaColor::G], 2);
    activate(&mut state, woodland, 0, &[Target::Object(angler)]);
    finish_activation(&mut state, &[]);
    // The delirium check was on activation only, and the card leaves.
    event::propose_and_commit(&mut state, ProposedEvent::zone_change(angler, Zone::Exile));
    settled(&mut state);
    assert_eq!(
        CARD_DEFS[state.objects.get(woodland).card_def as usize].name,
        "Shifting Woodland"
    );
    assert!(engine::object_has_type(&state, woodland, CardType::Land));
}

// ---- Public sessions -------------------------------------------------------------

#[derive(Default)]
struct C5cEvents {
    plays: BTreeMap<&'static str, usize>,
}

impl C5cEvents {
    fn observe(&mut self, _decision: &Value, action: &Value) {
        let semantic = &action["semantic"];
        let Some(card_id) = semantic["source"]["card_db_id"].as_u64() else {
            return;
        };
        let name = CARD_DEFS[card_id as usize].name;
        match semantic["action_kind"].as_str() {
            Some("cast_spell" | "play_land") if C5C_CARDS.contains(&name) => {
                *self.plays.entry(name).or_default() += 1;
            }
            _ => {}
        }
    }

    fn add(&mut self, other: C5cEvents) {
        for (name, count) in other.plays {
            *self.plays.entry(name).or_default() += count;
        }
    }
}

#[test]
fn c5c_decks_finish_and_replay_through_public_sessions_both_seats() {
    let reanimator = deck(&[
        ("Swamp", 12),
        ("Forest", 4),
        ("Shifting Woodland", 4),
        ("Necromancy", 4),
        ("Corpse Dance", 4),
        ("Recurring Nightmare", 4),
        ("Gurmag Angler", 4),
        ("Llanowar Elves", 4),
    ]);
    let white = deck(&[
        ("Plains", 20),
        ("Aang's Iceberg", 4),
        ("Sunfall", 4),
        ("Thraben Inspector", 6),
        ("Mother of Runes", 6),
    ]);

    let mut totals = C5cEvents::default();
    for (pair, first_seed) in [
        ([reanimator.clone(), white.clone()], 0x4335_6300_u64),
        ([white, reanimator], 0x4335_6310),
    ] {
        for seed in first_seed..first_seed + 3 {
            for policy in [Policy::Ranked, Policy::Random(seed + 0x100)] {
                let mut events = C5cEvents::default();
                let game =
                    play_observed(pair.clone(), None, seed, policy, &mut |decision, action| {
                        events.observe(decision, action)
                    });
                let replay = play_observed(pair.clone(), None, seed, policy, &mut |_, _| {});
                assert_eq!(game.transcript_sha256, replay.transcript_sha256);
                totals.add(events);
            }
        }
    }
    for name in C5C_CARDS {
        assert!(
            totals.plays.get(name).copied().unwrap_or(0) > 0,
            "{name} was never cast or played"
        );
    }
}

// ---- Shifting Woodland and Thespian's Stage --------------------------------------------

/// The same game after a save and a load.
fn reload(state: &GameState) -> GameState {
    serde_json::from_slice(&serde_json::to_vec(state).unwrap()).unwrap()
}

/// Where the menu lists the ability a Stage copy keeps: after the abilities
/// of the card it now shows.
fn kept_ability_index(state: &GameState, land: ObjectId) -> u8 {
    let shown = &CARD_DEFS[state.objects.get(land).card_def as usize];
    u8::try_from(shown.activated_abilities.len()).unwrap()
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

/// Plays through the opponent's turn to `actor`'s next first main phase.
fn next_own_main(state: &mut GameState, actor: PlayerId) {
    pass_until(state, |state| state.active_player == actor.opponent());
    pass_until(state, |state| {
        state.active_player == actor && state.step == Step::Main1
    });
}

/// `actor`'s Thespian's Stage has been a copy of the opponent's Shifting
/// Woodland since last turn and is untapped in `actor`'s main phase, with
/// delirium. Returns the Stage and the Baleful Strix card in the graveyard.
fn stage_as_woodland(actor: PlayerId) -> (GameState, ObjectId, ObjectId) {
    let mut state = plains();
    state.active_player = actor;
    state.priority_player = actor;
    let stage = put(&mut state, actor, "Thespian's Stage", Zone::Battlefield);
    let model = put(
        &mut state,
        actor.opponent(),
        "Shifting Woodland",
        Zone::Battlefield,
    );
    let strix = put(&mut state, actor, "Baleful Strix", Zone::Graveyard);
    put(&mut state, actor, "Lightning Bolt", Zone::Graveyard);
    put(&mut state, actor, "Island", Zone::Graveyard);
    pool(&mut state, actor, &[], 2);
    activate(&mut state, stage, 0, &[Target::Object(model)]);
    settled(&mut state);
    next_own_main(&mut state, actor);
    assert_eq!(state.objects.get(stage).card_def, id("Shifting Woodland"));
    assert!(!state.objects.get(stage).tapped);
    (state, stage, strix)
}

/// Stage's copy keeps Stage's ability. Woodland's copy says nothing of the
/// kind, so once Stage is a copy that way, the ability is gone.
#[test]
fn cube_copies_stage_loses_its_kept_ability_to_a_woodland_copy() {
    for actor in [P0, P1] {
        let (mut state, stage, strix) = stage_as_woodland(actor);
        assert_eq!(
            offered_with_two_mana(&state, stage),
            [kept_ability_index(&state, stage)],
            "{actor:?}: Stage's own copy keeps it"
        );
        pool(&mut state, actor, &[ManaColor::G, ManaColor::G], 2);
        activate(&mut state, stage, 0, &[Target::Object(strix)]);
        settled(&mut state);
        for state in [reload(&state), state] {
            assert_eq!(state.objects.get(stage).card_def, id("Baleful Strix"));
            assert!(!state.objects.get(stage).tapped);
            let offered = offered_with_two_mana(&state, stage);
            assert!(offered.is_empty(), "{actor:?}: {offered:?}");
        }
    }
}

/// `land` became a copy of Volcanic Island through Stage's ability this
/// turn. That lasts, and the ability stays: `actor` uses it again on their
/// next turn. In the graveyard the card is `own` again.
fn stage_copy_lasts(state: &mut GameState, actor: PlayerId, land: ObjectId, own: &str) {
    let shown = |state: &GameState| state.objects.get(land).card_def;
    assert_eq!(shown(state), id("Volcanic Island"));
    pass_until(state, |state| state.active_player == actor.opponent());
    assert_eq!(shown(state), id("Volcanic Island"), "{actor:?}: next turn");
    next_own_main(state, actor);
    assert_eq!(shown(state), id("Volcanic Island"), "{actor:?}: own turn");
    assert!(!state.objects.get(land).tapped);
    let kept = kept_ability_index(state, land);
    assert_eq!(offered_with_two_mana(state, land), [kept], "{actor:?}");

    let karakas = put(state, actor.opponent(), "Karakas", Zone::Battlefield);
    pool(state, actor, &[], 2);
    activate(state, land, kept, &[Target::Object(karakas)]);
    settled(state);
    assert_eq!(shown(state), id("Karakas"));

    let mine = put(state, actor, "Strip Mine", Zone::Battlefield);
    activate(state, mine, 0, &[Target::Object(land)]);
    settled(state);
    assert_eq!(zone(state, land), Zone::Graveyard);
    assert_eq!(shown(state), id(own), "{actor:?}: its own card again");
}

/// Runs `stage_copy_lasts` on the game and on the same game loaded from a
/// save. Both must end in the same state.
fn stage_copy_lasts_live_and_reloaded(
    mut state: GameState,
    actor: PlayerId,
    land: ObjectId,
    own: &str,
) {
    let mut loaded = reload(&state);
    stage_copy_lasts(&mut state, actor, land, own);
    stage_copy_lasts(&mut loaded, actor, land, own);
    assert_eq!(
        serde_json::to_vec(&state).unwrap(),
        serde_json::to_vec(&loaded).unwrap()
    );
}

/// Stage's ability is on the stack when Woodland's ability, used in
/// response, makes it a Baleful Strix. Stage's copy comes later and has no
/// end, so it must not end with the turn.
#[test]
fn cube_copies_stage_copy_over_a_woodland_copy_does_not_end_at_cleanup() {
    for actor in [P0, P1] {
        let (mut state, stage, strix) = stage_as_woodland(actor);
        let island = put(
            &mut state,
            actor.opponent(),
            "Volcanic Island",
            Zone::Battlefield,
        );
        let kept = kept_ability_index(&state, stage);
        pool(&mut state, actor, &[], 2);
        activate(&mut state, stage, kept, &[Target::Object(island)]);
        finish_activation(&mut state, &[]);
        pool(&mut state, actor, &[ManaColor::G, ManaColor::G], 2);
        activate(&mut state, stage, 0, &[Target::Object(strix)]);
        finish_activation(&mut state, &[]);
        assert_eq!(state.stack.len(), 2);
        // Both players pass, and Woodland's ability resolves first.
        act(&mut state, Action::Pass);
        act(&mut state, Action::Pass);
        priority(&mut state);
        assert_eq!(state.stack.len(), 1);
        assert_eq!(state.objects.get(stage).card_def, id("Baleful Strix"));
        settled(&mut state);
        stage_copy_lasts_live_and_reloaded(state, actor, stage, "Thespian's Stage");
    }
}

/// Woodland copies a Stage card and uses the ability it gained. The land it
/// becomes has no end and "has this ability", although the card is not a
/// Stage.
#[test]
fn cube_copies_woodland_as_stage_keeps_the_land_and_the_ability() {
    for actor in [P0, P1] {
        let mut state = plains();
        state.active_player = actor;
        state.priority_player = actor;
        let woodland = put(&mut state, actor, "Shifting Woodland", Zone::Battlefield);
        for card in ["Baleful Strix", "Lightning Bolt"] {
            put(&mut state, actor, card, Zone::Graveyard);
        }
        let stage = put(&mut state, actor, "Thespian's Stage", Zone::Graveyard);
        let island = put(
            &mut state,
            actor.opponent(),
            "Volcanic Island",
            Zone::Battlefield,
        );
        pool(&mut state, actor, &[ManaColor::G, ManaColor::G], 2);
        activate(&mut state, woodland, 0, &[Target::Object(stage)]);
        settled(&mut state);
        assert_eq!(state.objects.get(woodland).card_def, id("Thespian's Stage"));
        pool(&mut state, actor, &[], 2);
        activate(&mut state, woodland, 0, &[Target::Object(island)]);
        settled(&mut state);
        stage_copy_lasts_live_and_reloaded(state, actor, woodland, "Shifting Woodland");
    }
}

/// Stage became a Shifting Woodland and then, through Woodland's ability, a
/// Baleful Strix. Only the newer copy ends at cleanup: it is the Shifting
/// Woodland again, with Stage's ability.
#[test]
fn cube_copies_stage_is_the_land_again_after_a_woodland_copy_ends() {
    for actor in [P0, P1] {
        let (mut state, stage, strix) = stage_as_woodland(actor);
        pool(&mut state, actor, &[ManaColor::G, ManaColor::G], 2);
        activate(&mut state, stage, 0, &[Target::Object(strix)]);
        settled(&mut state);
        assert_eq!(state.objects.get(stage).card_def, id("Baleful Strix"));
        let save = serde_json::to_value(&state).unwrap();
        let rows = save["eternal_v1"]["copy_order"].as_array().unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0]["host"]["object"], stage.0);
        assert_eq!(rows[0]["copies"], serde_json::json!(["Stage", "Woodland"]));

        let mut loaded = reload(&state);
        for state in [&mut state, &mut loaded] {
            pass_until(state, |state| state.active_player == actor.opponent());
            assert_eq!(state.objects.get(stage).card_def, id("Shifting Woodland"));
            next_own_main(state, actor);
            assert_eq!(state.objects.get(stage).card_def, id("Shifting Woodland"));
            assert_eq!(
                offered_with_two_mana(state, stage),
                [kept_ability_index(state, stage)],
                "{actor:?}: Stage's own copy shows again"
            );
            let mine = put(state, actor, "Strip Mine", Zone::Battlefield);
            activate(state, mine, 0, &[Target::Object(stage)]);
            settled(state);
            assert_eq!(zone(state, stage), Zone::Graveyard);
            assert_eq!(state.objects.get(stage).card_def, id("Thespian's Stage"));
        }
        assert_eq!(
            serde_json::to_vec(&state).unwrap(),
            serde_json::to_vec(&loaded).unwrap()
        );
    }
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

/// `actor`'s Thespian's Stage has been a Shifting Woodland since last turn and
/// is now the Gurmag Angler card in the graveyard, through Woodland's ability.
/// Returns the game and the Stage.
fn stage_as_angler(actor: PlayerId) -> (GameState, ObjectId) {
    let (mut state, stage, _) = stage_as_woodland(actor);
    let angler = put(&mut state, actor, "Gurmag Angler", Zone::Graveyard);
    pool(&mut state, actor, &[ManaColor::G, ManaColor::G], 2);
    activate(&mut state, stage, 0, &[Target::Object(angler)]);
    settled(&mut state);
    assert_eq!(state.objects.get(stage).card_def, id("Gurmag Angler"));
    assert_eq!(power_toughness(&state, stage), (5, 5));
    let offered = offered_with_two_mana(&state, stage);
    assert!(offered.is_empty(), "{actor:?}: {offered:?}");
    (state, stage)
}

/// In `actor`'s turn the opponent casts `spell`, which costs {W} or {1}{U}, at
/// the Stage. It is `actor`'s Thespian's Stage card in `place`.
fn opponent_removes_the_stage(
    state: &mut GameState,
    actor: PlayerId,
    stage: ObjectId,
    spell: &str,
    place: Zone,
) {
    let opponent = actor.opponent();
    let stay = state.objects.get(stage).zone_change_count;
    let spell = put(state, opponent, spell, Zone::Hand);
    pool(state, opponent, &[ManaColor::W, ManaColor::U], 1);
    act(state, Action::Pass);
    cast(state, spell, &[Target::Object(stage)]);
    settled(state);
    let live = state.objects.get(stage);
    assert_eq!(live.zone, place);
    assert_eq!(live.zone_change_count, stay + 1);
    assert_eq!(live.owner, actor);
    assert_eq!(live.card_def, id("Thespian's Stage"));
    assert_eq!(live.name, def("Thespian's Stage").object_name);
}

/// The Stage leaves while it is the Angler, a 5/5 creature. Swords to
/// Plowshares exiles a Thespian's Stage card, and `actor` gains 5 life. Echoing
/// Truth returns one to hand, and `actor` plays it as that land.
#[test]
fn issue1217_stage_leaves_as_itself_while_it_is_the_graveyard_card() {
    for actor in [P0, P1] {
        for exiled in [true, false] {
            let (state, stage) = stage_as_angler(actor);
            live_and_reloaded(state, |state| {
                let before = life(state, actor);
                if exiled {
                    let swords = "Swords to Plowshares";
                    opponent_removes_the_stage(state, actor, stage, swords, Zone::Exile);
                    assert_eq!(life(state, actor), before + 5);
                } else {
                    let truth = "Echoing Truth";
                    opponent_removes_the_stage(state, actor, stage, truth, Zone::Hand);
                    next(state);
                    act(state, Action::PlayLand(stage));
                    settled(state);
                    assert_eq!(zone(state, stage), Zone::Battlefield);
                    assert!(!engine::object_has_type(state, stage, CardType::Creature));
                    assert_eq!(offered_with_two_mana(state, stage), [0]);
                }
                pass_until(state, |s| s.active_player == actor.opponent());
                assert_eq!(state.objects.get(stage).card_def, id("Thespian's Stage"));
            });
        }
    }
}

/// At cleanup the Stage is a Shifting Woodland again, with the ability it kept.
/// `actor` uses it in the opponent's turn on their Dryad Arbor. That copy has no
/// end, and it still leaves as a Thespian's Stage. The game is never loaded, or
/// as the Angler, after the cleanup or while the ability waits.
#[test]
fn issue1217_stage_uses_its_kept_ability_in_the_opponents_turn_after_cleanup() {
    for actor in [P0, P1] {
        let opponent = actor.opponent();
        let mut ends = Vec::new();
        for loaded_at in 0..4 {
            let load = |state: &mut GameState, point: u8| {
                if point == loaded_at {
                    *state = reload(state);
                }
            };
            let (mut state, stage) = stage_as_angler(actor);
            let arbor = put(&mut state, opponent, "Dryad Arbor", Zone::Battlefield);
            load(&mut state, 1);
            pass_until(&mut state, |s| {
                s.active_player == opponent && s.step == Step::Main1 && s.priority_player == actor
            });
            assert_eq!(state.objects.get(stage).card_def, id("Shifting Woodland"));
            assert!(!engine::object_has_type(&state, stage, CardType::Creature));
            load(&mut state, 2);
            let kept = kept_ability_index(&state, stage);
            assert_eq!(offered_with_two_mana(&state, stage), [kept], "{actor:?}");
            pool(&mut state, actor, &[], 2);
            activate(&mut state, stage, kept, &[Target::Object(arbor)]);
            finish_activation(&mut state, &[]);
            assert_eq!(state.stack.len(), 1);
            assert!(state.objects.get(stage).tapped);
            load(&mut state, 3);
            settled(&mut state);

            let is_the_arbor = |state: &GameState| {
                assert_eq!(state.objects.get(stage).card_def, id("Dryad Arbor"));
                assert_eq!(state.objects.get(stage).controller, actor);
                assert_eq!(power_toughness(state, stage), (1, 1));
            };
            is_the_arbor(&state);
            next_own_main(&mut state, actor);
            is_the_arbor(&state);
            let kept = kept_ability_index(&state, stage);
            assert_eq!(offered_with_two_mana(&state, stage), [kept], "{actor:?}");
            let before = life(&state, actor);
            let swords = "Swords to Plowshares";
            opponent_removes_the_stage(&mut state, actor, stage, swords, Zone::Exile);
            assert_eq!(life(&state, actor), before + 1);
            ends.push(serde_json::to_vec(&state).unwrap());
        }
        assert!(ends.iter().all(|end| *end == ends[0]), "{actor:?}");
    }
}

/// A save from before the order was kept has one record for Stage's copy and
/// the Woodland copy that replaced it. It plays on as it did then: Stage's
/// ability is gone, and at cleanup the card is a plain Thespian's Stage.
#[test]
fn cube_copies_old_save_of_a_stage_under_a_woodland_copy_plays_as_before() {
    for actor in [P0, P1] {
        let (mut state, stage, strix) = stage_as_woodland(actor);
        pool(&mut state, actor, &[ManaColor::G, ManaColor::G], 2);
        activate(&mut state, stage, 0, &[Target::Object(strix)]);
        settled(&mut state);
        let mut save = serde_json::to_value(&state).unwrap();
        let eternal = save["eternal_v1"].as_object_mut().unwrap();
        assert!(eternal.remove("copy_order").is_some());
        let records = eternal["e7a"]["copies"].as_array_mut().unwrap();
        assert_eq!(records.len(), 2, "Stage's record, then Woodland's");
        records.pop();
        let mut old: GameState = serde_json::from_value(save).unwrap();
        next(&mut old);
        assert_eq!(old.objects.get(stage).card_def, id("Baleful Strix"));
        let offered = offered_with_two_mana(&old, stage);
        assert!(offered.is_empty(), "{actor:?}: {offered:?}");
        pass_until(&mut old, |state| state.active_player == actor.opponent());
        assert_eq!(old.objects.get(stage).card_def, id("Thespian's Stage"));
    }
}

/// Uses Woodland's ability, which `land` has now, on a Curie card. Then
/// Curie's ability exiles a Baleful Strix, so `land` is the Strix with no end.
/// Whatever is on the stack stays there.
fn becomes_the_strix_through_curie(state: &mut GameState, actor: PlayerId, land: ObjectId) {
    let waiting = state.stack.len();
    let resolve_newest = |state: &mut GameState| {
        assert_eq!(state.stack.len(), waiting + 1);
        act(state, Action::Pass);
        act(state, Action::Pass);
        priority(state);
        assert_eq!(state.stack.len(), waiting);
    };
    let curie = "Curie, Emergent Intelligence";
    let curie = put(state, actor, curie, Zone::Graveyard);
    let strix = put(state, actor, "Baleful Strix", Zone::Battlefield);
    pool(state, actor, &[ManaColor::G, ManaColor::G], 2);
    activate(state, land, 0, &[Target::Object(curie)]);
    finish_activation(state, &[]);
    resolve_newest(state);
    assert_eq!(
        state.objects.get(land).card_def,
        state.objects.get(curie).card_def
    );
    pool(state, actor, &[ManaColor::U], 1);
    activate(state, land, 0, &[]);
    finish_activation(state, &[strix]);
    assert_eq!(zone(state, strix), Zone::Exile);
    resolve_newest(state);
    assert_eq!(state.objects.get(land).card_def, id("Baleful Strix"));
}

/// Thespian's Stage or Echoing Deeps is a Shifting Woodland, becomes Curie
/// through its ability and then a Baleful Strix through hers. That copy has no
/// end. It has Curie's draw and not the ability a Stage copy keeps.
#[test]
fn cube_copies_curie_copy_replaces_stages_and_echoing_deeps() {
    for actor in [P0, P1] {
        for own in ["Thespian's Stage", "Echoing Deeps"] {
            let (mut state, land) = if own == "Thespian's Stage" {
                let (state, stage, _) = stage_as_woodland(actor);
                (state, stage)
            } else {
                let mut state = plains();
                state.active_player = actor;
                state.priority_player = actor;
                for card in ["Shifting Woodland", "Baleful Strix", "Lightning Bolt"] {
                    put(&mut state, actor, card, Zone::Graveyard);
                }
                let deeps = put(&mut state, actor, own, Zone::Hand);
                next(&mut state);
                act(&mut state, Action::PlayLand(deeps));
                settle_option(&mut state, 1);
                next_own_main(&mut state, actor);
                (state, deeps)
            };
            assert_eq!(state.objects.get(land).card_def, id("Shifting Woodland"));
            becomes_the_strix_through_curie(&mut state, actor, land);
            let mut loaded = reload(&state);
            for state in [&mut state, &mut loaded] {
                let offered = offered_with_two_mana(state, land);
                assert!(offered.is_empty(), "{actor:?} {own}: {offered:?}");
                next_own_main(state, actor);
                assert_eq!(state.objects.get(land).card_def, id("Baleful Strix"));
                let offered = offered_with_two_mana(state, land);
                assert!(offered.is_empty(), "{actor:?} {own}: {offered:?}");
                let hand = state.players[actor.index()].hand.len();
                attack_with(state, vec![land], |_, _| None);
                let drawn = state.players[actor.index()].hand.len() - hand;
                assert_eq!(drawn, 1, "{actor:?} {own}: Curie's draw");
                event::propose_and_commit(state, ProposedEvent::zone_change(land, Zone::Graveyard));
                assert_eq!(state.objects.get(land).card_def, id(own));
            }
            assert_eq!(
                serde_json::to_vec(&state).unwrap(),
                serde_json::to_vec(&loaded).unwrap()
            );
        }
    }
}

/// Stage's kept ability is on the stack when the same permanent becomes the
/// Strix through Curie's ability. It no longer has the ability, but the one on
/// the stack resolves: it is a Stage copy again and keeps the ability.
#[test]
fn cube_copies_stages_ability_on_the_stack_resolves_after_a_curie_copy() {
    for actor in [P0, P1] {
        let (mut state, stage, _) = stage_as_woodland(actor);
        let opponent = actor.opponent();
        let island = put(&mut state, opponent, "Volcanic Island", Zone::Battlefield);
        let kept = kept_ability_index(&state, stage);
        pool(&mut state, actor, &[], 2);
        activate(&mut state, stage, kept, &[Target::Object(island)]);
        finish_activation(&mut state, &[]);
        becomes_the_strix_through_curie(&mut state, actor, stage);
        let offered = offered_with_two_mana(&state, stage);
        assert!(offered.is_empty(), "{actor:?}: {offered:?}");
        for mut state in [reload(&state), state] {
            next(&mut state);
            assert_eq!(state.stack.len(), 1);
            settled(&mut state);
            stage_copy_lasts_live_and_reloaded(state, actor, stage, "Thespian's Stage");
        }
    }
}

/// Echoing Deeps enters as Dryad Arbor. That copy is not from Curie's ability,
/// so its combat damage draws nothing.
#[test]
fn cube_copies_echoing_deeps_copy_has_no_combat_draw() {
    for actor in [P0, P1] {
        let mut state = plains();
        state.active_player = actor;
        state.priority_player = actor;
        put(&mut state, actor, "Dryad Arbor", Zone::Graveyard);
        let deeps = put(&mut state, actor, "Echoing Deeps", Zone::Hand);
        next(&mut state);
        act(&mut state, Action::PlayLand(deeps));
        settle_option(&mut state, 1);
        assert_eq!(state.objects.get(deeps).card_def, id("Dryad Arbor"));
        next_own_main(&mut state, actor);
        for mut state in [reload(&state), state] {
            next(&mut state);
            let hand = state.players[actor.index()].hand.len();
            let life = state.players[actor.opponent().index()].life;
            attack_with(&mut state, vec![deeps], |_, _| None);
            assert_eq!(state.players[actor.opponent().index()].life, life - 1);
            assert_eq!(state.players[actor.index()].hand.len(), hand, "{actor:?}");
        }
    }
}

/// Echoing Deeps entered as Shifting Woodland, and Woodland's ability makes it
/// a Baleful Strix. At cleanup it is the Woodland again, still a Cave too.
#[test]
fn cube_copies_echoing_deeps_is_its_first_land_again_after_a_woodland_copy() {
    for actor in [P0, P1] {
        let mut state = plains();
        state.active_player = actor;
        state.priority_player = actor;
        for card in ["Shifting Woodland", "Lightning Bolt"] {
            put(&mut state, actor, card, Zone::Graveyard);
        }
        let strix = put(&mut state, actor, "Baleful Strix", Zone::Graveyard);
        let deeps = put(&mut state, actor, "Echoing Deeps", Zone::Hand);
        next(&mut state);
        act(&mut state, Action::PlayLand(deeps));
        settle_option(&mut state, 1);
        let is_a_cave = |state: &GameState| {
            engine::effective_subtype_ids(state, deeps).contains(&Subtype::Cave.stable_id())
        };
        assert_eq!(state.objects.get(deeps).card_def, id("Shifting Woodland"));
        assert!(is_a_cave(&state));
        next_own_main(&mut state, actor);
        pool(&mut state, actor, &[ManaColor::G, ManaColor::G], 2);
        activate(&mut state, deeps, 0, &[Target::Object(strix)]);
        settled(&mut state);
        assert_eq!(state.objects.get(deeps).card_def, id("Baleful Strix"));
        for mut state in [reload(&state), state] {
            assert!(!is_a_cave(&state));
            pass_until(&mut state, |s| s.active_player == actor.opponent());
            assert_eq!(state.objects.get(deeps).card_def, id("Shifting Woodland"));
            assert!(is_a_cave(&state), "{actor:?}");
            event::propose_and_commit(
                &mut state,
                ProposedEvent::zone_change(deeps, Zone::Graveyard),
            );
            assert_eq!(state.objects.get(deeps).card_def, id("Echoing Deeps"));
        }
    }
}
