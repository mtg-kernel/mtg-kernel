//! Vintage Cube wave C8c: native rules and public-session tests for the
//! Wave C8C Vintage Cube cards.
#![cfg(feature = "eternal-fixtures")]
#![allow(dead_code, unused_imports)]

use crate::eternal_catalog_v1::{play_observed, Policy};
use mtg_kernel::card_def::{
    card_id_by_name, CardCapability, CardDef, CardType, Keywords, Subtype, Supertype, TargetSpec,
    CARD_DEFS,
};
use mtg_kernel::engine::{self, Action, CastMode, Decision, OptionalCostChoice};
use mtg_kernel::eternal_cards_v1::EternalStateV1;
use mtg_kernel::eternal_cube_c8c_v1::C8cStateV1;
use mtg_kernel::eternal_lurrus_v1::{add_companions, companion_condition_met};
use mtg_kernel::event::{self, ProposedEvent};
use mtg_kernel::ids::{ObjectId, PlayerId};
use mtg_kernel::limited_session_v1::{CustomCardCountV1, CustomDeckV1};
use mtg_kernel::mana::ManaColor;
use mtg_kernel::planeswalker_v1::loyalty;
use mtg_kernel::state::{GameObject, GameState, ObjectLinkV4, ObjectStateV4, Step, Target, Zone};
use serde_json::Value;
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};

const P0: PlayerId = PlayerId::P0;
const P1: PlayerId = PlayerId::P1;

const C8C_CARDS: [&str; 7] = [
    "Pyrogoyf",
    "Elite Spellbinder",
    "Wan Shi Tong, All-Knowing",
    "Wan Shi Tong, Librarian",
    "Thieving Skydiver",
    "Zirda, the Dawnwaker",
    "Absorbing Man",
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
        0x4355_4245_0000 + 0x3863,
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

// ---- Characteristics & Isolation -----------------------------------------------

#[test]
fn c8c_cards_are_full() {
    for name in C8C_CARDS {
        let card = def(name);
        assert_eq!(card.capability, CardCapability::Full, "{name}");
        assert!(card.is_executable(), "{name}");
        assert!(!card.is_token, "{name}");
    }
    let spirit = def("Wan Shi Tong Spirit Token");
    assert_eq!(spirit.capability, CardCapability::Full);
    assert!(spirit.is_executable());
    assert!(spirit.is_token);
    assert_eq!(spirit.object_name, "Spirit Token");
    assert_eq!(spirit.colors, &[]);
    assert_eq!(spirit.power, Some(1));
    assert_eq!(spirit.toughness, Some(1));
    assert!(spirit.subtypes.contains(&Subtype::Spirit));

    assert!(def("Elite Spellbinder").keywords.has(Keywords::FLYING));
    assert!(def("Wan Shi Tong, All-Knowing")
        .keywords
        .has(Keywords::FLYING));
    assert!(def("Wan Shi Tong, Librarian").keywords.has(Keywords::FLASH));
    assert!(def("Wan Shi Tong, Librarian")
        .keywords
        .has(Keywords::FLYING));
    assert!(def("Wan Shi Tong, Librarian")
        .keywords
        .has(Keywords::VIGILANCE));
    assert!(def("Thieving Skydiver").keywords.has(Keywords::FLYING));
    assert!(def("Thieving Skydiver")
        .kicker_cost
        .is_some_and(|cost| cost.x_count == 1));
    assert!(def("Absorbing Man").keywords.has(Keywords::VIGILANCE));
    assert!(def("Zirda, the Dawnwaker").subtypes.contains(&Subtype::Fox));
}

#[test]
fn c8c_empty_state_skips_serde_and_hashes_zero_bytes() {
    let empty = C8cStateV1::default();
    assert!(empty.is_empty());

    let serialized = serde_json::to_value(EternalStateV1::default()).unwrap();
    assert!(
        serialized.get("c8c").is_none(),
        "empty c8c state must be skipped during serialization: {serialized}"
    );

    let mut with_empty = DefaultHasher::new();
    empty.hash(&mut with_empty);
    let baseline = DefaultHasher::new();
    assert_eq!(
        with_empty.finish(),
        baseline.finish(),
        "empty C8cStateV1 must hash zero bytes"
    );
}

// ---- Pyrogoyf ------------------------------------------------------------------

#[test]
fn pyrogoyf_cda_counts_distinct_card_types_across_both_graveyards_in_all_zones() {
    let mut state = plains();
    let in_hand = put(&mut state, P0, "Pyrogoyf", Zone::Hand);
    let in_play = put(&mut state, P0, "Pyrogoyf", Zone::Battlefield);
    let in_gy = put(&mut state, P1, "Pyrogoyf", Zone::Graveyard);

    // Pyrogoyf in P1's graveyard contributes Creature (1 type -> 1/2).
    assert_eq!(power_toughness(&state, in_hand), (1, 2));
    assert_eq!(power_toughness(&state, in_play), (1, 2));
    assert_eq!(power_toughness(&state, in_gy), (1, 2));

    // Duplicate Creature in P0's graveyard does not increase the count.
    put(&mut state, P0, "Elvish Mystic", Zone::Graveyard);
    assert_eq!(power_toughness(&state, in_play), (1, 2));

    // Add Land (P0), Instant (P1), Sorcery (P0), Artifact (P1), Enchantment (P0),
    // Planeswalker (P1) -> 7 distinct card types (7/8).
    put(&mut state, P0, "Plains", Zone::Graveyard);
    put(&mut state, P1, "Lightning Bolt", Zone::Graveyard);
    put(&mut state, P0, "Demonic Tutor", Zone::Graveyard);
    put(&mut state, P1, "Sol Ring", Zone::Graveyard);
    put(&mut state, P0, "Sylvan Library", Zone::Graveyard);
    put(&mut state, P1, "Jace, the Mind Sculptor", Zone::Graveyard);
    assert_eq!(power_toughness(&state, in_hand), (7, 8));
    assert_eq!(power_toughness(&state, in_play), (7, 8));
    assert_eq!(power_toughness(&state, in_gy), (7, 8));

    // Empty graveyards -> 0/1.
    let mut empty = plains();
    let goyf = put(&mut empty, P0, "Pyrogoyf", Zone::Battlefield);
    assert_eq!(power_toughness(&empty, goyf), (0, 1));

    // Dress Down (Layer 6 ability removal): Pyrogoyf loses its CDA and becomes
    // 0/1 (surviving SBAs) even with multiple card types in graveyards.
    let dress = put(&mut state, P0, "Dress Down", Zone::Hand);
    event::propose_and_commit(
        &mut state,
        ProposedEvent::zone_change(dress, Zone::Battlefield),
    );
    settled(&mut state);
    assert_eq!(
        zone(&state, in_play),
        Zone::Battlefield,
        "Pyrogoyf becomes 0/1 under Dress Down and survives SBAs"
    );
    assert_eq!(power_toughness(&state, in_play), (0, 1));
}

#[test]
fn pyrogoyf_self_and_other_lhurgoyf_entries_deal_entering_creatures_damage() {
    let mut state = plains();
    // Put 2 card types in graveyards (Land + Instant -> Lhurgoyf power = 2).
    put(&mut state, P0, "Plains", Zone::Graveyard);
    put(&mut state, P1, "Lightning Bolt", Zone::Graveyard);

    let opp_jace = put(&mut state, P1, "Jace, the Mind Sculptor", Zone::Hand);
    event::propose_and_commit(
        &mut state,
        ProposedEvent::zone_change(opp_jace, Zone::Battlefield),
    );
    settled(&mut state);
    assert_eq!(loyalty(&state, opp_jace), Some(3));

    // 1. Pyrogoyf entering triggers itself and deals 2 damage to Jace.
    let pyro = put(&mut state, P0, "Pyrogoyf", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::R], 3);
    cast(&mut state, pyro, &[]);
    settle_with(&mut state, |_, decision| match decision {
        Decision::ChooseTargets { legal_targets, .. } => {
            assert!(legal_targets.contains(&Target::Object(opp_jace)));
            assert!(legal_targets.contains(&Target::Player(P1)));
            Action::ChooseTarget(Target::Object(opp_jace))
        }
        other => first_answer(other),
    });
    assert_eq!(zone(&state, pyro), Zone::Battlefield);
    assert_eq!(loyalty(&state, opp_jace), Some(1));

    // 2. Barrowgoyf (Deathtouch + Lifelink) entering under P0's control triggers
    //    Pyrogoyf; BARROWGOYF deals 2 damage, so Deathtouch kills a 6/5 Troll
    //    and Lifelink gains P0 2 life!
    let opp_troll = put(&mut state, P1, "Troll of Khazad-dum", Zone::Battlefield);
    assert_eq!(power_toughness(&state, opp_troll), (6, 5));
    let life_before = life(&state, P0);
    let barrow = put(&mut state, P0, "Barrowgoyf", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::B], 2);
    cast(&mut state, barrow, &[]);
    settle_choosing(&mut state, opp_troll);
    assert_eq!(
        zone(&state, opp_troll),
        Zone::Graveyard,
        "Barrowgoyf's deathtouch kills 6/5 Troll with 2 damage"
    );
    assert_eq!(
        life(&state, P0),
        life_before + 2,
        "Barrowgoyf's lifelink gains life equal to damage dealt"
    );

    // 3. A Changeling (Masked Vandal, 1/3) is a Lhurgoyf and triggers Pyrogoyf,
    //    dealing 1 damage to P1.
    let opp_life_before = life(&state, P1);
    let vandal = put(&mut state, P0, "Masked Vandal", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::G], 1);
    cast(&mut state, vandal, &[]);
    settle_with(&mut state, |_, decision| match decision {
        Decision::ChooseTargets { legal_targets, .. }
            if legal_targets.contains(&Target::Player(P1)) =>
        {
            Action::ChooseTarget(Target::Player(P1))
        }
        other => first_answer(other),
    });
    assert_eq!(life(&state, P1), opp_life_before - 1);

    // 4. Opponent's Nethergoyf entering does NOT trigger P0's Pyrogoyf.
    pass_until(&mut state, |s| {
        s.active_player == P1 && s.step == Step::Main1
    });
    let opp_nether = put(&mut state, P1, "Nethergoyf", Zone::Hand);
    pool(&mut state, P1, &[ManaColor::B], 0);
    cast(&mut state, opp_nether, &[]);
    settled(&mut state);
    assert_eq!(zone(&state, opp_nether), Zone::Battlefield);
}

#[test]
fn pyrogoyf_uses_lki_when_entering_lhurgoyf_dies_and_respects_torpor_orb_and_recheck() {
    // 1. Entering Barrowgoyf dies while Pyrogoyf's trigger is on the stack:
    //    trigger still deals Barrowgoyf's LKI power (2) with lifelink!
    let mut state = plains();
    put(&mut state, P0, "Plains", Zone::Graveyard);
    put(&mut state, P1, "Sol Ring", Zone::Graveyard);
    put(&mut state, P0, "Pyrogoyf", Zone::Battlefield);
    let barrow = put(&mut state, P0, "Barrowgoyf", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::B], 2);
    cast(&mut state, barrow, &[]);

    let mut trigger_on_stack = false;
    for _ in 0..50 {
        match next(&mut state) {
            Decision::ChooseTargets { legal_targets, .. } => {
                assert!(legal_targets.contains(&Target::Player(P1)));
                act(&mut state, Action::ChooseTarget(Target::Player(P1)));
            }
            Decision::CastSpellOrPass { .. }
                if zone(&state, barrow) == Zone::Battlefield && !state.stack.is_empty() =>
            {
                trigger_on_stack = true;
                break;
            }
            Decision::CastSpellOrPass { .. } => act(&mut state, Action::Pass),
            other => panic!("unexpected {other:?}"),
        }
    }
    assert!(trigger_on_stack);
    // P1 exiles Barrowgoyf before Pyrogoyf's trigger resolves (it had power 2
    // and lifelink on the battlefield).
    let life_before_p0 = life(&state, P0);
    let life_before_p1 = life(&state, P1);
    state.priority_player = P1;
    let plow = put(&mut state, P1, "Swords to Plowshares", Zone::Hand);
    pool(&mut state, P1, &[ManaColor::W], 0);
    cast(&mut state, plow, &[Target::Object(barrow)]);
    settled(&mut state);
    assert_eq!(zone(&state, barrow), Zone::Exile);
    // P0 gained 2 from Swords to Plowshares AND 2 from Barrowgoyf's LKI lifelink!
    assert_eq!(life(&state, P0), life_before_p0 + 4);
    assert_eq!(life(&state, P1), life_before_p1 - 2);

    // 2. Target legality recheck: if target creature leaves before resolution,
    //    Pyrogoyf's trigger fizzles cleanly.
    let mut state = plains();
    put(&mut state, P0, "Plains", Zone::Graveyard);
    put(&mut state, P1, "Sol Ring", Zone::Graveyard);
    let opp_elf = put(&mut state, P1, "Elvish Mystic", Zone::Battlefield);
    let pyro = put(&mut state, P0, "Pyrogoyf", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::R], 3);
    cast(&mut state, pyro, &[]);
    let mut targeted = false;
    for _ in 0..50 {
        match next(&mut state) {
            Decision::ChooseTargets { legal_targets, .. } => {
                assert!(legal_targets.contains(&Target::Object(opp_elf)));
                act(&mut state, Action::ChooseTarget(Target::Object(opp_elf)));
                targeted = true;
            }
            Decision::CastSpellOrPass { .. } if targeted => break,
            Decision::CastSpellOrPass { .. } => act(&mut state, Action::Pass),
            other => panic!("unexpected {other:?}"),
        }
    }
    assert!(targeted);
    event::propose_and_commit(&mut state, ProposedEvent::zone_change(opp_elf, Zone::Exile));
    settled(&mut state);
    assert_eq!(zone(&state, opp_elf), Zone::Exile);

    // 3. Torpor Orb suppresses Pyrogoyf's ETB trigger.
    let mut state = plains();
    put(&mut state, P0, "Plains", Zone::Graveyard);
    put(&mut state, P1, "Torpor Orb", Zone::Battlefield);
    let pyro = put(&mut state, P0, "Pyrogoyf", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::R], 3);
    cast(&mut state, pyro, &[]);
    settled(&mut state);
    assert_eq!(zone(&state, pyro), Zone::Battlefield);
    assert_eq!(life(&state, P1), 20);
}

// ---- Elite Spellbinder ---------------------------------------------------------

#[test]
fn elite_spellbinder_exiles_optional_nonland_with_permanent_plus_two_tax() {
    // 1. Exiling a nonland card grants owner permanent play permission with +{2}
    //    tax that persists even after Spellbinder dies, and does not tax other
    //    copies cast from hand.
    let mut state = plains();
    let opp_land = put(&mut state, P1, "Mountain", Zone::Hand);
    let opp_bolt_exiled = put(&mut state, P1, "Lightning Bolt", Zone::Hand);
    let opp_bolt_hand = put(&mut state, P1, "Lightning Bolt", Zone::Hand);
    let spellbinder = put(&mut state, P0, "Elite Spellbinder", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::W], 2);
    cast(&mut state, spellbinder, &[]);
    let mut offered_optional = false;
    settle_with(&mut state, |_, decision| match decision {
        Decision::ChooseTargets { legal_targets, .. } => {
            assert_eq!(legal_targets, vec![Target::Player(P1)]);
            Action::ChooseTarget(Target::Player(P1))
        }
        Decision::ChooseEffectTargets {
            legal_targets,
            can_finish,
            min_targets,
            max_targets,
            ..
        } => {
            assert!(can_finish, "exiling from hand is optional");
            assert_eq!(min_targets, 0);
            assert_eq!(max_targets, 1);
            assert!(legal_targets.contains(&Target::Object(opp_bolt_exiled)));
            assert!(
                !legal_targets.contains(&Target::Object(opp_land)),
                "lands cannot be exiled by Elite Spellbinder"
            );
            offered_optional = true;
            Action::ChooseEffectTarget(Target::Object(opp_bolt_exiled))
        }
        other => first_answer(other),
    });
    assert!(offered_optional);
    assert_eq!(zone(&state, spellbinder), Zone::Battlefield);
    assert_eq!(zone(&state, opp_bolt_exiled), Zone::Exile);
    assert_eq!(zone(&state, opp_bolt_hand), Zone::Hand);
    assert_eq!(zone(&state, opp_land), Zone::Hand);

    // Kill Spellbinder: exiled card stays exiled and remains castable by owner.
    let kill = put(&mut state, P0, "Lightning Bolt", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::R], 0);
    cast(&mut state, kill, &[Target::Object(spellbinder)]);
    settled(&mut state);
    assert_eq!(zone(&state, spellbinder), Zone::Graveyard);
    assert_eq!(zone(&state, opp_bolt_exiled), Zone::Exile);

    // Advance to P1's turn (proving permission lasts across turns).
    pass_until(&mut state, |s| {
        s.active_player == P1 && s.step == Step::Main1
    });

    // With {R} alone: hand Bolt IS castable, exiled Bolt is NOT castable ({2}{R} needed).
    pool(&mut state, P1, &[ManaColor::R], 0);
    assert!(castable(&mut state, opp_bolt_hand));
    assert!(
        !castable(&mut state, opp_bolt_exiled),
        "Spellbinder tax requires {{2}}{{R}}"
    );

    // With {1}{R}: exiled Bolt is STILL not castable.
    pool(&mut state, P1, &[], 1);
    assert!(!castable(&mut state, opp_bolt_exiled));

    // With {2}{R}: exiled Bolt IS castable and consumes all {2}{R}!
    pool(&mut state, P1, &[], 1);
    assert!(castable(&mut state, opp_bolt_exiled));
    cast(&mut state, opp_bolt_exiled, &[Target::Player(P0)]);
    settled(&mut state);
    assert_eq!(life(&state, P0), 17);
    assert_eq!(mana(&state, P1, ManaColor::R), 0);
    assert_eq!(mana(&state, P1, ManaColor::C), 0);
    assert_eq!(zone(&state, opp_bolt_exiled), Zone::Graveyard);

    // 2. Optional decline leaves opponent's hand untouched.
    let mut state = plains();
    let opp_ring = put(&mut state, P1, "Sol Ring", Zone::Hand);
    let spellbinder = put(&mut state, P0, "Elite Spellbinder", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::W], 2);
    cast(&mut state, spellbinder, &[]);
    settle_with(&mut state, |_, decision| match decision {
        Decision::ChooseTargets { .. } => Action::ChooseTarget(Target::Player(P1)),
        Decision::ChooseEffectTargets {
            can_finish: true, ..
        } => Action::FinishEffectSelection,
        other => first_answer(other),
    });
    assert_eq!(zone(&state, opp_ring), Zone::Hand);

    // 3. Opponent with only lands in hand settles cleanly with no exile prompt.
    let mut state = plains();
    let only_land = put(&mut state, P1, "Plains", Zone::Hand);
    let spellbinder = put(&mut state, P0, "Elite Spellbinder", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::W], 2);
    cast(&mut state, spellbinder, &[]);
    settle_first(&mut state);
    assert_eq!(zone(&state, only_land), Zone::Hand);

    // 4. Opponent with hexproof (Leyline of Sanctity) cannot be targeted.
    let mut state = plains();
    put(&mut state, P1, "Leyline of Sanctity", Zone::Battlefield);
    let opp_ring = put(&mut state, P1, "Sol Ring", Zone::Hand);
    let spellbinder = put(&mut state, P0, "Elite Spellbinder", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::W], 2);
    cast(&mut state, spellbinder, &[]);
    settled(&mut state);
    assert_eq!(zone(&state, spellbinder), Zone::Battlefield);
    assert_eq!(zone(&state, opp_ring), Zone::Hand);
}

// ---- Wan Shi Tong, All-Knowing & Spirit Token ----------------------------------

#[test]
fn wan_shi_tong_places_a_same_incarnation_target_that_became_a_copy() {
    let mut state = plains();
    let curie = put(
        &mut state,
        P1,
        "Curie, Emergent Intelligence",
        Zone::Battlefield,
    );
    let dreadnought = put(&mut state, P1, "Phyrexian Dreadnought", Zone::Battlefield);
    let owl = put(&mut state, P0, "Wan Shi Tong, All-Knowing", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::U, ManaColor::U], 3);
    pool(&mut state, P1, &[ManaColor::U], 1);
    cast(&mut state, owl, &[]);
    pass_until(&mut state, |state| zone(state, owl) == Zone::Battlefield);
    choose_target(&mut state, Target::Object(curie));
    assert!(matches!(
        next(&mut state),
        Decision::CastSpellOrPass { player: P0, .. }
    ));
    act(&mut state, Action::Pass);
    assert!(activatable(&mut state, curie, 0));
    act(&mut state, Action::ActivateAbility(curie, 0));
    if let Decision::ChooseCostTargets { candidates, .. } = next(&mut state) {
        assert!(candidates.contains(&dreadnought));
        act(&mut state, Action::ChooseCostTarget(dreadnought));
    }
    let mut placed = false;
    settle_with(&mut state, |state, decision| match decision {
        Decision::ChooseEffectOption { player: P1, .. } => {
            assert_eq!(
                state.objects.get(curie).card_def,
                id("Phyrexian Dreadnought")
            );
            placed = true;
            Action::ChooseEffectOption(0)
        }
        other => first_answer(other),
    });
    assert!(placed);
    assert_eq!(state.players[1].library.get(1).copied(), Some(curie));
}

#[test]
fn wan_shi_tong_all_knowing_tuck_owner_chooses_second_or_bottom_and_creates_spirits() {
    // Option 0: target's OWNER (P1) chooses second from top; Wan Shi Tong
    // triggers once and creates two 1/1 colorless Spirit tokens.
    let mut state = plains();
    let opp_ring = put(&mut state, P1, "Sol Ring", Zone::Battlefield);
    let wst = put(&mut state, P0, "Wan Shi Tong, All-Knowing", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::U, ManaColor::U], 3);
    cast(&mut state, wst, &[]);
    let mut owner_prompted = false;
    settle_with(&mut state, |_, decision| match decision {
        Decision::ChooseTargets { legal_targets, .. } => {
            assert!(legal_targets.contains(&Target::Object(opp_ring)));
            Action::ChooseTarget(Target::Object(opp_ring))
        }
        Decision::ChooseEffectOption {
            player,
            option_count,
            ..
        } => {
            assert_eq!(
                player, P1,
                "target's OWNER chooses second from top or bottom"
            );
            assert_eq!(option_count, 2);
            owner_prompted = true;
            Action::ChooseEffectOption(0)
        }
        other => first_answer(other),
    });
    assert!(owner_prompted);
    assert_eq!(zone(&state, opp_ring), Zone::Library);
    assert_eq!(
        state.players[1].library.get(1).copied(),
        Some(opp_ring),
        "option 0 puts target second from top of owner's library"
    );
    let spirits = named(&state, P0, "Wan Shi Tong Spirit Token");
    assert_eq!(
        spirits.len(),
        2,
        "tucking one card creates two Spirit tokens"
    );
    for spirit in spirits {
        assert_eq!(power_toughness(&state, spirit), (1, 1));
        assert!(engine::has_effective_subtype(
            &state,
            spirit,
            Subtype::Spirit
        ));
        assert_eq!(engine::effective_name(&state, spirit), "Spirit Token");
    }

    // Option 1: target's OWNER (P1) chooses bottom of library.
    let mut state = plains();
    let opp_ring = put(&mut state, P1, "Sol Ring", Zone::Battlefield);
    let wst = put(&mut state, P0, "Wan Shi Tong, All-Knowing", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::U, ManaColor::U], 3);
    cast(&mut state, wst, &[]);
    settle_with(&mut state, |_, decision| match decision {
        Decision::ChooseTargets { .. } => Action::ChooseTarget(Target::Object(opp_ring)),
        Decision::ChooseEffectOption { player: P1, .. } => Action::ChooseEffectOption(1),
        other => first_answer(other),
    });
    assert_eq!(
        state.players[1].library.last().copied(),
        Some(opp_ring),
        "option 1 puts target on the bottom of owner's library"
    );
    assert_eq!(named(&state, P0, "Wan Shi Tong Spirit Token").len(), 2);
}

/// #945 (r1 census E31821, D70644): Abhorrent Oculus manifests an Island,
/// and Wan Shi Tong's entry trigger targets it. The face-down permanent is a
/// 2/2 creature without the land type (CR 708.2a), so it stays a legal
/// nonland target as the trigger resolves (CR 608.2b), and the owner's
/// placement choice checks the same characteristics the targeting did.
#[test]
fn wan_shi_tong_all_knowing_tucks_a_manifested_land() {
    let mut state = game(&["Island"; 30]);
    for _ in 0..6 {
        put(&mut state, P0, "Island", Zone::Graveyard);
    }
    let oculus = put(&mut state, P0, "Abhorrent Oculus", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::U], 2);
    cast(&mut state, oculus, &[]);
    settle_first(&mut state);
    assert_eq!(zone(&state, oculus), Zone::Battlefield);
    pass_until(&mut state, |state| {
        state.active_player == P1 && state.step == Step::Main1
    });
    let manifested: Vec<ObjectId> = state.players[0]
        .battlefield
        .iter()
        .copied()
        .filter(|&object| state.objects.get(object).v4.face_down_v1.is_some())
        .collect();
    let [land] = manifested[..] else {
        panic!("Oculus manifested {manifested:?}");
    };
    assert!(CARD_DEFS[state.objects.get(land).card_def as usize].has_type(CardType::Land));
    assert!(!engine::object_has_type(&state, land, CardType::Land));
    assert!(engine::object_has_type(&state, land, CardType::Creature));

    let wst = put(&mut state, P1, "Wan Shi Tong, All-Knowing", Zone::Hand);
    pool(&mut state, P1, &[ManaColor::U, ManaColor::U], 3);
    cast(&mut state, wst, &[]);
    let mut owner_prompted = false;
    settle_with(&mut state, |_, decision| match decision {
        Decision::ChooseTargets { legal_targets, .. } => {
            assert!(legal_targets.contains(&Target::Object(land)));
            Action::ChooseTarget(Target::Object(land))
        }
        Decision::ChooseEffectOption {
            player,
            option_count,
            ..
        } => {
            assert_eq!(
                (player, option_count),
                (P0, 2),
                "the land's owner places it"
            );
            owner_prompted = true;
            Action::ChooseEffectOption(1)
        }
        other => first_answer(other),
    });
    assert!(owner_prompted);
    assert_eq!(zone(&state, land), Zone::Library);
    assert_eq!(state.players[0].library.last().copied(), Some(land));
    assert_eq!(named(&state, P1, "Wan Shi Tong Spirit Token").len(), 2);
}

#[test]
fn wan_shi_tong_all_knowing_batched_library_trigger_and_non_triggers() {
    // 1. Brainstorm puts two cards back into the library in one batch ->
    //    triggers ONCE (2 Spirit tokens, not 4).
    let mut state = plains();
    put(
        &mut state,
        P0,
        "Wan Shi Tong, All-Knowing",
        Zone::Battlefield,
    );
    let brainstorm = put(&mut state, P0, "Brainstorm", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::U], 0);
    cast(&mut state, brainstorm, &[]);
    settle_with(&mut state, |_, decision| match decision {
        Decision::ChooseEffectTargets { legal_targets, .. } => {
            Action::ChooseEffectTarget(legal_targets[0])
        }
        other => first_answer(other),
    });
    assert_eq!(
        named(&state, P0, "Wan Shi Tong Spirit Token").len(),
        2,
        "putting two cards into library simultaneously triggers once"
    );

    // 2. Putting a TOKEN into a library does NOT trigger Wan Shi Tong.
    let mut state = plains();
    let wst = put(&mut state, P0, "Wan Shi Tong, All-Knowing", Zone::Hand);
    let opp_token = token(&mut state, P1, "Wan Shi Tong Spirit Token");
    pool(&mut state, P0, &[ManaColor::U, ManaColor::U], 3);
    cast(&mut state, wst, &[]);
    settle_with(&mut state, |_, decision| match decision {
        Decision::ChooseTargets { .. } => Action::ChooseTarget(Target::Object(opp_token)),
        Decision::ChooseEffectOption { .. } => Action::ChooseEffectOption(1),
        other => first_answer(other),
    });
    assert_eq!(
        named(&state, P0, "Wan Shi Tong Spirit Token").len(),
        0,
        "tokens entering a library do not trigger 'one or more cards'"
    );

    // 3. Shuffling a library alone does NOT trigger Wan Shi Tong.
    let mut state = plains();
    put(
        &mut state,
        P0,
        "Wan Shi Tong, All-Knowing",
        Zone::Battlefield,
    );
    let delta = put(&mut state, P0, "Polluted Delta", Zone::Battlefield);
    activate(&mut state, delta, 0, &[]);
    settle_first(&mut state);
    assert_eq!(named(&state, P0, "Wan Shi Tong Spirit Token").len(), 0);

    // 4. Wan Shi Tong tucking ITSELF does NOT trigger its Spirit ability (CR 603.6c).
    let mut state = plains();
    let wst = put(&mut state, P0, "Wan Shi Tong, All-Knowing", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::U, ManaColor::U], 3);
    cast(&mut state, wst, &[]);
    settle_with(&mut state, |_, decision| match decision {
        Decision::ChooseTargets { legal_targets, .. } => {
            assert!(legal_targets.contains(&Target::Object(wst)));
            Action::ChooseTarget(Target::Object(wst))
        }
        Decision::ChooseEffectOption { .. } => Action::ChooseEffectOption(1),
        other => first_answer(other),
    });
    assert_eq!(zone(&state, wst), Zone::Library);
    assert_eq!(
        named(&state, P0, "Wan Shi Tong Spirit Token").len(),
        0,
        "Wan Shi Tong is no longer on the battlefield when it enters the library"
    );
}

#[test]
fn wan_shi_tong_spirit_token_combat_restriction() {
    // 1. Spirit token attacking: cannot be blocked by non-Spirit, CAN be blocked
    //    by a Spirit or a Changeling.
    let mut state = plains();
    let spirit_token = token(&mut state, P0, "Wan Shi Tong Spirit Token");
    let opp_elf = put(&mut state, P1, "Elvish Mystic", Zone::Battlefield);
    let opp_spirit = put(&mut state, P1, "Skyclave Apparition", Zone::Battlefield);
    let opp_changeling = put(&mut state, P1, "Masked Vandal", Zone::Battlefield);
    let blockers = legal_blockers(&mut state, spirit_token);
    assert!(
        !blockers.contains(&opp_elf),
        "non-Spirit cannot block Spirit token"
    );
    assert!(
        blockers.contains(&opp_spirit),
        "Spirit can block Spirit token"
    );
    assert!(
        blockers.contains(&opp_changeling),
        "Changeling counts as Spirit and can block Spirit token"
    );

    // 2. Non-Spirit attacking: Spirit token CANNOT block it.
    let mut state = plains();
    let elf = put(&mut state, P0, "Elvish Mystic", Zone::Battlefield);
    let opp_spirit_token = token(&mut state, P1, "Wan Shi Tong Spirit Token");
    let blockers = legal_blockers(&mut state, elf);
    assert!(
        !blockers.contains(&opp_spirit_token),
        "Spirit token cannot block non-Spirit attacker"
    );

    // 3. Spirit or Changeling attacking: Spirit token CAN block it.
    let mut state = plains();
    let spirit_atk = put(&mut state, P0, "Skyclave Apparition", Zone::Battlefield);
    let opp_spirit_token = token(&mut state, P1, "Wan Shi Tong Spirit Token");
    assert!(legal_blockers(&mut state, spirit_atk).contains(&opp_spirit_token));

    let mut state = plains();
    let changeling_atk = put(&mut state, P0, "Masked Vandal", Zone::Battlefield);
    let opp_spirit_token = token(&mut state, P1, "Wan Shi Tong Spirit Token");
    assert!(legal_blockers(&mut state, changeling_atk).contains(&opp_spirit_token));
}

// ---- Wan Shi Tong, Librarian ---------------------------------------------------

#[test]
fn wan_shi_tong_librarian_flash_etb_counters_and_rounded_down_draws() {
    // 1. Flash: castable on opponent's turn.
    let mut state = plains();
    state.active_player = P1;
    state.priority_player = P0;
    let flash_lib = put(&mut state, P0, "Wan Shi Tong, Librarian", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::U, ManaColor::U], 0);
    assert!(castable(&mut state, flash_lib), "Librarian has Flash");

    // 2. Cast with X = 0: 0 counters (1/1), 0 draws.
    let mut state = plains();
    let lib0 = put(&mut state, P0, "Wan Shi Tong, Librarian", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::U, ManaColor::U], 0);
    cast(&mut state, lib0, &[]);
    settled(&mut state);
    assert_eq!(power_toughness(&state, lib0), (1, 1));
    assert_eq!(state.players[0].hand.len(), 0);

    // 3. Cast with X = 3: 3 +1/+1 counters (4/4), draws floor(3/2) = 1 card.
    let mut state = plains();
    let lib3 = put(&mut state, P0, "Wan Shi Tong, Librarian", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::U, ManaColor::U], 3);
    cast(&mut state, lib3, &[]);
    settle_option(&mut state, 3);
    assert_eq!(power_toughness(&state, lib3), (4, 4));
    assert_eq!(state.objects.get(lib3).counters.plus1_plus1, 3);
    assert_eq!(state.players[0].hand.len(), 1);

    // 4. Cast with X = 4, then killed in response to ETB: still draws 4/2 = 2 cards!
    let mut state = plains();
    let lib4 = put(&mut state, P0, "Wan Shi Tong, Librarian", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::U, ManaColor::U], 4);
    cast(&mut state, lib4, &[]);
    let mut etb_on_stack = false;
    for _ in 0..50 {
        match next(&mut state) {
            Decision::ChooseEffectOption { option_count, .. } => {
                assert_eq!(option_count, 5, "options 0..=4");
                act(&mut state, Action::ChooseEffectOption(4));
            }
            Decision::CastSpellOrPass { .. }
                if zone(&state, lib4) == Zone::Battlefield && !state.stack.is_empty() =>
            {
                etb_on_stack = true;
                break;
            }
            Decision::CastSpellOrPass { .. } => act(&mut state, Action::Pass),
            other => panic!("unexpected {other:?}"),
        }
    }
    assert!(etb_on_stack);
    opponent_bolts(&mut state, Target::Object(lib4));
    settled(&mut state);
    assert_eq!(zone(&state, lib4), Zone::Graveyard);
    assert_eq!(
        state.players[0].hand.len(),
        2,
        "ETB still draws X/2 cards after Librarian leaves the battlefield"
    );

    // 5. Flickered with Ephemerate (not cast): X = 0, 0 counters, 0 draws.
    let mut state = plains();
    let lib_flicker = put(&mut state, P0, "Wan Shi Tong, Librarian", Zone::Battlefield);
    let ephem = put(&mut state, P0, "Ephemerate", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::W], 0);
    cast(&mut state, ephem, &[Target::Object(lib_flicker)]);
    settled(&mut state);
    assert_eq!(zone(&state, lib_flicker), Zone::Battlefield);
    assert_eq!(state.objects.get(lib_flicker).counters.plus1_plus1, 0);
    assert_eq!(state.players[0].hand.len(), 0);
}

#[test]
fn wan_shi_tong_librarian_triggers_on_opponent_searches_and_supports_draw_replacement() {
    // 1. Opponent cracking Polluted Delta triggers Librarian (+1/+1 counter and draw 1).
    let mut state = game(&["Island"; 10]);
    let librarian = put(&mut state, P0, "Wan Shi Tong, Librarian", Zone::Battlefield);
    let opp_delta = put(&mut state, P1, "Polluted Delta", Zone::Battlefield);
    let own_delta = put(&mut state, P0, "Polluted Delta", Zone::Battlefield);

    // P0's OWN search does NOT trigger P0's Librarian.
    activate(&mut state, own_delta, 0, &[]);
    settle_first(&mut state);
    assert_eq!(state.objects.get(librarian).counters.plus1_plus1, 0);
    assert_eq!(state.players[0].hand.len(), 0);

    // P1's Polluted Delta search DOES trigger P0's Librarian.
    pass_until(&mut state, |s| {
        s.active_player == P1 && s.step == Step::Main1
    });
    let hand_before = state.players[0].hand.len();
    activate(&mut state, opp_delta, 0, &[]);
    settle_first(&mut state);
    assert_eq!(state.objects.get(librarian).counters.plus1_plus1, 1);
    assert_eq!(power_toughness(&state, librarian), (2, 2));
    assert_eq!(state.players[0].hand.len(), hand_before + 1);

    // P1 casting Demonic Tutor also triggers Librarian (even with fail-to-find on empty library).
    state.players[1].library.clear();
    let tutor = put(&mut state, P1, "Demonic Tutor", Zone::Hand);
    pool(&mut state, P1, &[ManaColor::B], 1);
    cast(&mut state, tutor, &[]);
    settle_first(&mut state);
    assert_eq!(state.objects.get(librarian).counters.plus1_plus1, 2);
    assert_eq!(state.players[0].hand.len(), hand_before + 2);

    // 2. Resumable draw supports Dredge replacement (Stinkweed Imp) and Narset.
    let mut state = plains();
    let imp = put(&mut state, P0, "Stinkweed Imp", Zone::Graveyard);
    let lib = put(&mut state, P0, "Wan Shi Tong, Librarian", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::U, ManaColor::U], 2);
    cast(&mut state, lib, &[]);
    let mut dredged = false;
    settle_with(&mut state, |_, decision| match decision {
        Decision::ChooseEffectOption { .. } => Action::ChooseEffectOption(2),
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
    assert!(dredged, "Librarian ETB draw must use resumable draw hook");
    assert!(hand_contains(&state, P0, imp));
}

// ---- Thieving Skydiver ---------------------------------------------------------

#[test]
fn thieving_skydiver_kicker_x_forbids_zero_and_steals_artifact_and_attaches_equipment() {
    // 1. With only {1}{U}, kicker is NOT offered (X can't be 0) and Skydiver
    //    enters unkicked with no ETB trigger.
    let mut state = plains();
    let opp_ring = put(&mut state, P1, "Sol Ring", Zone::Battlefield);
    let skydiver = put(&mut state, P0, "Thieving Skydiver", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::U], 1);
    cast(&mut state, skydiver, &[]);
    settled(&mut state);
    assert_eq!(zone(&state, skydiver), Zone::Battlefield);
    assert_eq!(state.objects.get(opp_ring).controller, P1);

    // 2. With {2}{U} (max X = 1), ChooseKicker IS offered; kicking auto-selects
    //    X = 1, can target MV <= 1 (Sol Ring) and CANNOT target MV 2 (Jitte).
    let mut state = plains();
    let opp_ring = put(&mut state, P1, "Sol Ring", Zone::Battlefield);
    let opp_jitte = put(&mut state, P1, "Umezawa's Jitte", Zone::Battlefield);
    let skydiver = put(&mut state, P0, "Thieving Skydiver", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::U], 2);
    cast(&mut state, skydiver, &[]);
    let mut saw_kicker = false;
    let mut saw_etb_targets = false;
    settle_with(&mut state, |_, decision| match decision {
        Decision::ChooseKicker { .. } => {
            saw_kicker = true;
            Action::ChooseKicker(true)
        }
        Decision::ChooseTargets { legal_targets, .. } => {
            assert!(legal_targets.contains(&Target::Object(opp_ring)));
            assert!(
                !legal_targets.contains(&Target::Object(opp_jitte)),
                "MV 2 artifact is illegal when X = 1"
            );
            saw_etb_targets = true;
            Action::ChooseTarget(Target::Object(opp_ring))
        }
        other => panic!("unexpected {other:?}"),
    });
    assert!(saw_kicker && saw_etb_targets);
    assert_eq!(state.objects.get(opp_ring).controller, P0);
    assert_eq!(state.objects.get(opp_jitte).controller, P1);

    // 3. With {3}{U} (max X = 2), ChooseEffectOption offers exactly 2 options
    //    (option 0 => X=1, option 1 => X=2; option 2 rejected). Choosing X = 2
    //    steals opponent's equipped Umezawa's Jitte, detaches it from opponent's
    //    creature, and attaches it to Skydiver!
    let mut state = plains();
    let opp_elf = put(&mut state, P1, "Elvish Mystic", Zone::Battlefield);
    let opp_jitte = put(&mut state, P1, "Umezawa's Jitte", Zone::Battlefield);
    let elf_zcc = state.objects.get(opp_elf).zone_change_count;
    state.objects.get_mut(opp_jitte).v4.attached_to = Some(mtg_kernel::state::ObjectLinkV4 {
        object: opp_elf,
        zone_change_count: elf_zcc,
    });
    state.objects.get_mut(opp_elf).attachments.push(opp_jitte);
    let skydiver = put(&mut state, P0, "Thieving Skydiver", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::U], 3);
    cast(&mut state, skydiver, &[]);
    assert!(matches!(next(&mut state), Decision::ChooseKicker { .. }));
    act(&mut state, Action::ChooseKicker(true));
    assert!(matches!(
        next(&mut state),
        Decision::ChooseEffectOption {
            option_count: 2,
            ..
        }
    ));
    assert!(
        engine::step(&mut state, Action::ChooseEffectOption(2)).is_err(),
        "out-of-range X option must be rejected"
    );
    act(&mut state, Action::ChooseEffectOption(1));
    settle_choosing(&mut state, opp_jitte);
    assert_eq!(state.objects.get(opp_jitte).controller, P0);
    assert!(
        !state.objects.get(opp_elf).attachments.contains(&opp_jitte),
        "Jitte detached from opponent's creature"
    );
    assert!(
        state.objects.get(skydiver).attachments.contains(&opp_jitte),
        "stolen Equipment attaches to Thieving Skydiver"
    );

    // 4. Declining kicker when payable casts unkicked with no ETB trigger.
    let mut state = plains();
    let opp_ring = put(&mut state, P1, "Sol Ring", Zone::Battlefield);
    let skydiver = put(&mut state, P0, "Thieving Skydiver", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::U], 3);
    cast(&mut state, skydiver, &[]);
    assert!(matches!(next(&mut state), Decision::ChooseKicker { .. }));
    act(&mut state, Action::ChooseKicker(false));
    settled(&mut state);
    assert_eq!(state.objects.get(opp_ring).controller, P1);

    // 5. Skydiver dies in response to ETB: still gains control of Equipment,
    //    without attaching.
    let mut state = plains();
    let opp_jitte = put(&mut state, P1, "Umezawa's Jitte", Zone::Battlefield);
    let skydiver = put(&mut state, P0, "Thieving Skydiver", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::U], 3);
    cast(&mut state, skydiver, &[]);
    let mut etb_on_stack = false;
    for _ in 0..50 {
        match next(&mut state) {
            Decision::ChooseKicker { .. } => act(&mut state, Action::ChooseKicker(true)),
            Decision::ChooseEffectOption { .. } => act(&mut state, Action::ChooseEffectOption(1)),
            Decision::ChooseTargets { .. } => {
                act(&mut state, Action::ChooseTarget(Target::Object(opp_jitte)));
            }
            Decision::CastSpellOrPass { .. }
                if zone(&state, skydiver) == Zone::Battlefield && !state.stack.is_empty() =>
            {
                etb_on_stack = true;
                break;
            }
            Decision::CastSpellOrPass { .. } => act(&mut state, Action::Pass),
            other => panic!("unexpected {other:?}"),
        }
    }
    assert!(etb_on_stack);
    opponent_bolts(&mut state, Target::Object(skydiver));
    settled(&mut state);
    assert_eq!(zone(&state, skydiver), Zone::Graveyard);
    assert_eq!(
        state.objects.get(opp_jitte).controller,
        P0,
        "control change still occurs if Skydiver left before resolution"
    );
}

// ---- Zirda, the Dawnwaker ------------------------------------------------------

#[test]
fn zirda_companion_validation_and_special_action() {
    let zirda = id("Zirda, the Dawnwaker");
    let ids = |names: &[&str]| names.iter().map(|n| id(n)).collect::<Vec<_>>();

    // Valid Zirda deck: lands, mana rocks, Equipment, creatures with activated
    // abilities (tap, cycling, channel, unearth), planeswalkers, and nonpermanents.
    assert_eq!(
        companion_condition_met(
            zirda,
            &ids(&[
                "Plains",
                "Mountain",
                "Plateau",
                "Polluted Delta",
                "Sol Ring",
                "Basalt Monolith",
                "Skullclamp",
                "Umezawa's Jitte",
                "Elvish Mystic",
                "Mother of Runes",
                "Hollow One",
                "Twinshot Sniper",
                "Phyrexian Dragon Engine",
                "Jace, the Mind Sculptor",
                "Lightning Bolt",
                "Demonic Tutor",
            ])
        ),
        Some(true)
    );

    // Every permanent lacking a front-face activated ability is rejected.
    for invalid in [
        "Pyrogoyf",
        "Barrowgoyf",
        "Urza's Saga",
        "Sanctum Lurker",
        "Avatar of Burgeoning Echoes",
        "Unholy Annex // Ritual Chamber",
        "Witch Enchanter",
        "Boggart Trawler",
        "Tamiyo, Inquisitive Student",
        "Lurrus of the Dream-Den",
        "Lutri, the Spellchaser",
        "Torpor Orb",
        "Sylvan Library",
    ] {
        assert_eq!(
            companion_condition_met(zirda, &ids(&["Plains", invalid])),
            Some(false),
            "{invalid} must fail Zirda's companion condition"
        );
    }

    // Companion {3} special action puts Zirda from exile into hand.
    let mut state = plains();
    add_companions(&mut state, [Some(zirda), None]);
    let companion = *state.exile.last().unwrap();
    assert_eq!(zone(&state, companion), Zone::Exile);
    pool(&mut state, P0, &[], 2);
    assert!(
        !activatable(&mut state, companion, 0),
        "{{3}} not yet payable"
    );
    pool(&mut state, P0, &[], 1);
    assert!(activatable(&mut state, companion, 0));
    act(&mut state, Action::ActivateAbility(companion, 0));
    assert_eq!(zone(&state, companion), Zone::Hand);
    assert!(hand_contains(&state, P0, companion));
    assert_eq!(mana(&state, P0, ManaColor::C), 0);
}

#[test]
fn zirda_reduces_nonmana_activated_abilities_across_zones_and_skips_mana_abilities() {
    // 1. Battlefield: Basalt Monolith untap ({3}) costs {1} with Zirda.
    let mut state = plains();
    put(&mut state, P0, "Zirda, the Dawnwaker", Zone::Battlefield);
    let monolith = put(&mut state, P0, "Basalt Monolith", Zone::Battlefield);
    state.objects.get_mut(monolith).tapped = true;
    assert!(
        !activatable(&mut state, monolith, 0),
        "cannot reduce below 1 mana"
    );
    pool(&mut state, P0, &[], 1);
    assert!(activatable(&mut state, monolith, 0));
    activate(&mut state, monolith, 0, &[]);
    settled(&mut state);
    assert!(!state.objects.get(monolith).tapped);
    assert_eq!(mana(&state, P0, ManaColor::C), 0);

    // 2. Floor of 1 mana: Skullclamp Equip ({1}) stays {1}; Umezawa's Jitte
    //    Equip ({2}) becomes {1}.
    let mut state = plains();
    let zirda = put(&mut state, P0, "Zirda, the Dawnwaker", Zone::Battlefield);
    let clamp = put(&mut state, P0, "Skullclamp", Zone::Battlefield);
    let jitte = put(&mut state, P0, "Umezawa's Jitte", Zone::Battlefield);
    assert!(
        !activatable(&mut state, clamp, 0),
        "{{1}} cannot become {{0}}"
    );
    assert!(
        !activatable(&mut state, jitte, 3),
        "{{2}} cannot become {{0}}"
    );
    pool(&mut state, P0, &[], 1);
    assert!(activatable(&mut state, clamp, 0));
    assert!(activatable(&mut state, jitte, 3));
    activate(&mut state, jitte, 3, &[Target::Object(zirda)]);
    settled(&mut state);
    assert!(state.objects.get(zirda).attachments.contains(&jitte));

    // 3. Hand Cycling ({2} -> {1}) and Channel ({1}{R} -> {R}).
    let mut state = plains();
    put(&mut state, P0, "Zirda, the Dawnwaker", Zone::Battlefield);
    let hollow = put(&mut state, P0, "Hollow One", Zone::Hand);
    let sniper = put(&mut state, P0, "Twinshot Sniper", Zone::Hand);
    assert!(!activatable(&mut state, hollow, 0));
    pool(&mut state, P0, &[], 1);
    assert!(
        activatable(&mut state, hollow, 0),
        "Cycling {{2}} reduced to {{1}}"
    );
    activate(&mut state, hollow, 0, &[]);
    settled(&mut state);
    assert_eq!(zone(&state, hollow), Zone::Graveyard);

    pool(&mut state, P0, &[ManaColor::R], 0);
    assert!(
        activatable(&mut state, sniper, 0),
        "Channel {{1}}{{R}} reduced to {{R}}"
    );
    activate(&mut state, sniper, 0, &[Target::Player(P1)]);
    settled(&mut state);
    assert_eq!(life(&state, P1), 18);

    // 4. Graveyard Unearth ({3}{R}{R} -> {1}{R}{R}).
    let mut state = plains();
    put(&mut state, P0, "Zirda, the Dawnwaker", Zone::Battlefield);
    let engine_card = put(&mut state, P0, "Phyrexian Dragon Engine", Zone::Graveyard);
    pool(&mut state, P0, &[ManaColor::R, ManaColor::R], 0);
    assert!(!activatable(&mut state, engine_card, 0));
    pool(&mut state, P0, &[], 1);
    assert!(
        activatable(&mut state, engine_card, 0),
        "Unearth {{3}}{{R}}{{R}} reduced to {{1}}{{R}}{{R}}"
    );
    activate(&mut state, engine_card, 0, &[]);
    settle_first(&mut state);
    assert_eq!(zone(&state, engine_card), Zone::Battlefield);

    // 5. X-cost activated ability: Lazotep Quarry ({X}{2}, {T}, Sacrifice a Desert)
    //    targeting a MV 2 creature card in GY needs {4} normally -> {2} with Zirda!
    let mut state = plains();
    put(&mut state, P0, "Zirda, the Dawnwaker", Zone::Battlefield);
    let quarry = put(&mut state, P0, "Lazotep Quarry", Zone::Battlefield);
    let gy_creature = put(&mut state, P0, "Thieving Skydiver", Zone::Graveyard);
    pool(&mut state, P0, &[], 1);
    assert!(!activatable(&mut state, quarry, 0));
    pool(&mut state, P0, &[], 1);
    assert!(
        activatable(&mut state, quarry, 0),
        "Lazotep Quarry {{X}}{{2}} with X=2 reduced from {{4}} to {{2}}"
    );
    activate(&mut state, quarry, 0, &[Target::Object(gy_creature)]);
    settle_first(&mut state);
    assert_eq!(zone(&state, gy_creature), Zone::Exile);

    // 6. Mana abilities are NOT reduced (Energy Refractor "{2}: Add one mana of
    //    any color" still requires {2}, never {1}), and opponent gets no reduction.
    let mut state = plains();
    put(&mut state, P0, "Zirda, the Dawnwaker", Zone::Battlefield);
    let refractor = put(&mut state, P0, "Energy Refractor", Zone::Battlefield);
    next(&mut state);
    pool(&mut state, P0, &[], 1);
    assert!(
        engine::step(
            &mut state,
            Action::ActivateManaAbilityChoice(refractor, ManaColor::B),
        )
        .is_err(),
        "Zirda must NOT reduce mana ability costs"
    );
    pool(&mut state, P0, &[], 1);
    engine::step(
        &mut state,
        Action::ActivateManaAbilityChoice(refractor, ManaColor::B),
    )
    .expect("Energy Refractor still payable with {2}");
    assert_eq!(mana(&state, P0, ManaColor::B), 1);

    let mut state = plains();
    put(&mut state, P1, "Zirda, the Dawnwaker", Zone::Battlefield);
    let opp_monolith = put(&mut state, P0, "Basalt Monolith", Zone::Battlefield);
    state.objects.get_mut(opp_monolith).tapped = true;
    pool(&mut state, P0, &[], 2);
    assert!(
        !activatable(&mut state, opp_monolith, 0),
        "opponent's Zirda does not reduce your abilities"
    );

    // 7. Special actions (Foretell's {2} from hand) are NOT activated abilities
    //    and must NOT be reduced by Zirda (CR 702.143a).
    let mut state = plains();
    put(&mut state, P0, "Zirda, the Dawnwaker", Zone::Battlefield);
    let fireball = put(&mut state, P0, "Delayed Blast Fireball", Zone::Hand);
    pool(&mut state, P0, &[], 1);
    assert!(
        !activatable(&mut state, fireball, 0),
        "Zirda must NOT reduce Foretell's {{2}} special action"
    );
    pool(&mut state, P0, &[], 1);
    assert!(activatable(&mut state, fireball, 0));
    act(&mut state, Action::ActivateAbility(fireball, 0));
    assert_eq!(zone(&state, fireball), Zone::Exile);

    // 8. Room door-unlocking special actions (CR 709.5e / 116.2k) are NOT
    //    activated abilities and must NOT be reduced by Zirda.
    let mut state = plains();
    put(&mut state, P0, "Zirda, the Dawnwaker", Zone::Battlefield);
    let room = put(&mut state, P0, "Unholy Annex // Ritual Chamber", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::B], 2);
    act(&mut state, Action::CastSpell(room));
    settle_with(&mut state, |_, decision| match decision {
        Decision::ChooseCastMode { .. } => Action::ChooseCastMode(CastMode::Normal),
        other => first_answer(other),
    });
    assert_eq!(zone(&state, room), Zone::Battlefield);
    // Unlocking Ritual Chamber costs {3}{B}{B}, never reduced to {1}{B}{B}.
    pool(&mut state, P0, &[ManaColor::B, ManaColor::B], 1);
    assert!(
        !activatable(&mut state, room, 1),
        "Zirda must NOT reduce Room door-unlocking special actions"
    );
    pool(&mut state, P0, &[], 2);
    assert!(activatable(&mut state, room, 1));
    act(&mut state, Action::ActivateAbility(room, 1));
    settled(&mut state);
    assert_eq!(mana(&state, P0, ManaColor::C), 0);
    assert_eq!(mana(&state, P0, ManaColor::B), 0);
}

#[test]
fn zirda_activated_ability_prevents_blocking_this_turn_only() {
    let mut state = plains();
    let zirda = put(&mut state, P0, "Zirda, the Dawnwaker", Zone::Battlefield);
    let attacker = put(&mut state, P0, "Monastery Swiftspear", Zone::Battlefield);
    let opp_blocker = put(&mut state, P1, "Skyclave Apparition", Zone::Battlefield);

    // Slot 1 is "{1}, {T}: Target creature can't block this turn."
    // Zirda's own floor keeps {1} at {1}.
    assert!(!activatable(&mut state, zirda, 1));
    pool(&mut state, P0, &[], 1);
    activate(&mut state, zirda, 1, &[Target::Object(opp_blocker)]);
    settled(&mut state);
    assert!(state.objects.get(zirda).tapped);

    let blockers = legal_blockers(&mut state, attacker);
    assert!(
        !blockers.contains(&opp_blocker),
        "targeted creature cannot block this turn"
    );

    // Next turn, the can't-block restriction has expired.
    let turn_before = state.turn;
    pass_until(&mut state, |s| {
        s.active_player == P0 && s.step == Step::Main1 && s.turn > turn_before
    });
    let blockers_next = legal_blockers(&mut state, attacker);
    assert!(
        blockers_next.contains(&opp_blocker),
        "can't-block expires after the turn ends"
    );
}

// ---- Absorbing Man -------------------------------------------------------------

/// #945, r1 D104951, D138685 and D182624. The copy pays with itself,
/// automatically when it is the only creature and by choice otherwise.
#[test]
fn absorbing_man_copied_bombardment_self_sacrifice_retains_the_paid_form() {
    use mtg_kernel::event::CommittedEvent;

    fn assert_stale_donor_refused(state: &GameState, model: ObjectId, actor: PlayerId) {
        // The round advances on P0's turn. P1 has already copied Bombardment
        // once and let that copy expire before reaching the tested main phase.
        let item = &state.stack[0];
        let paid = item.v4.fixed_damage_paid_v3.0.unwrap() as usize;
        let source = item.v4.ability_source_contract.unwrap();
        let host = serde_json::json!(ObjectLinkV4 {
            object: source.source,
            zone_change_count: source.zone_change_count,
        });
        let mut changed = serde_json::to_value(state).unwrap();
        let mut copies = changed["engine"]["event_history"].as_array_mut().unwrap()[..paid]
            .iter_mut()
            .filter_map(|event| {
                event.pointer_mut("/CopyEntryProvenanceV1/journal/AbsorbingCopyApplied")
            })
            .filter(|copy| copy["host"] == host);
        let active = copies.next_back().expect("copy active at payment");
        assert_eq!(copies.count(), usize::from(actor == P1));
        let mut donor = ObjectLinkV4 {
            object: model,
            zone_change_count: state.objects.get(model).zone_change_count,
        };
        assert_eq!(active["donor"], serde_json::json!(donor));
        donor.zone_change_count += 1;
        active["donor"] = serde_json::json!(donor);
        let mut stale_donor: GameState = serde_json::from_value(changed).unwrap();
        let before = stale_donor.state_hash();
        assert!(engine::step(&mut stale_donor, Action::Pass).is_err());
        assert_eq!(stale_donor.state_hash(), before);
    }

    for actor in [P0, P1] {
        let mut start = plains();
        let source = put(&mut start, actor, "Absorbing Man", Zone::Battlefield);
        let model = put(&mut start, actor, "Goblin Bombardment", Zone::Battlefield);
        let turn = start.turn;
        run_until(
            &mut start,
            |s| {
                s.active_player == actor
                    && s.step == Step::Main1
                    && s.turn > turn
                    && s.stack.is_empty()
                    && s.engine.pending_triggers.is_empty()
            },
            |_, decision| match decision {
                Decision::ChooseTargets { .. } => Some(Action::ChooseTarget(Target::Object(model))),
                _ => None,
            },
        );
        assert_eq!(start.objects.get(source).card_def, id("Goblin Bombardment"));
        let generation = start.objects.get(source).zone_change_count;
        for (target, expected_life) in [
            (Target::Player(actor.opponent()), 19),
            (Target::Object(source), 20),
        ] {
            let mut state = start.clone();
            activate(&mut state, source, 0, &[target]);
            priority(&mut state);
            assert_eq!(zone(&state, source), Zone::Graveyard);
            assert_eq!(state.objects.get(source).card_def, id("Absorbing Man"));
            assert_eq!(zone(&state, model), Zone::Battlefield);
            let item = &state.stack[0];
            let origin = item.v4.ability_source_contract.unwrap();
            assert_eq!(origin.card_def, id("Goblin Bombardment"));
            assert_eq!(origin.zone_change_count, generation);
            let cost = item.v4.paid_cost_refs[0];
            assert_eq!(cost.object, source);
            assert_eq!(cost.card_def, id("Absorbing Man"));
            assert_eq!(cost.zone_change_count, generation + 1);
            let paid = item.v4.fixed_damage_paid_v3.0.unwrap() as usize;
            let saved = serde_json::to_vec(&state).unwrap();
            assert_stale_donor_refused(&state, model, actor);
            for stale in [false, true] {
                let mut forged: GameState = serde_json::from_slice(&saved).unwrap();
                if stale {
                    let marker = forged
                        .engine
                        .event_history
                        .iter_mut()
                        .find_map(|event| match event {
                            CommittedEvent::LeftBattlefieldCopyV1 { source, .. } => Some(source),
                            _ => None,
                        })
                        .unwrap();
                    marker.zone_change_count += 1;
                } else {
                    let CommittedEvent::FixedDamagePaidV3 { payment } =
                        &mut forged.engine.event_history[paid]
                    else {
                        panic!("missing Bombardment payment")
                    };
                    payment.item.v4.paid_cost_refs[0].card_def = origin.card_def;
                    forged.stack[0].v4.paid_cost_refs[0].card_def = origin.card_def;
                }
                let before = forged.state_hash();
                assert!(engine::step(&mut forged, Action::Pass).is_err());
                assert_eq!(forged.state_hash(), before);
            }
            state = serde_json::from_slice(&saved).unwrap();
            engine::step(&mut state, Action::Pass)
                .expect("the unaltered payment still admits Pass");
            settled(&mut state);
            assert_eq!(life(&state, actor.opponent()), expected_life);
        }

        let other = put(&mut start, actor, "Elvish Mystic", Zone::Battlefield);
        activate(&mut start, source, 0, &[Target::Object(other)]);
        assert!(
            matches!(next(&mut start), Decision::ChooseCostTargets { candidates, .. }
            if candidates.contains(&source) && candidates.contains(&other))
        );
        act(&mut start, Action::ChooseCostTarget(source));
        settled(&mut start);
        assert_eq!(zone(&start, source), Zone::Graveyard);
        assert_eq!(zone(&start, other), Zone::Graveyard);
    }
}

/// The save of `state`, changed to say that Absorbing Man's ability made `man` a
/// copy of `donor` the last time. It also says that he was a Mind Stone once.
fn save_with_another_donor(state: &GameState, man: ObjectLinkV4, donor: ObjectId) -> Value {
    let live = state.objects.get(donor);
    let link = ObjectLinkV4 {
        object: donor,
        zone_change_count: live.zone_change_count,
    };
    let host = serde_json::json!(man);
    let mut save = serde_json::to_value(state).unwrap();
    let history = save["engine"]["event_history"].as_array_mut().unwrap();
    let copy = history
        .iter_mut()
        .rev()
        .filter_map(|event| {
            event.pointer_mut("/CopyEntryProvenanceV1/journal/AbsorbingCopyApplied")
        })
        .find(|copy| copy["host"] == host)
        .unwrap();
    copy["donor"] = serde_json::json!(link);
    copy["card_def"] = live.card_def.into();
    let ability = copy["stack_item"].clone();
    let mut targets = 0;
    for event in history {
        if let Some(target) = event.get_mut("Targeted") {
            if target["targeting_stack_item"] == ability {
                target["target"] = serde_json::json!(donor);
                target["target_zone_change_count"] = link.zone_change_count.into();
                targets += 1;
            }
        }
    }
    assert_eq!(targets, 1);
    let stone = serde_json::json!([man.object, man.zone_change_count, id("Mind Stone")]);
    let had = &mut save["standard_v1"]["copied_card_defs"];
    had.as_array_mut().unwrap().push(stone);
    save
}

/// Absorbing Man as Goblin Bombardment is sacrificed to pay for his own ability. A
/// save changed to say that he had copied a Mind Stone is refused, although an
/// Assimilation Aegis is in the game, whose copy could have covered his. If it
/// says that he had copied another Bombardment, it goes on.
#[test]
fn cube_copies_payment_refuses_another_card_although_an_aegis_is_in_the_game() {
    for actor in [P0, P1] {
        let mut state = plains();
        let man = put(&mut state, actor, "Absorbing Man", Zone::Battlefield);
        let model = put(&mut state, actor, "Goblin Bombardment", Zone::Battlefield);
        let other = put(&mut state, actor, "Goblin Bombardment", Zone::Battlefield);
        let stone = put(&mut state, actor, "Mind Stone", Zone::Battlefield);
        if actor == P0 {
            pass_until(&mut state, |s| s.active_player == P1);
        }
        assert_eq!(precombat_main_choices(&mut state, actor, model), [man]);
        assert_eq!(state.objects.get(man).card_def, id("Goblin Bombardment"));
        let link = ObjectLinkV4 {
            object: man,
            zone_change_count: state.objects.get(man).zone_change_count,
        };
        put(&mut state, P1, "Assimilation Aegis", Zone::Hand);
        activate(&mut state, man, 0, &[Target::Player(actor.opponent())]);
        next(&mut state);
        assert_eq!(zone(&state, man), Zone::Graveyard);
        assert_eq!(state.stack.len(), 1);

        let pays = |donor: ObjectId| {
            let save = save_with_another_donor(&state, link, donor);
            let mut loaded: GameState = serde_json::from_value(save).unwrap();
            engine::step(&mut loaded, Action::Pass).is_ok()
        };
        assert!(pays(model), "{actor:?}");
        assert!(pays(other), "{actor:?}");
        assert!(!pays(stone), "{actor:?}");
    }
}

fn copied_equipment() -> (GameState, ObjectId, ObjectId) {
    let mut state = plains();
    let copy = put(&mut state, P0, "Absorbing Man", Zone::Battlefield);
    let greaves = put(&mut state, P0, "Lightning Greaves", Zone::Battlefield);
    let starting_turn = state.turn;
    run_until(
        &mut state,
        |s| {
            s.active_player == P0
                && s.step == Step::Main1
                && s.turn > starting_turn
                && s.stack.is_empty()
                && s.engine.pending_triggers.is_empty()
        },
        |_, decision| match decision {
            Decision::ChooseTargets { .. } => Some(Action::ChooseTarget(Target::Object(greaves))),
            _ => None,
        },
    );
    assert_eq!(state.objects.get(copy).card_def, id("Lightning Greaves"));
    assert!(engine::object_has_type(&state, copy, CardType::Creature));
    assert!(engine::has_effective_subtype(
        &state,
        copy,
        Subtype::Equipment
    ));
    (state, copy, greaves)
}

#[test]
fn equipment_creature_can_target_itself_with_equip_and_resolves_after_restore() {
    let (mut state, copy, _) = copied_equipment();
    put(&mut state, P0, "Lightning Bolt", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::R], 0);
    activate(&mut state, copy, 0, &[Target::Object(copy)]);
    assert!(matches!(next(&mut state), Decision::CastSpellOrPass { .. }));
    assert_eq!(state.stack.len(), 1);
    assert_eq!(state.stack[0].targets, [Target::Object(copy)]);
    let snapshot = state.snapshot();
    settled(&mut state);
    assert_eq!(state.objects.get(copy).v4.attached_to, None);
    assert!(state.objects.get(copy).attachments.is_empty());
    let resolved = state.snapshot();

    state.restore(&snapshot);
    settled(&mut state);
    assert_eq!(state.snapshot(), resolved);
}

#[test]
fn equipment_creature_snapshot_rejects_a_forged_self_attachment() {
    let (mut state, copy, _) = copied_equipment();
    let live = state.objects.get_mut(copy);
    live.v4.attached_to = Some(ObjectLinkV4 {
        object: copy,
        zone_change_count: live.zone_change_count,
    });
    live.attachments.push(copy);
    let forged = state.snapshot();
    state.restore(&forged);
    assert!(matches!(
        engine::advance_until_decision(&mut state),
        Decision::Halted {
            mechanic: engine::UnsupportedMechanic::InvalidEffectContinuation,
            source,
        } if source == copy
    ));
}

#[test]
fn equipment_creature_cannot_attach_to_another_creature_but_ordinary_equip_can() {
    let (mut state, copy, greaves) = copied_equipment();
    let host = put(&mut state, P0, "Elvish Mystic", Zone::Battlefield);
    activate(&mut state, copy, 0, &[Target::Object(host)]);
    settled(&mut state);
    assert_eq!(state.objects.get(copy).v4.attached_to, None);
    assert!(state.objects.get(host).attachments.is_empty());

    activate(&mut state, greaves, 0, &[Target::Object(host)]);
    settled(&mut state);
    assert_eq!(
        state
            .objects
            .get(greaves)
            .v4
            .attached_to
            .map(|link| link.object),
        Some(host)
    );
    assert_eq!(state.objects.get(host).attachments, [greaves]);
}

#[test]
fn equipment_creature_losing_equipment_subtype_in_response_cannot_attach() {
    let (mut state, copy, _) = copied_equipment();
    let host = put(&mut state, P0, "Elvish Mystic", Zone::Battlefield);
    let reconfiguration = put(&mut state, P1, "Swift Reconfiguration", Zone::Hand);
    pool(&mut state, P1, &[ManaColor::W], 0);
    activate(&mut state, copy, 0, &[Target::Object(host)]);
    assert!(matches!(next(&mut state), Decision::CastSpellOrPass { .. }));
    if state.priority_player == P0 {
        act(&mut state, Action::Pass);
    }
    assert_eq!(state.priority_player, P1);
    cast(&mut state, reconfiguration, &[Target::Object(copy)]);
    settled(&mut state);

    assert!(engine::has_effective_subtype(
        &state,
        copy,
        Subtype::Vehicle
    ));
    assert!(!engine::has_effective_subtype(
        &state,
        copy,
        Subtype::Equipment
    ));
    assert_eq!(state.objects.get(copy).v4.attached_to, None);
    assert!(state.objects.get(host).attachments.is_empty());
}

#[test]
fn absorbing_man_reconfigure_lion_sash_attaches_and_detaches_on_copy_expiry() {
    let mut state = plains();
    let ab_man = put(&mut state, P0, "Absorbing Man", Zone::Battlefield);
    let sash = put(&mut state, P0, "Lion Sash", Zone::Battlefield);
    let host = put(&mut state, P0, "Elvish Mystic", Zone::Battlefield);
    let ring = put(&mut state, P1, "Sol Ring", Zone::Graveyard);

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
            Decision::ChooseTargets { .. } => Some(Action::ChooseTarget(Target::Object(sash))),
            _ => None,
        },
    );
    assert_eq!(state.objects.get(ab_man).card_def, id("Lion Sash"));
    assert!(engine::object_has_type(&state, ab_man, CardType::Creature));

    // Exile a permanent card so the copied Lion Sash has a +1/+1 counter, then
    // Reconfigure {2} onto Elvish Mystic (CR 702.151b).
    pool(&mut state, P0, &[ManaColor::W], 2);
    activate(&mut state, ab_man, 0, &[Target::Object(ring)]);
    settled(&mut state);
    assert_eq!(state.objects.get(ab_man).counters.plus1_plus1, 1);

    activate(&mut state, ab_man, 1, &[Target::Object(host)]);
    settled(&mut state);
    assert_eq!(
        state
            .objects
            .get(ab_man)
            .v4
            .attached_to
            .map(|link| link.object),
        Some(host),
        "copied Lion Sash attaches via Reconfigure (CR 702.151b)"
    );
    assert_eq!(state.objects.get(host).attachments, [ab_man]);
    assert!(
        !engine::object_has_type(&state, ab_man, CardType::Creature),
        "attached Reconfigure Equipment is not a creature"
    );
    assert_eq!(power_toughness(&state, host), (2, 2));

    // Advance to P0's next Upkeep: Absorbing Man's copy expires in Untap,
    // restoring it to a plain Human Villain creature, and CR 704.5n/704.5p
    // SBAs detach it before P0 receives priority in Upkeep.
    let copied_turn = state.turn;
    run_until(
        &mut state,
        |s| {
            s.active_player == P0
                && s.step == Step::Upkeep
                && s.turn > copied_turn
                && s.stack.is_empty()
                && s.engine.pending_triggers.is_empty()
        },
        |_, _| None,
    );
    assert_eq!(state.objects.get(ab_man).card_def, id("Absorbing Man"));
    assert!(engine::object_has_type(&state, ab_man, CardType::Creature));
    assert!(!engine::has_effective_subtype(
        &state,
        ab_man,
        Subtype::Equipment
    ));
    assert_eq!(
        state.objects.get(ab_man).v4.attached_to,
        None,
        "CR 704.5p SBA must detach reverted Absorbing Man"
    );
    assert!(state.objects.get(host).attachments.is_empty());
    assert_eq!(power_toughness(&state, host), (1, 1));
}

#[test]
fn attached_equipment_becoming_creature_or_losing_equipment_subtype_detaches_via_sba() {
    // 1. Karn, the Great Creator (+1) animates attached Lightning Greaves -> SBA detaches.
    let mut state = plains();
    let greaves = put(&mut state, P0, "Lightning Greaves", Zone::Battlefield);
    let host = put(&mut state, P0, "Elvish Mystic", Zone::Battlefield);
    let karn = put(&mut state, P0, "Karn, the Great Creator", Zone::Hand);
    activate(&mut state, greaves, 0, &[Target::Object(host)]);
    settled(&mut state);
    assert!(keyword(&state, host, Keywords::SHROUD));
    assert!(keyword(&state, host, Keywords::HASTE));
    pool(&mut state, P0, &[], 4);
    cast(&mut state, karn, &[]);
    settled(&mut state);
    activate(&mut state, karn, 0, &[Target::Object(greaves)]);
    settled(&mut state);
    assert!(engine::object_has_type(&state, greaves, CardType::Creature));
    assert_eq!(
        state.objects.get(greaves).v4.attached_to,
        None,
        "Karn-animated Equipment must detach via CR 704.5p SBA"
    );
    assert!(state.objects.get(host).attachments.is_empty());
    assert!(!keyword(&state, host, Keywords::SHROUD));
    assert!(!keyword(&state, host, Keywords::HASTE));

    // 2. Oko, Thief of Crowns (+1) turns attached Lightning Greaves into a 3/3 Elk -> SBA detaches.
    let mut state = plains();
    let greaves = put(&mut state, P0, "Lightning Greaves", Zone::Battlefield);
    let host = put(&mut state, P0, "Elvish Mystic", Zone::Battlefield);
    let oko = put(&mut state, P0, "Oko, Thief of Crowns", Zone::Hand);
    activate(&mut state, greaves, 0, &[Target::Object(host)]);
    settled(&mut state);
    pool(&mut state, P0, &[ManaColor::G, ManaColor::U], 1);
    cast(&mut state, oko, &[]);
    settled(&mut state);
    activate(&mut state, oko, 1, &[Target::Object(greaves)]);
    settled(&mut state);
    assert!(engine::object_has_type(&state, greaves, CardType::Creature));
    assert_eq!(
        state.objects.get(greaves).v4.attached_to,
        None,
        "Oko-Elk'd Equipment must detach via CR 704.5p SBA"
    );
    assert!(state.objects.get(host).attachments.is_empty());
    assert!(!keyword(&state, host, Keywords::SHROUD));

    // 3. Attached Lightning Greaves losing Equipment subtype (Swift Reconfiguration)
    //    while remaining a noncreature Vehicle -> CR 704.5p SBA detaches it.
    let mut state = plains();
    let greaves = put(&mut state, P0, "Lightning Greaves", Zone::Battlefield);
    let host = put(&mut state, P0, "Elvish Mystic", Zone::Battlefield);
    let bolt = put(&mut state, P0, "Lightning Bolt", Zone::Hand);
    activate(&mut state, greaves, 0, &[Target::Object(host)]);
    settled(&mut state);
    assert!(keyword(&state, host, Keywords::SHROUD));
    let reconfig = put(&mut state, P0, "Swift Reconfiguration", Zone::Battlefield);
    let greaves_zcc = state.objects.get(greaves).zone_change_count;
    state.objects.get_mut(reconfig).v4.attached_to = Some(ObjectLinkV4 {
        object: greaves,
        zone_change_count: greaves_zcc,
    });
    state.objects.get_mut(greaves).attachments.push(reconfig);
    assert!(!engine::object_has_type(
        &state,
        greaves,
        CardType::Creature
    ));
    assert!(!engine::has_effective_subtype(
        &state,
        greaves,
        Subtype::Equipment
    ));
    // Defense in depth: even before SBAs run, non-Equipment grants no Shroud.
    assert!(!keyword(&state, host, Keywords::SHROUD));
    // Trigger an SBA checkpoint by resolving an unrelated event.
    event::propose_and_commit(
        &mut state,
        ProposedEvent::zone_change(bolt, Zone::Graveyard),
    );
    settled(&mut state);
    assert_eq!(
        state.objects.get(greaves).v4.attached_to,
        None,
        "Equipment losing Equipment subtype must detach via CR 704.5p SBA"
    );
    assert!(state.objects.get(host).attachments.is_empty());
    assert!(!keyword(&state, host, Keywords::SHROUD));

    // 4. Unable to Scream attached to an attached Lion Sash -> becomes a 0/2 Toy
    //    creature without Reconfigure -> CR 704.5p SBA detaches it.
    let mut state = plains();
    let sash = put(&mut state, P0, "Lion Sash", Zone::Battlefield);
    let host = put(&mut state, P0, "Elvish Mystic", Zone::Battlefield);
    let ring = put(&mut state, P1, "Sol Ring", Zone::Graveyard);
    let bolt = put(&mut state, P0, "Lightning Bolt", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::W], 2);
    activate(&mut state, sash, 0, &[Target::Object(ring)]);
    settled(&mut state);
    activate(&mut state, sash, 1, &[Target::Object(host)]);
    settled(&mut state);
    assert_eq!(power_toughness(&state, host), (2, 2));
    assert!(!engine::object_has_type(&state, sash, CardType::Creature));
    let scream = put(&mut state, P0, "Unable to Scream", Zone::Battlefield);
    let sash_zcc = state.objects.get(sash).zone_change_count;
    state.objects.get_mut(scream).v4.attached_to = Some(ObjectLinkV4 {
        object: sash,
        zone_change_count: sash_zcc,
    });
    state.objects.get_mut(sash).attachments.push(scream);
    assert!(engine::object_has_type(&state, sash, CardType::Creature));
    event::propose_and_commit(
        &mut state,
        ProposedEvent::zone_change(bolt, Zone::Graveyard),
    );
    settled(&mut state);
    assert_eq!(
        state.objects.get(sash).v4.attached_to,
        None,
        "Unable to Scream on attached Lion Sash must detach via CR 704.5p SBA"
    );
    assert!(state.objects.get(host).attachments.is_empty());
    assert_eq!(power_toughness(&state, host), (1, 1));
}

#[test]
fn forged_non_self_illegal_equipment_attachment_snapshot_is_refused() {
    // 1. Forged snapshot attaching a non-Reconfigure creature Equipment
    //    (Absorbing Man copying Lightning Greaves) to Elvish Mystic.
    let (mut state, copy, _) = copied_equipment();
    let host = put(&mut state, P0, "Elvish Mystic", Zone::Battlefield);
    let host_zcc = state.objects.get(host).zone_change_count;
    state.objects.get_mut(copy).v4.attached_to = Some(ObjectLinkV4 {
        object: host,
        zone_change_count: host_zcc,
    });
    state.objects.get_mut(host).attachments.push(copy);

    // Defense in depth: even before advancing, illegal creature Equipment
    // must not grant Equipment buffs.
    assert!(
        !keyword(&state, host, Keywords::SHROUD),
        "illegal creature Equipment must not grant Shroud"
    );
    assert!(
        !keyword(&state, host, Keywords::HASTE),
        "illegal creature Equipment must not grant Haste"
    );

    let forged = state.snapshot();
    state.restore(&forged);
    assert!(matches!(
        engine::advance_until_decision(&mut state),
        Decision::Halted {
            mechanic: engine::UnsupportedMechanic::InvalidEffectContinuation,
            source,
        } if source == copy
    ));

    // 2. Forged snapshot attaching a plain creature (non-Equipment) to another creature.
    let mut state = plains();
    let a = put(&mut state, P0, "Elvish Mystic", Zone::Battlefield);
    let b = put(&mut state, P0, "Llanowar Elves", Zone::Battlefield);
    let b_zcc = state.objects.get(b).zone_change_count;
    state.objects.get_mut(a).v4.attached_to = Some(ObjectLinkV4 {
        object: b,
        zone_change_count: b_zcc,
    });
    state.objects.get_mut(b).attachments.push(a);
    let forged = state.snapshot();
    state.restore(&forged);
    assert!(matches!(
        engine::advance_until_decision(&mut state),
        Decision::Halted {
            mechanic: engine::UnsupportedMechanic::InvalidEffectContinuation,
            source,
        } if source == a
    ));

    // 3. Forged two-object attachment cycle is rejected by validate_attachment_relations.
    let mut state = plains();
    let eq_a = put(&mut state, P0, "Lightning Greaves", Zone::Battlefield);
    let eq_b = put(&mut state, P0, "Umezawa's Jitte", Zone::Battlefield);
    let a_zcc = state.objects.get(eq_a).zone_change_count;
    let b_zcc = state.objects.get(eq_b).zone_change_count;
    state.objects.get_mut(eq_a).v4.attached_to = Some(ObjectLinkV4 {
        object: eq_b,
        zone_change_count: b_zcc,
    });
    state.objects.get_mut(eq_b).attachments.push(eq_a);
    state.objects.get_mut(eq_b).v4.attached_to = Some(ObjectLinkV4 {
        object: eq_a,
        zone_change_count: a_zcc,
    });
    state.objects.get_mut(eq_a).attachments.push(eq_b);
    assert!(state.validate_attachment_relations().is_err());
}

#[test]
fn impossible_equip_preserves_existing_attachment_cr_701_3b() {
    let mut state = plains();
    let jitte = put(&mut state, P0, "Umezawa's Jitte", Zone::Battlefield);
    let host_a = put(&mut state, P0, "Elvish Mystic", Zone::Battlefield);
    let host_b = put(&mut state, P0, "Llanowar Elves", Zone::Battlefield);
    let giver = put(&mut state, P0, "Giver of Runes", Zone::Battlefield);

    // Attach Jitte to host_a (Equip {2} is ability index 3).
    pool(&mut state, P0, &[], 6);
    activate(&mut state, jitte, 3, &[Target::Object(host_a)]);
    settled(&mut state);
    assert_eq!(
        state
            .objects
            .get(jitte)
            .v4
            .attached_to
            .map(|link| link.object),
        Some(host_a)
    );

    // Activate Equip targeting host_b; in response Giver of Runes gives host_b
    // protection from colorless so attaching to host_b becomes impossible.
    // Under CR 701.3b, Jitte stays attached to host_a.
    activate(&mut state, jitte, 3, &[Target::Object(host_b)]);
    assert!(matches!(next(&mut state), Decision::CastSpellOrPass { .. }));
    activate(&mut state, giver, 0, &[Target::Object(host_b)]);
    settle_option(&mut state, 5); // colorless
    assert_eq!(
        state
            .objects
            .get(jitte)
            .v4
            .attached_to
            .map(|link| link.object),
        Some(host_a),
        "CR 701.3b: impossible equip must preserve existing attachment"
    );
    assert_eq!(state.objects.get(host_a).attachments, [jitte]);
    assert!(state.objects.get(host_b).attachments.is_empty());

    // Untargeted attach with an existing attachment (CR 701.3b): P1's Umezawa's
    // Jitte is attached to P1's Elvish Mystic. P0 casts kicked Thieving Skydiver
    // targeting Jitte, then gives Skydiver protection from colorless while
    // SkydiverEtbV1 is on the stack. SkydiverEtbV1's target (Jitte) stays legal,
    // P0 gains control of Jitte, can_attach_equipment_to_host rejects Skydiver,
    // and Jitte remains attached to P1's Elvish Mystic.
    let mut state = plains();
    let opp_jitte = put(&mut state, P1, "Umezawa's Jitte", Zone::Battlefield);
    let opp_host = put(&mut state, P1, "Elvish Mystic", Zone::Battlefield);
    state.active_player = P1;
    state.priority_player = P1;
    pool(&mut state, P1, &[], 2);
    activate(&mut state, opp_jitte, 3, &[Target::Object(opp_host)]);
    settled(&mut state);
    assert_eq!(
        state
            .objects
            .get(opp_jitte)
            .v4
            .attached_to
            .map(|link| link.object),
        Some(opp_host)
    );
    state.active_player = P0;
    state.priority_player = P0;
    let giver = put(&mut state, P0, "Giver of Runes", Zone::Battlefield);
    let skydiver = put(&mut state, P0, "Thieving Skydiver", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::U], 3);
    cast(&mut state, skydiver, &[]);
    run_until(
        &mut state,
        |s| zone(s, skydiver) == Zone::Battlefield && !s.stack.is_empty(),
        |_, decision| match decision {
            Decision::ChooseKicker { .. } => Some(Action::ChooseKicker(true)),
            Decision::ChooseEffectOption { .. } => Some(Action::ChooseEffectOption(1)),
            Decision::ChooseTargets { .. } => Some(Action::ChooseTarget(Target::Object(opp_jitte))),
            _ => None,
        },
    );
    activate(&mut state, giver, 0, &[Target::Object(skydiver)]);
    settle_option(&mut state, 5); // protection from colorless
    assert_eq!(state.objects.get(opp_jitte).controller, P0);
    assert_eq!(
        state
            .objects
            .get(opp_jitte)
            .v4
            .attached_to
            .map(|link| link.object),
        Some(opp_host),
        "CR 701.3b: impossible untargeted Skydiver attach must preserve Jitte's existing attachment"
    );
    assert_eq!(state.objects.get(opp_host).attachments, [opp_jitte]);
    assert!(state.objects.get(skydiver).attachments.is_empty());
}

#[test]
fn karn_animated_attached_lion_sash_and_copy_detach_and_lose_buff() {
    // 1. Plain Lion Sash with a +1/+1 counter attached via Reconfigure to Elvish
    //    Mystic, then animated by Karn +1: CR 613.4/613.7 + 704.5n must make it
    //    a creature, unattach it, and remove the +1/+1 host buff.
    let mut state = plains();
    let sash = put(&mut state, P0, "Lion Sash", Zone::Battlefield);
    state.objects.get_mut(sash).counters.plus1_plus1 = 1;
    let host = put(&mut state, P0, "Elvish Mystic", Zone::Battlefield);
    let karn = put(&mut state, P0, "Karn, the Great Creator", Zone::Hand);
    pool(&mut state, P0, &[], 6);
    cast(&mut state, karn, &[]);
    settled(&mut state);
    activate(&mut state, sash, 1, &[Target::Object(host)]);
    settled(&mut state);
    assert_eq!(
        state
            .objects
            .get(sash)
            .v4
            .attached_to
            .map(|link| link.object),
        Some(host)
    );
    assert_eq!(
        (
            engine::effective_power(&state, host),
            engine::effective_toughness(&state, host),
        ),
        (2, 2)
    );
    activate(&mut state, karn, 0, &[Target::Object(sash)]);
    settled(&mut state);
    assert_eq!(
        state.objects.get(sash).v4.attached_to,
        None,
        "CR 704.5n: Karn-animated attached Lion Sash must detach"
    );
    assert!(state.objects.get(host).attachments.is_empty());
    assert_eq!(
        (
            engine::effective_power(&state, host),
            engine::effective_toughness(&state, host),
        ),
        (1, 1),
        "host must lose Lion Sash's +1/+1 buff after Karn detaches it"
    );

    // 2. Absorbing Man copying Lion Sash (with a +1/+1 counter) attached via
    //    Reconfigure, then animated by Karn +1: must likewise detach and drop buff.
    let mut state = plains();
    let ab_man = put(&mut state, P0, "Absorbing Man", Zone::Battlefield);
    state.objects.get_mut(ab_man).counters.plus1_plus1 = 1;
    let bf_sash = put(&mut state, P0, "Lion Sash", Zone::Battlefield);
    let host = put(&mut state, P0, "Elvish Mystic", Zone::Battlefield);
    let karn = put(&mut state, P0, "Karn, the Great Creator", Zone::Hand);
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
            Decision::ChooseTargets { .. } => Some(Action::ChooseTarget(Target::Object(bf_sash))),
            _ => None,
        },
    );
    assert_eq!(state.objects.get(ab_man).card_def, id("Lion Sash"));
    pool(&mut state, P0, &[], 6);
    cast(&mut state, karn, &[]);
    settled(&mut state);
    activate(&mut state, ab_man, 1, &[Target::Object(host)]);
    settled(&mut state);
    assert_eq!(
        state
            .objects
            .get(ab_man)
            .v4
            .attached_to
            .map(|link| link.object),
        Some(host)
    );
    assert_eq!(power_toughness(&state, host), (2, 2));
    activate(&mut state, karn, 0, &[Target::Object(ab_man)]);
    settled(&mut state);
    assert_eq!(
        state.objects.get(ab_man).v4.attached_to,
        None,
        "CR 704.5n: Karn-animated Absorbing Man copying attached Lion Sash must detach"
    );
    assert!(state.objects.get(host).attachments.is_empty());
    assert_eq!(power_toughness(&state, host), (1, 1));

    // 3. Liquimetal Coating + Karn +1 animating Lurking Skirge, followed by an
    //    opponent's creature dying: Skirge's later type-setting effect makes it
    //    a creature and nothing else (no longer an Artifact or Enchantment).
    let mut state = plains();
    let skirge = put(&mut state, P0, "Lurking Skirge", Zone::Battlefield);
    let coating = put(&mut state, P0, "Liquimetal Coating", Zone::Battlefield);
    let karn = put(&mut state, P0, "Karn, the Great Creator", Zone::Hand);
    let bolt = put(&mut state, P0, "Lightning Bolt", Zone::Hand);
    let victim = put(&mut state, P1, "Elvish Mystic", Zone::Battlefield);
    pool(&mut state, P0, &[ManaColor::R], 4);
    cast(&mut state, karn, &[]);
    settled(&mut state);
    activate(&mut state, coating, 0, &[Target::Object(skirge)]);
    settled(&mut state);
    assert!(engine::object_has_type(&state, skirge, CardType::Artifact));
    activate(&mut state, karn, 0, &[Target::Object(skirge)]);
    settled(&mut state);
    assert!(engine::object_has_type(&state, skirge, CardType::Creature));
    assert!(engine::object_has_type(&state, skirge, CardType::Artifact));
    cast(&mut state, bolt, &[Target::Object(victim)]);
    settled(&mut state);
    assert!(engine::object_has_type(&state, skirge, CardType::Creature));
    assert!(
        !engine::object_has_type(&state, skirge, CardType::Artifact),
        "Lurking Skirge's later type-setting override must clear Artifact"
    );
    assert!(
        !engine::object_has_type(&state, skirge, CardType::Enchantment),
        "Lurking Skirge's later type-setting override must clear Enchantment"
    );
}

#[test]
fn create_token_and_attach_source_respects_equipment_legality() {
    // 1. Karn-animated Cori-Steel Cutter triggers Flurry (CreateTokenAndAttachSource):
    //    creates the 1/1 Monk token without attaching the creature Equipment.
    let mut state = plains();
    let cutter = put(&mut state, P0, "Cori-Steel Cutter", Zone::Battlefield);
    let karn = put(&mut state, P0, "Karn, the Great Creator", Zone::Hand);
    let bolt = put(&mut state, P0, "Lightning Bolt", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::R], 4);
    cast(&mut state, karn, &[]);
    settled(&mut state);
    activate(&mut state, karn, 0, &[Target::Object(cutter)]);
    settled(&mut state);
    assert!(engine::object_has_type(&state, cutter, CardType::Creature));

    // Second spell this turn triggers Cori-Steel Cutter's Flurry; choose
    // option 0 ("create a 1/1 Monk and attach").
    cast(&mut state, bolt, &[Target::Player(P1)]);
    settle_option(&mut state, 0);
    let monks = named(&state, P0, "Monk Token");
    assert_eq!(monks.len(), 1, "Flurry still creates the 1/1 Monk token");
    assert_eq!(
        state.objects.get(cutter).v4.attached_to,
        None,
        "creature Cori-Steel Cutter must not attach to the Monk token"
    );
    assert!(state.objects.get(monks[0]).attachments.is_empty());

    // 2. Karn-animated Cori-Steel Cutter triggers Flurry, and in response P1
    //    flashes Swift Reconfiguration onto it (turning it into a noncreature
    //    Vehicle without Subtype::Equipment): creates the 1/1 Monk token
    //    without attaching the non-Equipment Vehicle.
    let mut state = plains();
    let cutter = put(&mut state, P0, "Cori-Steel Cutter", Zone::Battlefield);
    let karn = put(&mut state, P0, "Karn, the Great Creator", Zone::Hand);
    let bolt = put(&mut state, P0, "Lightning Bolt", Zone::Hand);
    let reconfig = put(&mut state, P1, "Swift Reconfiguration", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::R], 4);
    pool(&mut state, P1, &[ManaColor::W], 0);
    cast(&mut state, karn, &[]);
    settled(&mut state);
    activate(&mut state, karn, 0, &[Target::Object(cutter)]);
    settled(&mut state);
    cast(&mut state, bolt, &[Target::Player(P1)]);
    assert!(matches!(next(&mut state), Decision::CastSpellOrPass { .. }));
    if state.priority_player == P0 {
        act(&mut state, Action::Pass);
    }
    assert_eq!(state.priority_player, P1);
    cast(&mut state, reconfig, &[Target::Object(cutter)]);
    settle_option(&mut state, 0);
    let monks = named(&state, P0, "Monk Token");
    assert_eq!(monks.len(), 1, "Flurry still creates the 1/1 Monk token");
    assert!(!engine::object_has_type(&state, cutter, CardType::Creature));
    assert!(!engine::has_effective_subtype(
        &state,
        cutter,
        Subtype::Equipment
    ));
    assert_eq!(
        state.objects.get(cutter).v4.attached_to,
        None,
        "Vehicle Cori-Steel Cutter must not attach to the Monk token"
    );
    assert!(state.objects.get(monks[0]).attachments.is_empty());
}

#[test]
fn formalwear_iron_man_skydiver_and_sword_return_enforce_equipment_legality() {
    // 1. Pre-War Formalwear (FormalwearV1) returning Tourach, Dread Cantor
    //    (MV 2, protection from white): returns Tourach without attaching
    //    white Pre-War Formalwear and without halting (CR 702.16d / 701.3b).
    let mut state = plains();
    let tourach = put(&mut state, P0, "Tourach, Dread Cantor", Zone::Graveyard);
    let formalwear = put(&mut state, P0, "Pre-War Formalwear", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::W], 2);
    cast(&mut state, formalwear, &[]);
    settle_choosing(&mut state, tourach);
    assert_eq!(zone(&state, tourach), Zone::Battlefield);
    assert_eq!(
        state.objects.get(formalwear).v4.attached_to,
        None,
        "white Pre-War Formalwear must not attach to protection-from-white Tourach"
    );
    assert!(state.objects.get(tourach).attachments.is_empty());

    // 2. Iron Man Armor (IronManEquipV1) animates, activates Equip {2}, and in
    //    response P1 flashes Swift Reconfiguration onto it: becomes a noncreature
    //    Vehicle without Subtype::Equipment and must not attach.
    let mut state = plains();
    let armor = put(&mut state, P0, "Iron Man Armor", Zone::Battlefield);
    let host = put(&mut state, P0, "Elvish Mystic", Zone::Battlefield);
    let reconfig = put(&mut state, P1, "Swift Reconfiguration", Zone::Hand);
    pool(&mut state, P0, &[], 4);
    pool(&mut state, P1, &[ManaColor::W], 0);
    activate(&mut state, armor, 0, &[]);
    settled(&mut state);
    assert!(engine::object_has_type(&state, armor, CardType::Creature));
    activate(&mut state, armor, 1, &[Target::Object(host)]);
    assert!(matches!(next(&mut state), Decision::CastSpellOrPass { .. }));
    if state.priority_player == P0 {
        act(&mut state, Action::Pass);
    }
    assert_eq!(state.priority_player, P1);
    cast(&mut state, reconfig, &[Target::Object(armor)]);
    settled(&mut state);
    assert!(!engine::object_has_type(&state, armor, CardType::Creature));
    assert!(!engine::has_effective_subtype(
        &state,
        armor,
        Subtype::Equipment
    ));
    assert_eq!(
        state.objects.get(armor).v4.attached_to,
        None,
        "Vehicle Iron Man Armor must not attach via IronManEquipV1"
    );
    assert!(state.objects.get(host).attachments.is_empty());

    // 3a. Thieving Skydiver (SkydiverEtbV1) stealing Lion Sash attaches it per
    //     CR 702.151b, causing Lion Sash to stop being a creature while attached.
    let mut state = plains();
    let opp_sash = put(&mut state, P1, "Lion Sash", Zone::Battlefield);
    let skydiver = put(&mut state, P0, "Thieving Skydiver", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::U], 3);
    cast(&mut state, skydiver, &[]);
    assert!(matches!(next(&mut state), Decision::ChooseKicker { .. }));
    act(&mut state, Action::ChooseKicker(true));
    assert!(matches!(
        next(&mut state),
        Decision::ChooseEffectOption { .. }
    ));
    act(&mut state, Action::ChooseEffectOption(1)); // X = 2 (MV of Lion Sash)
    settle_choosing(&mut state, opp_sash);
    assert_eq!(state.objects.get(opp_sash).controller, P0);
    assert_eq!(
        state
            .objects
            .get(opp_sash)
            .v4
            .attached_to
            .map(|link| link.object),
        Some(skydiver),
        "CR 702.151b: Thieving Skydiver stealing Lion Sash must attach it"
    );
    assert_eq!(state.objects.get(skydiver).attachments, [opp_sash]);
    assert!(!engine::object_has_type(
        &state,
        opp_sash,
        CardType::Creature
    ));

    // 3b. Thieving Skydiver stealing Lion Sash that lost Equipment via Swift
    //     Reconfiguration in response gains control without attaching it.
    let mut state = plains();
    let opp_sash = put(&mut state, P1, "Lion Sash", Zone::Battlefield);
    let skydiver = put(&mut state, P0, "Thieving Skydiver", Zone::Hand);
    let reconfig = put(&mut state, P1, "Swift Reconfiguration", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::U], 3);
    pool(&mut state, P1, &[ManaColor::W], 0);
    cast(&mut state, skydiver, &[]);
    run_until(
        &mut state,
        |s| zone(s, skydiver) == Zone::Battlefield && !s.stack.is_empty(),
        |_, decision| match decision {
            Decision::ChooseKicker { .. } => Some(Action::ChooseKicker(true)),
            Decision::ChooseEffectOption { .. } => Some(Action::ChooseEffectOption(1)),
            Decision::ChooseTargets { .. } => Some(Action::ChooseTarget(Target::Object(opp_sash))),
            _ => None,
        },
    );
    if state.priority_player == P0 {
        act(&mut state, Action::Pass);
    }
    assert_eq!(state.priority_player, P1);
    cast(&mut state, reconfig, &[Target::Object(opp_sash)]);
    settled(&mut state);
    assert_eq!(state.objects.get(opp_sash).controller, P0);
    assert!(!engine::has_effective_subtype(
        &state,
        opp_sash,
        Subtype::Equipment
    ));
    assert_eq!(
        state.objects.get(opp_sash).v4.attached_to,
        None,
        "non-Equipment Vehicle Lion Sash must not attach to Thieving Skydiver"
    );
    assert!(state.objects.get(skydiver).attachments.is_empty());

    // 4. Sword of the Meek (SwordReturnV1) returning for a 1/1 creature that
    //    gained protection from colorless in response stays on battlefield unattached.
    let mut state = plains();
    let sword = put(&mut state, P0, "Sword of the Meek", Zone::Graveyard);
    let giver = put(&mut state, P0, "Giver of Runes", Zone::Battlefield);
    let mystic = put(&mut state, P0, "Elvish Mystic", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::G], 0);
    cast(&mut state, mystic, &[]);
    // Resolve Elvish Mystic so Sword of the Meek's trigger is on the stack.
    run_until(
        &mut state,
        |s| zone(s, mystic) == Zone::Battlefield && !s.stack.is_empty(),
        |_, _| None,
    );
    activate(&mut state, giver, 0, &[Target::Object(mystic)]);
    // Answer Giver of Runes with colorless (5), then Sword of the Meek with return (1).
    settle_with(&mut state, |_, decision| match decision {
        Decision::ChooseEffectOption {
            option_count: 6, ..
        } => Action::ChooseEffectOption(5),
        Decision::ChooseEffectOption {
            option_count: 2, ..
        } => Action::ChooseEffectOption(1),
        other => first_answer(other),
    });
    assert_eq!(zone(&state, sword), Zone::Battlefield);
    assert_eq!(
        state.objects.get(sword).v4.attached_to,
        None,
        "Sword of the Meek must not attach to a protection-from-colorless creature"
    );
    assert!(state.objects.get(mystic).attachments.is_empty());
}

#[test]
fn absorbing_man_copies_artifact_enchantment_or_land_with_exceptions_and_reverts() {
    // 1. Copies legendary artifact (Mox Opal): name stays "Absorbing Man" (no
    //    Legend rule!), stays Legendary 4/4 Human Villain Artifact Creature with
    //    Vigilance, gains Mox Opal's mana ability, persists on opponent's turn,
    //    and reverts at start of controller's next turn before Main1!
    let mut state = plains();
    let ab_man = put(&mut state, P0, "Absorbing Man", Zone::Battlefield);
    let opal = put(&mut state, P0, "Mox Opal", Zone::Battlefield);
    put(&mut state, P0, "Sol Ring", Zone::Battlefield);
    let opp_elf = put(&mut state, P1, "Elvish Mystic", Zone::Battlefield);
    let opp_rancor = put(&mut state, P1, "Rancor", Zone::Battlefield);
    let elf_zcc = state.objects.get(opp_elf).zone_change_count;
    state.objects.get_mut(opp_rancor).v4.attached_to = Some(mtg_kernel::state::ObjectLinkV4 {
        object: opp_elf,
        zone_change_count: elf_zcc,
    });
    state.objects.get_mut(opp_elf).attachments.push(opp_rancor);

    // Advance to P0's next Main1 so Absorbing Man's precombat main trigger fires.
    let mut saw_targets = false;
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
            Decision::ChooseTargets {
                legal_targets,
                can_finish,
                ..
            } => {
                assert!(*can_finish, "up to one target allows declining");
                assert!(legal_targets.contains(&Target::Object(opal)));
                assert!(
                    !legal_targets.contains(&Target::Object(opp_rancor)),
                    "Aura enchantments are illegal targets"
                );
                assert!(
                    !legal_targets.contains(&Target::Object(opp_elf)),
                    "plain creatures are illegal targets"
                );
                saw_targets = true;
                Some(Action::ChooseTarget(Target::Object(opal)))
            }
            _ => None,
        },
    );
    assert!(saw_targets);
    // Both Mox Opal and Absorbing Man survive (name stays "Absorbing Man").
    assert_eq!(zone(&state, opal), Zone::Battlefield);
    assert_eq!(zone(&state, ab_man), Zone::Battlefield);
    assert_eq!(engine::effective_name(&state, ab_man), "Absorbing Man");
    assert_eq!(power_toughness(&state, ab_man), (4, 4));
    assert!(keyword(&state, ab_man, Keywords::VIGILANCE));
    assert!(
        engine::effective_keywords(&state, ab_man, Keywords::VIGILANCE).has(Keywords::VIGILANCE),
        "effective_keywords must match has_effective_keyword for Absorbing Man Vigilance"
    );
    assert!(engine::effective_supertypes(&state, ab_man).contains(&Supertype::Legendary));
    assert!(engine::object_has_type(&state, ab_man, CardType::Artifact));
    assert!(engine::object_has_type(&state, ab_man, CardType::Creature));
    assert!(engine::has_effective_subtype(
        &state,
        ab_man,
        Subtype::Human
    ));
    assert!(engine::has_effective_subtype(
        &state,
        ab_man,
        Subtype::Villain
    ));

    // With 3 artifacts (Mox Opal + Sol Ring + Artifact Creature Absorbing Man),
    // Absorbing Man can activate Mox Opal's metalcraft mana ability!
    engine::step(
        &mut state,
        Action::ActivateManaAbilityChoice(ab_man, ManaColor::G),
    )
    .expect("Absorbing Man copying Mox Opal taps for mana");
    assert_eq!(mana(&state, P0, ManaColor::G), 1);

    // Persists through opponent's turn.
    pass_until(&mut state, |s| {
        s.active_player == P1 && s.step == Step::Main1
    });
    assert!(
        engine::object_has_type(&state, ab_man, CardType::Artifact),
        "copy lasts until controller's next turn"
    );

    // Expires at start of P0's next turn (before Main1), then Main1 triggers
    // again; declining (FinishEffectSelection) leaves him as plain Absorbing Man!
    let mut triggered_again = false;
    let opp_turn = state.turn;
    run_until(
        &mut state,
        |s| {
            s.active_player == P0
                && s.step == Step::Main1
                && s.turn > opp_turn
                && s.stack.is_empty()
                && s.engine.pending_triggers.is_empty()
        },
        |_, decision| match decision {
            Decision::ChooseTargets {
                can_finish: true, ..
            } => {
                triggered_again = true;
                Some(Action::FinishEffectSelection)
            }
            _ => None,
        },
    );
    assert!(triggered_again);
    assert!(
        !engine::object_has_type(&state, ab_man, CardType::Artifact),
        "copy reverted at start of P0's next turn"
    );
    assert_eq!(power_toughness(&state, ab_man), (4, 4));
    assert!(keyword(&state, ab_man, Keywords::VIGILANCE));
    assert!(
        engine::effective_keywords(&state, ab_man, Keywords::VIGILANCE).has(Keywords::VIGILANCE),
        "effective_keywords must match has_effective_keyword for Absorbing Man Vigilance"
    );

    // 2. Copies non-Aura Enchantment (Goblin Bombardment): gains its activated
    //    ability, and leaving the battlefield reverts it to Absorbing Man.
    let mut state = plains();
    let ab_man = put(&mut state, P0, "Absorbing Man", Zone::Battlefield);
    let bombard = put(&mut state, P0, "Goblin Bombardment", Zone::Battlefield);
    let fodder = put(&mut state, P0, "Elvish Mystic", Zone::Battlefield);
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
                if legal_targets.contains(&Target::Object(bombard)) =>
            {
                Some(Action::ChooseTarget(Target::Object(bombard)))
            }
            _ => None,
        },
    );
    assert!(engine::object_has_type(
        &state,
        ab_man,
        CardType::Enchantment
    ));
    assert!(engine::object_has_type(&state, ab_man, CardType::Creature));
    assert!(activatable(&mut state, ab_man, 0));
    activate(&mut state, ab_man, 0, &[Target::Player(P1)]);
    settle_choosing(&mut state, fodder);
    assert_eq!(zone(&state, fodder), Zone::Graveyard);
    assert_eq!(life(&state, P1), 19);

    // Exiling Absorbing Man restores its original CardDef in exile.
    event::propose_and_commit(&mut state, ProposedEvent::zone_change(ab_man, Zone::Exile));
    assert_eq!(
        CARD_DEFS[usize::from(state.objects.get(ab_man).card_def)].name,
        "Absorbing Man"
    );

    // 3. Copies Land (Volcanic Island): keeps Island + Mountain + Human + Villain
    //    and taps for blue or red mana when not summoning sick.
    let mut state = plains();
    let ab_man = put(&mut state, P0, "Absorbing Man", Zone::Battlefield);
    let volc = put(&mut state, P0, "Volcanic Island", Zone::Battlefield);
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
                if legal_targets.contains(&Target::Object(volc)) =>
            {
                Some(Action::ChooseTarget(Target::Object(volc)))
            }
            _ => None,
        },
    );
    assert!(engine::object_has_type(&state, ab_man, CardType::Land));
    assert!(engine::object_has_type(&state, ab_man, CardType::Creature));
    assert!(engine::has_effective_subtype(
        &state,
        ab_man,
        Subtype::Island
    ));
    assert!(engine::has_effective_subtype(
        &state,
        ab_man,
        Subtype::Mountain
    ));
    assert!(engine::has_effective_subtype(
        &state,
        ab_man,
        Subtype::Human
    ));
    assert!(engine::has_effective_subtype(
        &state,
        ab_man,
        Subtype::Villain
    ));
    engine::step(
        &mut state,
        Action::ActivateManaAbilityChoice(ab_man, ManaColor::U),
    )
    .expect("Absorbing Man copying Volcanic Island taps for {U}");
    assert_eq!(mana(&state, P0, ManaColor::U), 1);

    // 4. Stacked Absorbing Man -> Thespian's Stage -> Volcanic Island unwinds
    //    e7a before c8c on departure so the physical card arrives as Absorbing Man.
    let mut state = plains();
    let ab_man = put(&mut state, P0, "Absorbing Man", Zone::Battlefield);
    let stage = put(&mut state, P0, "Thespian's Stage", Zone::Battlefield);
    let volc = put(&mut state, P0, "Volcanic Island", Zone::Battlefield);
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
                if legal_targets.contains(&Target::Object(stage)) =>
            {
                Some(Action::ChooseTarget(Target::Object(stage)))
            }
            _ => None,
        },
    );
    pool(&mut state, P0, &[], 2);
    activate(&mut state, ab_man, 0, &[Target::Object(volc)]);
    settled(&mut state);
    assert_eq!(
        CARD_DEFS[usize::from(state.objects.get(ab_man).card_def)].name,
        "Volcanic Island"
    );
    event::propose_and_commit(
        &mut state,
        ProposedEvent::zone_change(ab_man, Zone::Graveyard),
    );
    assert_eq!(zone(&state, ab_man), Zone::Graveyard);
    assert_eq!(
        CARD_DEFS[usize::from(state.objects.get(ab_man).card_def)].name,
        "Absorbing Man",
        "stacked e7a copy on top of Absorbing Man must unwind to physical Absorbing Man"
    );
}

// ---- Public Sessions -----------------------------------------------------------

#[derive(Default)]
struct C8cEvents {
    casts: [usize; C8C_CARDS.len()],
}

impl C8cEvents {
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
        if let Some(index) = C8C_CARDS.iter().position(|name| *name == card.name) {
            self.casts[index] += 1;
        }
    }
}

#[test]
fn c8c_decks_finish_and_replay_through_public_sessions_both_seats() {
    let jeskai_tempo = deck(&[
        ("Plateau", 8),
        ("Tundra", 8),
        ("Volcanic Island", 4),
        ("Sol Ring", 4),
        ("Mox Sapphire", 4),
        ("Pyrogoyf", 5),
        ("Elite Spellbinder", 6),
        ("Zirda, the Dawnwaker", 5),
        ("Umezawa's Jitte", 4),
        ("Lightning Bolt", 4),
    ]);
    let simic_owls = deck(&[
        ("Tropical Island", 12),
        ("Polluted Delta", 6),
        ("Sol Ring", 4),
        ("Mox Sapphire", 4),
        ("Wan Shi Tong, All-Knowing", 5),
        ("Wan Shi Tong, Librarian", 6),
        ("Thieving Skydiver", 6),
        ("Absorbing Man", 6),
        ("Brainstorm", 4),
    ]);
    let mut events = C8cEvents::default();
    // 2 seats x 3 seeds x 2 policies x (original + replay) = 24 games total.
    for pair in [
        [jeskai_tempo.clone(), simic_owls.clone()],
        [simic_owls, jeskai_tempo],
    ] {
        for seed in 0x4338_6300_u64..0x4338_6303 {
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
    for (name, casts) in C8C_CARDS.into_iter().zip(events.casts) {
        assert!(casts > 0, "{name} was never cast in a public session");
    }
}

#[test]
fn zirda_companion_public_session_both_seats() {
    let zirda_deck = CustomDeckV1 {
        cards: [
            ("Plateau", 12),
            ("Plains", 6),
            ("Mountain", 6),
            ("Sol Ring", 4),
            ("Skullclamp", 4),
            ("Umezawa's Jitte", 4),
            ("Mother of Runes", 4),
            ("Twinshot Sniper", 4),
            ("Lightning Bolt", 6),
        ]
        .into_iter()
        .map(|(name, count)| CustomCardCountV1 {
            name: name.to_owned(),
            count,
        })
        .collect(),
        companion: Some("Zirda, the Dawnwaker".to_owned()),
    };
    let opponent_deck = deck(&[
        ("Tropical Island", 16),
        ("Sol Ring", 4),
        ("Thieving Skydiver", 8),
        ("Absorbing Man", 8),
        ("Wan Shi Tong, Librarian", 8),
    ]);
    let mut companion_uses = 0usize;
    for pair in [
        [zirda_deck.clone(), opponent_deck.clone()],
        [opponent_deck, zirda_deck],
    ] {
        for seed in 0x4338_6390_u64..0x4338_6392 {
            for policy in [Policy::Ranked, Policy::Random(seed + 0x100)] {
                let played = play_observed(pair.clone(), None, seed, policy, &mut |_, _| {});
                let replay = play_observed(pair.clone(), None, seed, policy, &mut |_, _| {});
                assert_eq!(played.transcript_sha256, replay.transcript_sha256);
                companion_uses += played.companion_actions;
            }
        }
    }
    assert!(
        companion_uses > 0,
        "Zirda companion special action was never used in a public session"
    );
}

/// Without a session stack-size cap, the engine itself imposes no stack cap:
/// with Zirda, the Dawnwaker and Basalt Monolith, stacking untap activations
/// grows the stack well past 600 items without halting.
#[test]
fn zirda_monolith_untap_activations_do_not_halt_without_a_session_stack_cap() {
    let items = 640usize;
    let mut state = plains();
    put(&mut state, P0, "Zirda, the Dawnwaker", Zone::Battlefield);
    let monolith = put(&mut state, P0, "Basalt Monolith", Zone::Battlefield);
    for _ in 0..items {
        pool(&mut state, P0, &[], 1);
        activate(&mut state, monolith, 0, &[]);
    }
    pool(&mut state, P0, &[], 1);
    assert!(activatable(&mut state, monolith, 0));
    assert_eq!(state.stack.len(), items);
    assert_eq!(state.engine.halted, None);
    assert!(matches!(
        engine::advance_until_decision(&mut state),
        Decision::CastSpellOrPass { .. }
    ));
}

fn absorbing_man_copying_enduring_innocence() -> (GameState, ObjectId, ObjectId) {
    let mut state = plains();
    let ab_man = put(&mut state, P0, "Absorbing Man", Zone::Battlefield);
    let innocence = put(&mut state, P0, "Enduring Innocence", Zone::Battlefield);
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
            Decision::ChooseTargets { .. } => Some(Action::ChooseTarget(Target::Object(innocence))),
            _ => None,
        },
    );
    assert_eq!(state.objects.get(ab_man).card_def, id("Enduring Innocence"));
    assert!(engine::object_has_type(&state, ab_man, CardType::Creature));
    (state, ab_man, innocence)
}

#[test]
fn absorbing_man_copying_enduring_innocence_dies_returns_as_enchantment_and_restores_cleanly() {
    let (mut state, ab_man, _innocence) = absorbing_man_copying_enduring_innocence();
    let battlefield_generation = state.objects.get(ab_man).zone_change_count;

    // Kill Absorbing Man while it is a creature copy of Enduring Innocence.
    event::propose_and_commit(
        &mut state,
        ProposedEvent::zone_change(ab_man, Zone::Graveyard),
    );
    let decision = engine::advance_until_decision(&mut state);
    assert!(
        matches!(decision, Decision::CastSpellOrPass { .. }),
        "expected CastSpellOrPass with Enduring return trigger on stack, got {decision:?}"
    );
    assert_eq!(state.engine.halted, None);
    let trigger = state
        .stack
        .iter()
        .find(|item| {
            item.source == ab_man && item.kind == mtg_kernel::state::StackItemKind::TriggeredAbility
        })
        .expect("Absorbing Man's copied Enduring return trigger is on the stack");
    let contract = trigger
        .v4
        .ability_source_contract
        .expect("copied departure contract");
    assert_eq!(contract.card_def, id("Enduring Innocence"));
    assert_eq!(contract.zone, Zone::Battlefield);
    assert_eq!(contract.zone_change_count, battlefield_generation);

    // Snapshot and restore with the trigger on the stack; both live and restored
    // states must validate and resolve identically.
    let encoded = serde_json::to_string(&state).unwrap();
    let mut restored: GameState = serde_json::from_str(&encoded).unwrap();
    for branch in [&mut state, &mut restored] {
        settled(branch);
        assert_eq!(branch.engine.halted, None);
        let returned = branch.objects.get(ab_man);
        assert_eq!(returned.zone, Zone::Battlefield);
        assert_eq!(returned.owner, P0);
        assert_eq!(returned.controller, P0);
        assert_eq!(returned.card_def, id("Absorbing Man"));
        assert!(returned.v4.enduring_enchantment_v1);
        assert!(engine::object_has_type(
            branch,
            ab_man,
            CardType::Enchantment
        ));
        assert!(!engine::object_has_type(branch, ab_man, CardType::Creature));
    }
    assert_eq!(
        serde_json::to_vec(&state).unwrap(),
        serde_json::to_vec(&restored).unwrap()
    );

    // Exiling Absorbing Man from the graveyard before the trigger resolves
    // prevents the return (CR 400.7).
    let (mut exiled_state, exiled_ab, _) = absorbing_man_copying_enduring_innocence();
    event::propose_and_commit(
        &mut exiled_state,
        ProposedEvent::zone_change(exiled_ab, Zone::Graveyard),
    );
    assert!(matches!(
        engine::advance_until_decision(&mut exiled_state),
        Decision::CastSpellOrPass { .. }
    ));
    event::propose_and_commit(
        &mut exiled_state,
        ProposedEvent::zone_change(exiled_ab, Zone::Exile),
    );
    settled(&mut exiled_state);
    assert_eq!(exiled_state.engine.halted, None);
    assert_eq!(exiled_state.objects.get(exiled_ab).zone, Zone::Exile);
}

#[test]
fn absorbing_man_copying_enduring_innocence_in_two_trigger_order_batch_resolves_cleanly() {
    for perm in [vec![0, 1], vec![1, 0]] {
        let (mut state, ab_man, innocence) = absorbing_man_copying_enduring_innocence();

        // Both Absorbing Man (copying Enduring Innocence) and genuine Enduring
        // Innocence die simultaneously, creating a 2-trigger OrderTriggers batch.
        event::propose_and_commit_batch(
            &mut state,
            vec![
                ProposedEvent::zone_change(ab_man, Zone::Graveyard),
                ProposedEvent::zone_change(innocence, Zone::Graveyard),
            ],
        );

        let decision = engine::advance_until_decision(&mut state);
        match &decision {
            Decision::OrderTriggers { player, pending } => {
                assert_eq!(*player, P0);
                assert_eq!(pending.len(), 2);
            }
            other => panic!("expected 2-trigger OrderTriggers, got {other:?}"),
        }

        // Snapshot and restore while paused at OrderTriggers.
        let encoded = serde_json::to_string(&state).unwrap();
        let mut restored: GameState = serde_json::from_str(&encoded).unwrap();
        for branch in [&mut state, &mut restored] {
            engine::step(branch, Action::OrderTriggers(perm.clone()))
                .expect("valid OrderTriggers must not fail placement validation");
            assert_eq!(branch.engine.halted, None);
            assert_eq!(branch.stack.len(), 2);

            settled(branch);
            assert_eq!(branch.engine.halted, None);
            for returned_id in [ab_man, innocence] {
                let returned = branch.objects.get(returned_id);
                assert_eq!(returned.zone, Zone::Battlefield);
                assert!(returned.v4.enduring_enchantment_v1);
                assert!(engine::object_has_type(
                    branch,
                    returned_id,
                    CardType::Enchantment
                ));
                assert!(!engine::object_has_type(
                    branch,
                    returned_id,
                    CardType::Creature
                ));
            }
            assert_eq!(branch.objects.get(ab_man).card_def, id("Absorbing Man"));
            assert_eq!(
                branch.objects.get(innocence).card_def,
                id("Enduring Innocence")
            );
        }
        assert_eq!(
            serde_json::to_vec(&state).unwrap(),
            serde_json::to_vec(&restored).unwrap()
        );

        // Once returned as a noncreature enchantment, genuine Enduring Innocence
        // dying again does not re-trigger its DiesIfWasCreature return.
        event::propose_and_commit(
            &mut state,
            ProposedEvent::zone_change(innocence, Zone::Graveyard),
        );
        settled(&mut state);
        assert_eq!(state.objects.get(innocence).zone, Zone::Graveyard);
    }
}

// ---- Absorbing Man triggers only from the battlefield --------------------------

/// The same game after a save and a load.
fn reload(state: &GameState) -> GameState {
    serde_json::from_slice(&serde_json::to_vec(state).unwrap()).unwrap()
}

/// `actor`'s first main phase. Their Mind Stone is a legal target for
/// Absorbing Man's ability.
fn main_phase_with_mind_stone(actor: PlayerId) -> (GameState, ObjectId) {
    let mut state = plains();
    state.active_player = actor;
    state.priority_player = actor;
    let stone = put(&mut state, actor, "Mind Stone", Zone::Battlefield);
    (state, stone)
}

/// Plays from the opponent's turn to `actor`'s next precombat main phase and
/// on until `actor` may act with an empty stack. Returns the source of each
/// target choice on the way, and answers each with `stone`.
fn precombat_main_choices(
    state: &mut GameState,
    actor: PlayerId,
    stone: ObjectId,
) -> Vec<ObjectId> {
    assert_eq!(state.active_player, actor.opponent());
    pass_until(state, |state| {
        state.active_player == actor && state.step == Step::Main1
    });
    let mut sources = Vec::new();
    for _ in 0..40 {
        match next(state) {
            Decision::ChooseTargets {
                spell,
                legal_targets,
                ..
            } => {
                assert!(legal_targets.contains(&Target::Object(stone)));
                sources.push(spell);
                act(state, Action::ChooseTarget(Target::Object(stone)));
            }
            Decision::OrderTriggers { pending, .. } => {
                act(state, Action::OrderTriggers((0..pending.len()).collect()))
            }
            Decision::CastSpellOrPass { player, .. }
                if state.stack.is_empty() && state.engine.pending_triggers.is_empty() =>
            {
                assert_eq!(player, actor);
                assert_eq!(state.step, Step::Main1);
                return sources;
            }
            Decision::CastSpellOrPass { .. } => act(state, Action::Pass),
            other => panic!("unexpected choice: {other:?}"),
        }
    }
    panic!("the main phase never settled");
}

/// Runs `check` on the game and on the same game loaded from a save during
/// the opponent's turn. Both must end in the same state.
fn live_and_reloaded(mut state: GameState, actor: PlayerId, check: impl Fn(&mut GameState)) {
    pass_until(&mut state, |state| state.active_player == actor.opponent());
    let mut loaded = reload(&state);
    check(&mut state);
    check(&mut loaded);
    assert_eq!(
        serde_json::to_vec(&state).unwrap(),
        serde_json::to_vec(&loaded).unwrap()
    );
}

/// The ability belongs to the permanent. A card in the library, hand,
/// graveyard or exile has no trigger, so its owner gets no choice and the
/// opponent learns nothing about it.
#[test]
fn cube_copies_absorbing_man_does_not_trigger_outside_the_battlefield() {
    for actor in [P0, P1] {
        for place in [Zone::Library, Zone::Hand, Zone::Graveyard, Zone::Exile] {
            let (mut state, stone) = main_phase_with_mind_stone(actor);
            let man = put(&mut state, actor, "Absorbing Man", place);
            if place == Zone::Library {
                // On the bottom, so that he is not drawn.
                let library = &mut state.players[actor.index()].library;
                let card = library.remove(0);
                assert_eq!(card, man);
                library.push(card);
            }
            live_and_reloaded(state, actor, |state| {
                let sources = precombat_main_choices(state, actor, stone);
                assert!(sources.is_empty(), "{actor:?} {place:?}: {sources:?}");
                assert_eq!(zone(state, man), place, "{actor:?}");
            });
        }
    }
}

/// Oko's +1 leaves him a 3/3 Elk with no abilities, so nothing triggers.
#[test]
fn cube_copies_absorbing_man_does_not_trigger_as_an_elk() {
    for actor in [P0, P1] {
        let (mut state, stone) = main_phase_with_mind_stone(actor);
        let man = put(&mut state, actor, "Absorbing Man", Zone::Battlefield);
        let oko = put(&mut state, actor, "Oko, Thief of Crowns", Zone::Hand);
        pool(&mut state, actor, &[ManaColor::G, ManaColor::U], 1);
        cast(&mut state, oko, &[]);
        settled(&mut state);
        activate(&mut state, oko, 1, &[Target::Object(man)]);
        settled(&mut state);
        assert_eq!(power_toughness(&state, man), (3, 3));
        live_and_reloaded(state, actor, |state| {
            let sources = precombat_main_choices(state, actor, stone);
            assert!(sources.is_empty(), "{actor:?}: {sources:?}");
            assert_eq!(power_toughness(state, man), (3, 3));
            assert_eq!(state.objects.get(man).card_def, id("Absorbing Man"));
        });
    }
}

/// One Absorbing Man on the battlefield still triggers once, however many
/// others are elsewhere.
#[test]
fn cube_copies_absorbing_man_on_the_battlefield_triggers_exactly_once() {
    for actor in [P0, P1] {
        let (mut state, stone) = main_phase_with_mind_stone(actor);
        let man = put(&mut state, actor, "Absorbing Man", Zone::Battlefield);
        for place in [Zone::Hand, Zone::Graveyard, Zone::Exile] {
            put(&mut state, actor, "Absorbing Man", place);
        }
        live_and_reloaded(state, actor, |state| {
            let sources = precombat_main_choices(state, actor, stone);
            assert_eq!(sources, [man], "{actor:?}");
            assert_eq!(state.objects.get(man).card_def, id("Mind Stone"));
            assert_eq!(engine::effective_name(state, man), "Absorbing Man");
            assert_eq!(power_toughness(state, man), (4, 4));
        });
    }
}

// ---- Absorbing Man phased out ---------------------------------------------------

/// Absorbing Man copied Mind Stone in `actor`'s last main phase. It is now
/// the opponent's main phase. Returns the Mind Stone and Absorbing Man.
fn man_as_stone_on_the_opponents_turn(actor: PlayerId) -> (GameState, ObjectId, ObjectId) {
    let (mut state, stone) = main_phase_with_mind_stone(actor);
    let man = put(&mut state, actor, "Absorbing Man", Zone::Battlefield);
    pass_until(&mut state, |s| s.active_player == actor.opponent());
    assert_eq!(precombat_main_choices(&mut state, actor, stone), [man]);
    pass_until(&mut state, |s| {
        s.active_player == actor.opponent() && s.step == Step::Main1
    });
    is_the_stone(&state, man);
    (state, stone, man)
}

fn is_the_stone(state: &GameState, man: ObjectId) {
    assert_eq!(state.objects.get(man).card_def, id("Mind Stone"));
    assert_eq!(engine::effective_name(state, man), "Absorbing Man");
    assert_eq!(power_toughness(state, man), (4, 4));
}

/// `player` takes `man`, an artifact now, with Dack Fayden's -2.
fn dack_takes(state: &mut GameState, player: PlayerId, man: ObjectId) {
    let dack = put(state, player, "Dack Fayden", Zone::Hand);
    pool(state, player, &[ManaColor::U, ManaColor::R], 1);
    cast(state, dack, &[]);
    settled(state);
    activate(state, dack, 1, &[Target::Object(man)]);
    settled(state);
    assert_eq!(state.objects.get(man).controller, player);
}

/// `player` plays Talon Gates of Madara, and `man` phases out.
fn gates_phase_out(state: &mut GameState, player: PlayerId, man: ObjectId) {
    let gates = put(state, player, "Talon Gates of Madara", Zone::Hand);
    next(state);
    act(state, Action::PlayLand(gates));
    settle_choosing(state, man);
    assert_eq!(zone(state, man), Zone::Command);
    assert_eq!(state.objects.get(man).card_def, id("Mind Stone"));
}

/// The opponent takes Absorbing Man and phases him out. His copy ends while he
/// is away, so he phases in under the opponent's control as himself, and his
/// ability triggers there.
#[test]
fn cube_copies_absorbing_man_changes_back_while_phased_out() {
    for actor in [P0, P1] {
        let opponent = actor.opponent();
        let (mut state, stone, man) = man_as_stone_on_the_opponents_turn(actor);
        let mut leaving = state.clone();
        die(&mut leaving, man);
        assert_eq!(leaving.objects.get(man).card_def, id("Absorbing Man"));

        dack_takes(&mut state, opponent, man);
        gates_phase_out(&mut state, opponent, man);
        live_and_reloaded(state, actor, |state| {
            pass_until(state, |s| s.active_player == actor);
            assert_eq!(zone(state, man), Zone::Command);
            assert_eq!(state.objects.get(man).card_def, id("Absorbing Man"));
            let sources = precombat_main_choices(state, opponent, stone);
            assert_eq!(sources, [man], "{actor:?}");
            assert_eq!(state.objects.get(man).controller, opponent);
            is_the_stone(state, man);
            die(state, man);
            assert_eq!(state.objects.get(man).card_def, id("Absorbing Man"));
            assert!(state.players[actor.index()].graveyard.contains(&man));
        });
    }
}

/// In the same position the opponent takes an extra turn. Absorbing Man phases
/// in before his copy ends, so he is still the Mind Stone until `actor`'s next
/// turn.
#[test]
fn cube_copies_absorbing_man_phases_in_with_a_copy_that_has_not_ended() {
    for actor in [P0, P1] {
        let opponent = actor.opponent();
        let (mut state, _, man) = man_as_stone_on_the_opponents_turn(actor);
        dack_takes(&mut state, opponent, man);
        gates_phase_out(&mut state, opponent, man);
        let walk = put(&mut state, opponent, "Time Walk", Zone::Hand);
        pool(&mut state, opponent, &[ManaColor::U], 1);
        cast(&mut state, walk, &[]);
        settled(&mut state);
        live_and_reloaded(state, actor, |state| {
            pass_until(state, |s| zone(s, man) == Zone::Battlefield);
            assert_eq!(state.active_player, opponent, "the extra turn");
            is_the_stone(state, man);
            pass_until(state, |s| s.active_player == actor);
            assert_eq!(state.objects.get(man).card_def, id("Absorbing Man"));
            assert_eq!(state.objects.get(man).controller, opponent);
        });
    }
}

/// Absorbing Man phases out and in under his own controller. He changes back at
/// the start of that turn, and his ability triggers in its main phase.
#[test]
fn cube_copies_absorbing_man_phases_in_under_his_own_controller() {
    for actor in [P0, P1] {
        let (mut state, stone, man) = man_as_stone_on_the_opponents_turn(actor);
        gates_phase_out(&mut state, actor.opponent(), man);
        live_and_reloaded(state, actor, |state| {
            pass_until(state, |s| s.active_player == actor);
            assert_eq!(zone(state, man), Zone::Battlefield);
            assert_eq!(state.objects.get(man).card_def, id("Absorbing Man"));
            pass_until(state, |s| s.step == Step::Main1);
            let decision = next(state);
            assert!(
                matches!(&decision, Decision::ChooseTargets { spell, legal_targets, .. }
                    if *spell == man && legal_targets.contains(&Target::Object(stone))),
                "{actor:?}: {decision:?}"
            );
        });
    }
}

// ---- Absorbing Man's copy with another copy effect -----------------------------

/// Uses `host`'s delirium ability, gained or its own, on graveyard card
/// `card`.
fn woodland_becomes(state: &mut GameState, actor: PlayerId, host: ObjectId, card: ObjectId) {
    pool(state, actor, &[ManaColor::G, ManaColor::G], 2);
    activate(state, host, 0, &[Target::Object(card)]);
    settled(state);
    assert_eq!(
        state.objects.get(host).card_def,
        state.objects.get(card).card_def
    );
}

/// Whether the save has an order for two copy effects on one permanent.
fn saves_an_order(state: &GameState) -> bool {
    let save = serde_json::to_value(state).unwrap();
    save["eternal_v1"].get("copy_order").is_some()
}

fn die(state: &mut GameState, object: ObjectId) {
    event::propose_and_commit(state, ProposedEvent::zone_change(object, Zone::Graveyard));
    assert_eq!(zone(state, object), Zone::Graveyard);
}

/// Shifting Woodland becomes Absorbing Man in the upkeep, so his ability
/// triggers in the main phase and copies Mind Stone until the player's next
/// turn. Woodland's copy ends at cleanup, beneath his.
#[test]
fn cube_copies_woodland_as_absorbing_man_keeps_his_copy_until_the_next_turn() {
    for actor in [P0, P1] {
        let (mut state, stone) = main_phase_with_mind_stone(actor);
        let woodland = put(&mut state, actor, "Shifting Woodland", Zone::Battlefield);
        let man = put(&mut state, actor, "Absorbing Man", Zone::Graveyard);
        for card in ["Lightning Bolt", "Island", "Sol Ring"] {
            put(&mut state, actor, card, Zone::Graveyard);
        }
        pass_until(&mut state, |s| s.active_player == actor.opponent());
        pass_until(&mut state, |s| {
            s.active_player == actor && s.step == Step::Upkeep
        });
        woodland_becomes(&mut state, actor, woodland, man);
        run_until(
            &mut state,
            |s| {
                s.step == Step::Main1
                    && s.stack.is_empty()
                    && s.engine.pending_triggers.is_empty()
                    && s.objects.get(woodland).card_def == id("Mind Stone")
            },
            |_, decision| match decision {
                Decision::ChooseTargets { .. } => Some(Action::ChooseTarget(Target::Object(stone))),
                _ => None,
            },
        );
        assert_eq!(state.active_player, actor);
        assert!(saves_an_order(&state));
        let absorbing = |state: &GameState| {
            assert_eq!(state.objects.get(woodland).card_def, id("Mind Stone"));
            assert_eq!(engine::effective_name(state, woodland), "Absorbing Man");
            assert_eq!(power_toughness(state, woodland), (4, 4));
        };
        absorbing(&state);
        // `live_and_reloaded` saves and loads after the cleanup.
        let mut before_cleanup = reload(&state);
        pass_until(&mut before_cleanup, |s| s.active_player == actor.opponent());
        absorbing(&before_cleanup);
        live_and_reloaded(state, actor, |state| {
            absorbing(state);
            assert!(!saves_an_order(state));
            let sources = precombat_main_choices(state, actor, stone);
            assert!(sources.is_empty(), "{actor:?}: {sources:?}");
            assert_eq!(
                state.objects.get(woodland).card_def,
                id("Shifting Woodland")
            );
            assert!(!engine::object_has_type(
                state,
                woodland,
                CardType::Creature
            ));
            die(state, woodland);
            assert_eq!(
                state.objects.get(woodland).card_def,
                id("Shifting Woodland")
            );
        });
    }
}

/// Absorbing Man copies Thespian's Stage and uses its ability on a land. That
/// copy has no end, so his own, which has one, is replaced: he stays the land
/// and keeps Stage's ability after his next turn begins.
#[test]
fn cube_copies_absorbing_man_as_stage_stays_the_land() {
    for actor in [P0, P1] {
        let mut state = plains();
        state.active_player = actor;
        state.priority_player = actor;
        let man = put(&mut state, actor, "Absorbing Man", Zone::Battlefield);
        let stage = put(&mut state, actor, "Thespian's Stage", Zone::Battlefield);
        let island = put(
            &mut state,
            actor.opponent(),
            "Volcanic Island",
            Zone::Battlefield,
        );
        pass_until(&mut state, |s| s.active_player == actor.opponent());
        assert_eq!(precombat_main_choices(&mut state, actor, stage), [man]);
        assert_eq!(state.objects.get(man).card_def, id("Thespian's Stage"));
        pool(&mut state, actor, &[], 2);
        activate(&mut state, man, 0, &[Target::Object(island)]);
        settled(&mut state);
        let is_the_land = |state: &GameState| {
            assert_eq!(state.objects.get(man).card_def, id("Volcanic Island"));
            assert_eq!(engine::effective_name(state, man), "Volcanic Island");
            assert!(!engine::object_has_type(state, man, CardType::Creature));
            assert!(!saves_an_order(state));
        };
        // Also loaded in the same turn, before `live_and_reloaded` does.
        let mut same_turn = reload(&state);
        for state in [&mut same_turn, &mut state] {
            next(state);
            is_the_land(state);
        }
        live_and_reloaded(state, actor, |state| {
            is_the_land(state);
            let sources = precombat_main_choices(state, actor, stage);
            assert!(sources.is_empty(), "{actor:?}: {sources:?}");
            is_the_land(state);
            let kept = CARD_DEFS[id("Volcanic Island") as usize]
                .activated_abilities
                .len();
            pool(state, actor, &[], 2);
            let kept = u8::try_from(kept).unwrap();
            activate(state, man, kept, &[Target::Object(stage)]);
            settled(state);
            assert_eq!(state.objects.get(man).card_def, id("Thespian's Stage"));
            die(state, man);
            assert_eq!(state.objects.get(man).card_def, id("Absorbing Man"));
        });
    }
}

#[path = "eternal_cube_c8c_v1/kept_stage_ability.rs"]
mod kept_stage_ability;

/// Absorbing Man, as the opponent's Shifting Woodland, uses its ability. He is
/// a plain Baleful Strix until cleanup, then his own copy shows again until
/// his next turn.
#[test]
fn cube_copies_woodland_copy_covers_absorbing_man_until_cleanup() {
    for actor in [P0, P1] {
        let mut state = plains();
        state.active_player = actor;
        state.priority_player = actor;
        let man = put(&mut state, actor, "Absorbing Man", Zone::Battlefield);
        let model = put(
            &mut state,
            actor.opponent(),
            "Shifting Woodland",
            Zone::Battlefield,
        );
        let strix = put(&mut state, actor, "Baleful Strix", Zone::Graveyard);
        for card in ["Lightning Bolt", "Island"] {
            put(&mut state, actor, card, Zone::Graveyard);
        }
        pass_until(&mut state, |s| s.active_player == actor.opponent());
        assert_eq!(precombat_main_choices(&mut state, actor, model), [man]);
        assert_eq!(state.objects.get(man).card_def, id("Shifting Woodland"));
        assert_eq!(power_toughness(&state, man), (4, 4));
        woodland_becomes(&mut state, actor, man, strix);
        for state in [reload(&state), state.clone()] {
            assert!(saves_an_order(&state));
            assert_eq!(engine::effective_name(&state, man), "Baleful Strix");
            assert_eq!(power_toughness(&state, man), (1, 1));
        }
        let mut leaving = state.clone();
        die(&mut leaving, man);
        assert_eq!(leaving.objects.get(man).card_def, id("Absorbing Man"));
        live_and_reloaded(state, actor, |state| {
            assert!(!saves_an_order(state));
            assert_eq!(state.objects.get(man).card_def, id("Shifting Woodland"));
            assert_eq!(engine::effective_name(state, man), "Absorbing Man");
            assert_eq!(power_toughness(state, man), (4, 4));
            pass_until(state, |s| s.active_player == actor);
            assert_eq!(state.objects.get(man).card_def, id("Absorbing Man"));
            die(state, man);
            assert_eq!(state.objects.get(man).card_def, id("Absorbing Man"));
        });
    }
}

/// Absorbing Man is Mind Stone and then the opponent's Llanowar Elves through
/// Assimilation Aegis. His own copy ends beneath when his next turn begins, so
/// he is himself without the Aegis. Before that, he is Mind Stone again.
#[test]
fn cube_copies_absorbing_mans_copy_ends_beneath_an_aegis_copy() {
    use mtg_kernel::eternal_cards_v1::e3::cavern_type_options;

    for actor in [P0, P1] {
        let (mut state, stone) = main_phase_with_mind_stone(actor);
        let man = put(&mut state, actor, "Absorbing Man", Zone::Battlefield);
        pass_until(&mut state, |s| s.active_player == actor.opponent());
        assert_eq!(precombat_main_choices(&mut state, actor, stone), [man]);
        let opponent = actor.opponent();
        let elves = put(&mut state, opponent, "Llanowar Elves", Zone::Battlefield);
        let aegis = put(&mut state, actor, "Assimilation Aegis", Zone::Hand);
        pool(&mut state, actor, &[ManaColor::U, ManaColor::W], 1);
        cast(&mut state, aegis, &[]);
        settle_choosing(&mut state, elves);
        pool(&mut state, actor, &[ManaColor::W; 2], 0);
        activate(&mut state, aegis, 0, &[Target::Object(man)]);
        settled(&mut state);
        assert!(saves_an_order(&state));
        let is_elves = |state: &GameState| {
            assert_eq!(state.objects.get(man).card_def, id("Llanowar Elves"));
            assert_eq!(engine::effective_name(state, man), "Llanowar Elves");
            assert_eq!(power_toughness(state, man), (1, 1), "{actor:?}");
            // He still counts as his own card, a Human Villain.
            assert!(cavern_type_options(state, actor).contains(&Subtype::Villain));
        };
        let without_aegis = |state: &mut GameState, shown: &str| {
            let disenchant = put(state, actor, "Disenchant", Zone::Hand);
            pool(state, actor, &[ManaColor::W], 1);
            cast(state, disenchant, &[Target::Object(aegis)]);
            settled(state);
            assert_eq!(zone(state, aegis), Zone::Graveyard);
            assert!(!saves_an_order(state));
            assert_eq!(state.objects.get(man).card_def, id(shown));
            assert_eq!(engine::effective_name(state, man), "Absorbing Man");
            assert_eq!(power_toughness(state, man), (4, 4));
        };
        is_elves(&state);
        without_aegis(&mut state.clone(), "Mind Stone");
        live_and_reloaded(state, actor, |state| {
            is_elves(state);
            assert!(saves_an_order(state));
            let sources = precombat_main_choices(state, actor, stone);
            assert!(sources.is_empty(), "{actor:?}: {sources:?}");
            assert!(!saves_an_order(state));
            is_elves(state);
            without_aegis(state, "Absorbing Man");
        });
    }
}

/// Absorbing Man is Thespian's Stage. On their turn the opponent's Phyrexian
/// Metamorph, returned with Reanimate, copies him, and then he uses Stage's
/// ability. That copy has no end and replaces his own, so his record is gone
/// when the game is loaded before his next turn.
#[test]
fn cube_copies_load_accepts_a_copied_absorbing_man_whose_copy_was_replaced() {
    for actor in [P0, P1] {
        let mut state = plains();
        state.active_player = actor;
        state.priority_player = actor;
        let man = put(&mut state, actor, "Absorbing Man", Zone::Battlefield);
        let stage = put(&mut state, actor, "Thespian's Stage", Zone::Battlefield);
        let opponent = actor.opponent();
        let island = put(&mut state, opponent, "Volcanic Island", Zone::Battlefield);
        pass_until(&mut state, |s| s.active_player == opponent);
        assert_eq!(precombat_main_choices(&mut state, actor, stage), [man]);
        pass_until(&mut state, |s| {
            s.active_player == opponent && s.step == Step::Main1 && s.stack.is_empty()
        });
        let metamorph = put(&mut state, opponent, "Phyrexian Metamorph", Zone::Graveyard);
        let reanimate = put(&mut state, opponent, "Reanimate", Zone::Hand);
        pool(&mut state, opponent, &[ManaColor::B], 0);
        cast(&mut state, reanimate, &[Target::Object(metamorph)]);
        settle_choosing(&mut state, man);
        let is_a_copied_man = |state: &GameState| {
            assert_eq!(zone(state, metamorph), Zone::Battlefield);
            let shown = state.objects.get(metamorph).card_def;
            assert_eq!(shown, id("Thespian's Stage"));
            assert_eq!(engine::effective_name(state, metamorph), "Absorbing Man");
            assert_eq!(power_toughness(state, metamorph), (4, 4));
        };
        is_a_copied_man(&state);
        // The opponent passes, and he uses Stage's ability on their turn.
        act(&mut state, Action::Pass);
        pool(&mut state, actor, &[], 2);
        activate(&mut state, man, 0, &[Target::Object(island)]);
        settled(&mut state);
        live_and_reloaded(state, actor, |state| {
            priority(state);
            assert_eq!(state.active_player, opponent);
            assert_eq!(state.objects.get(man).card_def, id("Volcanic Island"));
            is_a_copied_man(state);
        });
    }
}

// ---- Absorbing Man as a prototyped Golem -------------------------------------------

/// Casts `actor`'s Boulderbranch Golem for its prototype cost, or puts one onto
/// the battlefield that is not prototyped.
fn golem(state: &mut GameState, actor: PlayerId, prototyped: bool) -> ObjectId {
    if !prototyped {
        return put(state, actor, "Boulderbranch Golem", Zone::Battlefield);
    }
    let golem = put(state, actor, "Boulderbranch Golem", Zone::Hand);
    pool(state, actor, &[ManaColor::G], 3);
    assert!(castable(state, golem));
    act(state, Action::CastSpell(golem));
    if let Decision::ChooseCastMode { .. } = next(state) {
        act(state, Action::ChooseCastMode(CastMode::Alternative));
    }
    settled(state);
    assert_eq!(zone(state, golem), Zone::Battlefield);
    golem
}

/// `object` shows the Golem card under the name `name`. Prototyped, it is green
/// with mana value 4, and otherwise colorless with mana value 7.
fn is_golem(state: &GameState, object: ObjectId, name: &str, size: (i32, i32), prototyped: bool) {
    use mtg_kernel::card_def::mana_color_mask;
    assert_eq!(
        state.objects.get(object).card_def,
        id("Boulderbranch Golem")
    );
    assert_eq!(engine::effective_name(state, object), name);
    assert_eq!(power_toughness(state, object), size);
    let (value, colors) = if prototyped {
        (4, mana_color_mask(ManaColor::G))
    } else {
        (7, 0)
    };
    assert_eq!(engine::object_mana_value(state, object), value);
    assert_eq!(engine::object_color_mask(state, object), colors);
}

/// Absorbing Man copied `actor`'s Golem in their second turn, and it is still
/// that main phase. Returns the game and Absorbing Man.
fn man_as_golem(actor: PlayerId, prototyped: bool) -> (GameState, ObjectId) {
    let mut state = plains();
    state.active_player = actor;
    state.priority_player = actor;
    let man = put(&mut state, actor, "Absorbing Man", Zone::Battlefield);
    let golem = golem(&mut state, actor, prototyped);
    let size = if prototyped { (3, 3) } else { (6, 5) };
    is_golem(&state, golem, "Boulderbranch Golem", size, prototyped);
    pass_until(&mut state, |s| s.active_player == actor.opponent());
    assert_eq!(precombat_main_choices(&mut state, actor, golem), [man]);
    is_golem(&state, man, "Absorbing Man", (4, 4), prototyped);
    (state, man)
}

/// Whether Absorbing Man's saved record says that he copied a prototyped
/// permanent.
fn saves_a_copied_prototype(state: &GameState) -> bool {
    let save = serde_json::to_value(state).unwrap();
    let records = save["eternal_v1"]["c8c"]["absorbing_copies"].as_array();
    let records = records.expect("Absorbing Man's record");
    assert_eq!(records.len(), 1);
    records[0].get("copied_prototype").is_some()
}

/// Absorbing Man copies a Golem. He is green with mana value 4 only if it is
/// prototyped, and 4/4 either way. At his next turn he is himself again.
#[test]
fn cube_copies_absorbing_man_as_a_prototyped_golem_has_its_color_and_mana_value() {
    for actor in [P0, P1] {
        for prototyped in [true, false] {
            let (state, man) = man_as_golem(actor, prototyped);
            assert_eq!(saves_a_copied_prototype(&state), prototyped);
            live_and_reloaded(state, actor, |state| {
                is_golem(state, man, "Absorbing Man", (4, 4), prototyped);
                for subtype in [Subtype::Golem, Subtype::Human, Subtype::Villain] {
                    assert!(engine::has_effective_subtype(state, man, subtype));
                }
                assert!(engine::effective_supertypes(state, man).contains(&Supertype::Legendary));
                pass_until(state, |s| s.active_player == actor);
                let own = def("Absorbing Man");
                assert_eq!(state.objects.get(man).card_def, id("Absorbing Man"));
                assert_eq!(engine::object_mana_value(state, man), own.mana_value);
                let colors = mtg_kernel::card_def::mana_colors_mask(own.colors);
                assert_eq!(engine::object_color_mask(state, man), colors);
            });
        }
    }
}

/// The opponent's Phyrexian Metamorph, returned with Reanimate, copies Absorbing
/// Man while he is a Golem. It has the same color and mana value, also after he
/// is himself again.
#[test]
fn cube_copies_metamorph_copies_absorbing_mans_prototype_values() {
    for actor in [P0, P1] {
        for prototyped in [true, false] {
            let (mut state, man) = man_as_golem(actor, prototyped);
            let opponent = actor.opponent();
            pass_until(&mut state, |s| {
                s.active_player == opponent && s.step == Step::Main1 && s.stack.is_empty()
            });
            let metamorph = put(&mut state, opponent, "Phyrexian Metamorph", Zone::Graveyard);
            let reanimate = put(&mut state, opponent, "Reanimate", Zone::Hand);
            pool(&mut state, opponent, &[ManaColor::B], 0);
            cast(&mut state, reanimate, &[Target::Object(metamorph)]);
            settle_choosing(&mut state, man);
            live_and_reloaded(state, actor, |state| {
                is_golem(state, metamorph, "Absorbing Man", (4, 4), prototyped);
                pass_until(state, |s| s.active_player == actor);
                assert_eq!(state.objects.get(man).card_def, id("Absorbing Man"));
                is_golem(state, metamorph, "Absorbing Man", (4, 4), prototyped);
            });
        }
    }
}

/// Reanimate returns a Metamorph that copies Absorbing Man while he is a
/// prototyped Golem or a full one. On his next turn he copies the other kind.
/// The Metamorph stays what it copied, and the save is accepted.
#[test]
fn cube_copies_load_accepts_a_copied_absorbing_man_who_copied_another_golem() {
    for actor in [P0, P1] {
        for prototyped in [true, false] {
            let (mut state, man) = man_as_golem(actor, prototyped);
            let other = golem(&mut state, actor, !prototyped);
            let opponent = actor.opponent();
            pass_until(&mut state, |s| {
                s.active_player == opponent && s.step == Step::Main1 && s.stack.is_empty()
            });
            let metamorph = put(&mut state, opponent, "Phyrexian Metamorph", Zone::Graveyard);
            let reanimate = put(&mut state, opponent, "Reanimate", Zone::Hand);
            pool(&mut state, opponent, &[ManaColor::B], 0);
            cast(&mut state, reanimate, &[Target::Object(metamorph)]);
            settle_choosing(&mut state, man);
            assert_eq!(precombat_main_choices(&mut state, actor, other), [man]);
            live_and_reloaded(state, actor, |state| {
                priority(state);
                act(state, Action::Pass);
                next(state);
                is_golem(state, man, "Absorbing Man", (4, 4), !prototyped);
                is_golem(state, metamorph, "Absorbing Man", (4, 4), prototyped);
            });
        }
    }
}

/// Absorbing Man is a prototyped Golem. Then he becomes the opponent's full
/// Golem through Assimilation Aegis, so he is a colorless 6/5 with mana value
/// 7. Without the Aegis he is the prototyped one again.
#[test]
fn cube_copies_aegis_copy_hides_absorbing_mans_prototype_values() {
    for actor in [P0, P1] {
        let (mut state, man) = man_as_golem(actor, true);
        let exiled = golem(&mut state, actor.opponent(), false);
        let aegis = put(&mut state, actor, "Assimilation Aegis", Zone::Hand);
        pool(&mut state, actor, &[ManaColor::U, ManaColor::W], 1);
        cast(&mut state, aegis, &[]);
        settle_choosing(&mut state, exiled);
        assert_eq!(zone(&state, exiled), Zone::Exile);
        pool(&mut state, actor, &[ManaColor::W; 2], 0);
        activate(&mut state, aegis, 0, &[Target::Object(man)]);
        settled(&mut state);
        assert!(saves_an_order(&state));
        assert!(saves_a_copied_prototype(&state));
        for mut state in [reload(&state), state] {
            is_golem(&state, man, "Boulderbranch Golem", (6, 5), false);
            let disenchant = put(&mut state, actor, "Disenchant", Zone::Hand);
            pool(&mut state, actor, &[ManaColor::W], 1);
            cast(&mut state, disenchant, &[Target::Object(aegis)]);
            settled(&mut state);
            assert_eq!(zone(&state, aegis), Zone::Graveyard);
            live_and_reloaded(state, actor, |state| {
                is_golem(state, man, "Absorbing Man", (4, 4), true);
            });
        }
    }
}

/// #1609: Absorbing Man copies the token that Reflection of Kiki-Jiki made in
/// `actor`'s upkeep. "Except it has haste" is one of its copiable values (CR
/// 707.9a), so he has haste until his copy ends, and so has a Metamorph that
/// copies him. A save from before that loads, and he goes on without haste.
#[test]
fn cube_copies_absorbing_man_copies_a_reflection_tokens_haste() {
    let hasty = |state: &GameState, object: ObjectId| {
        let has = engine::has_effective_keyword(state, object, Keywords::HASTE);
        let all = engine::effective_keywords(state, object, Keywords::HASTE);
        assert_eq!(all.has(Keywords::HASTE), has);
        has
    };
    for actor in [P0, P1] {
        let opponent = actor.opponent();
        let mut state = plains();
        state.active_player = opponent;
        state.priority_player = opponent;
        let man = put(&mut state, actor, "Absorbing Man", Zone::Battlefield);
        let enforcer = put(&mut state, actor, "Myr Enforcer", Zone::Battlefield);
        let fable = "Fable of the Mirror-Breaker";
        let fable = put(&mut state, actor, fable, Zone::Battlefield);
        event::propose_and_commit(&mut state, ProposedEvent::transform_in_place(fable, 1));
        settled(&mut state);
        pass_until(&mut state, |s| {
            s.active_player == actor && s.step == Step::Upkeep
        });
        pool(&mut state, actor, &[], 1);
        activate(&mut state, fable, 0, &[Target::Object(enforcer)]);
        settled(&mut state);
        let mut tokens = named(&state, actor, "Myr Enforcer");
        tokens.retain(|&object| object != enforcer);
        assert_eq!(tokens.len(), 1);
        run_until(
            &mut state,
            |s| s.step == Step::Main1 && s.stack.is_empty() && s.engine.pending_triggers.is_empty(),
            |_, decision| match decision {
                Decision::ChooseTargets { .. } => {
                    Some(Action::ChooseTarget(Target::Object(tokens[0])))
                }
                _ => None,
            },
        );
        assert_eq!(state.active_player, actor);
        assert_eq!(state.objects.get(man).card_def, id("Myr Enforcer"));
        assert_eq!(engine::effective_name(&state, man), "Absorbing Man");
        assert!(hasty(&state, man));

        let mut save = serde_json::to_value(&state).unwrap();
        let copies = &mut save["eternal_v1"]["c8c"]["absorbing_copies"];
        let copy = copies[0].as_object_mut().unwrap();
        assert_eq!(copy.remove("copied_haste"), Some(Value::Bool(true)));
        let old: GameState = serde_json::from_value(save).unwrap();
        // The state hash counts it.
        assert_eq!(reload(&state).state_hash(), state.state_hash());
        assert_ne!(old.state_hash(), state.state_hash());
        live_and_reloaded(old, actor, |state| {
            next(state);
            assert_eq!(state.objects.get(man).card_def, id("Myr Enforcer"));
            assert!(!hasty(state, man));
        });

        live_and_reloaded(state, actor, |state| {
            let battlefield = &state.players[actor.index()].battlefield;
            assert!(!battlefield.contains(&tokens[0]));
            assert!(hasty(state, man));
            pass_until(state, |s| s.step == Step::Main1);
            let metamorph = put(state, opponent, "Phyrexian Metamorph", Zone::Graveyard);
            let reanimate = put(state, opponent, "Reanimate", Zone::Hand);
            pool(state, opponent, &[ManaColor::B], 0);
            cast(state, reanimate, &[Target::Object(metamorph)]);
            settle_choosing(state, man);
            assert_eq!(engine::effective_name(state, metamorph), "Absorbing Man");
            assert!(hasty(state, metamorph));
            next(&mut reload(state));
            // His own copy ends as his controller's turn begins.
            pass_until(state, |s| {
                s.active_player == actor && s.step == Step::Upkeep
            });
            assert_eq!(state.objects.get(man).card_def, id("Absorbing Man"));
            assert!(!hasty(state, man));
            assert!(hasty(state, metamorph));
            next(&mut reload(state));
        });
    }
}

/// The state hash counts that Absorbing Man copied a prototyped permanent.
#[test]
fn cube_copies_state_hash_counts_a_copied_prototype() {
    let (state, _) = man_as_golem(P0, true);
    assert!(saves_a_copied_prototype(&state));
    let mut save = serde_json::to_value(&state).unwrap();
    let record = &mut save["eternal_v1"]["c8c"]["absorbing_copies"][0];
    let record = record.as_object_mut().unwrap();
    assert!(record.remove("copied_prototype").is_some());
    let without: GameState = serde_json::from_value(save).unwrap();
    assert!(!saves_a_copied_prototype(&without));
    assert_ne!(state.state_hash(), without.state_hash());
    assert_eq!(state.state_hash(), reload(&state).state_hash());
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

/// The save of `state`, changed to say that `metamorph` copied a full Golem and not
/// a prototyped one.
fn save_with_a_full_golem(state: &GameState, metamorph: ObjectId) -> Value {
    let mut state = state.clone();
    state.objects.get_mut(metamorph).v4.effective_color_mask = 0;
    let mut save = serde_json::to_value(&state).unwrap();
    let mut receipts = 0;
    for event in save["engine"]["event_history"].as_array_mut().unwrap() {
        let Some(entry) = event.get_mut("MeddlingMageEntryV1") else {
            continue;
        };
        for row in ["NoncastCopyPrepared", "MetamorphCopied"] {
            if let Some(row) = entry["journal"].get_mut(row) {
                let prototyped = &mut row["copy"]["values"]["prototyped"];
                assert_eq!(*prototyped, true);
                *prototyped = false.into();
                receipts += 1;
            }
        }
    }
    assert_eq!(receipts, 2);
    let marks = &mut save["eternal_v1"]["pf2c"]["prototyped_permanents"];
    let marks = marks.as_array_mut().unwrap();
    let before = marks.len();
    marks.retain(|link| link["object"] != metamorph.0);
    assert_eq!(marks.len(), before - 1);
    save
}

/// A returned Metamorph copied Absorbing Man while he was a prototyped Golem. A
/// save changed to say that he was a full one is refused, until he copies a full
/// Golem himself.
#[test]
fn cube_copies_load_refuses_other_golem_values_than_absorbing_man_has() {
    for actor in [P0, P1] {
        let (mut state, man) = man_as_golem(actor, true);
        let full = golem(&mut state, actor, false);
        let opponent = actor.opponent();
        pass_until(&mut state, |s| {
            s.active_player == opponent && s.step == Step::Main1 && s.stack.is_empty()
        });
        let metamorph = put(&mut state, opponent, "Phyrexian Metamorph", Zone::Graveyard);
        let reanimate = put(&mut state, opponent, "Reanimate", Zone::Hand);
        pool(&mut state, opponent, &[ManaColor::B], 0);
        cast(&mut state, reanimate, &[Target::Object(metamorph)]);
        settle_choosing(&mut state, man);
        next(&mut state);
        is_golem(&state, metamorph, "Absorbing Man", (4, 4), true);
        assert!(loads(&serde_json::to_value(&state).unwrap()));
        assert!(!loads(&save_with_a_full_golem(&state, metamorph)));
        assert_eq!(precombat_main_choices(&mut state, actor, full), [man]);
        assert!(loads(&save_with_a_full_golem(&state, metamorph)));
    }
}

/// Absorbing Man copies the opponent's Metamorph, which is a copy of him, so he
/// still has his ability. Dack Fayden takes him, and in the opponent's extra turn
/// he copies a Golem while that first copy lasts. He has the Golem's prototype
/// values too, until the opponent's next turn.
#[test]
fn cube_copies_absorbing_man_copies_a_prototyped_golem_over_his_own_copy() {
    for actor in [P0, P1] {
        for prototyped in [true, false] {
            let opponent = actor.opponent();
            let mut state = plains();
            state.active_player = actor;
            state.priority_player = actor;
            let man = put(&mut state, actor, "Absorbing Man", Zone::Battlefield);
            let golem = golem(&mut state, actor, prototyped);
            pass_until(&mut state, |s| {
                s.active_player == opponent && s.step == Step::Main1 && s.stack.is_empty()
            });
            let metamorph = put(&mut state, opponent, "Phyrexian Metamorph", Zone::Hand);
            pool(&mut state, opponent, &[ManaColor::U], 3);
            cast(&mut state, metamorph, &[]);
            settle_choosing(&mut state, man);
            assert_eq!(state.objects.get(metamorph).card_def, id("Absorbing Man"));
            assert_eq!(precombat_main_choices(&mut state, actor, metamorph), [man]);
            assert!(engine::object_has_type(&state, man, CardType::Artifact));
            die(&mut state, metamorph);

            pass_until(&mut state, |s| {
                s.active_player == opponent && s.step == Step::Main1 && s.stack.is_empty()
            });
            dack_takes(&mut state, opponent, man);
            let walk = put(&mut state, opponent, "Time Walk", Zone::Hand);
            pool(&mut state, opponent, &[ManaColor::U], 1);
            cast(&mut state, walk, &[]);
            settled(&mut state);
            pass_until(&mut state, |s| s.step != Step::Main1);
            pass_until(&mut state, |s| s.step == Step::Main1);
            assert_eq!(state.active_player, opponent, "the extra turn");
            settle_choosing(&mut state, golem);
            is_golem(&state, man, "Absorbing Man", (4, 4), prototyped);
            assert_eq!(saves_a_copied_prototype(&state), prototyped);
            live_and_reloaded(state, actor, |state| {
                priority(state);
                is_golem(state, man, "Absorbing Man", (4, 4), prototyped);
                pass_until(state, |s| s.active_player == actor);
                is_golem(state, man, "Absorbing Man", (4, 4), prototyped);
                pass_until(state, |s| s.active_player == opponent);
                assert_eq!(state.objects.get(man).card_def, id("Absorbing Man"));
            });
        }
    }
}

/// Phyrexian Metamorph entered as the opponent's Absorbing Man, became a Mind
/// Stone with his ability, and an Assimilation Aegis makes it Llanowar Elves. An
/// older save has no order of the two copies. Metamorph is no artifact there either.
#[test]
fn cube_copies_old_save_hides_that_a_metamorph_as_absorbing_man_is_an_artifact() {
    for actor in [P0, P1] {
        let opponent = actor.opponent();
        let (mut state, stone) = main_phase_with_mind_stone(actor);
        let man = put(&mut state, opponent, "Absorbing Man", Zone::Battlefield);
        let metamorph = put(&mut state, actor, "Phyrexian Metamorph", Zone::Hand);
        pool(&mut state, actor, &[ManaColor::U], 3);
        cast(&mut state, metamorph, &[]);
        settle_choosing(&mut state, man);
        assert!(engine::object_has_type(
            &state,
            metamorph,
            CardType::Artifact
        ));
        die(&mut state, man);
        pass_until(&mut state, |s| s.active_player == opponent);
        let sources = precombat_main_choices(&mut state, actor, stone);
        assert_eq!(sources, [metamorph], "{actor:?}");
        let elves = put(&mut state, opponent, "Llanowar Elves", Zone::Battlefield);
        let aegis = put(&mut state, actor, "Assimilation Aegis", Zone::Hand);
        pool(&mut state, actor, &[ManaColor::U, ManaColor::W], 1);
        cast(&mut state, aegis, &[]);
        settle_choosing(&mut state, elves);
        pool(&mut state, actor, &[ManaColor::W; 2], 0);
        activate(&mut state, aegis, 0, &[Target::Object(metamorph)]);
        settled(&mut state);
        assert!(saves_an_order(&state));
        let is_plain = |state: &GameState| {
            assert_eq!(state.objects.get(metamorph).card_def, id("Llanowar Elves"));
            let artifact = engine::object_has_type(state, metamorph, CardType::Artifact);
            assert!(!artifact, "{actor:?}");
        };
        is_plain(&state);
        let mut save = serde_json::to_value(&state).unwrap();
        let eternal = save["eternal_v1"].as_object_mut().unwrap();
        assert!(eternal.remove("copy_order").is_some());
        assert!(loads(&save), "{actor:?}");
        is_plain(&serde_json::from_value(save).unwrap());
    }
}

// ---- Copies of Absorbing Man once he has changed ------------------------------------

/// `actor`'s Assimilation Aegis exiles the opponent's `exiled` and makes `host`
/// that card.
fn aegis_covers(
    state: &mut GameState,
    actor: PlayerId,
    host: ObjectId,
    exiled: ObjectId,
) -> ObjectId {
    let aegis = put(state, actor, "Assimilation Aegis", Zone::Hand);
    pool(state, actor, &[ManaColor::U, ManaColor::W], 1);
    cast(state, aegis, &[]);
    settle_choosing(state, exiled);
    assert_eq!(zone(state, exiled), Zone::Exile);
    pool(state, actor, &[ManaColor::W; 2], 0);
    activate(state, aegis, 0, &[Target::Object(host)]);
    settled(state);
    assert_eq!(
        state.objects.get(host).card_def,
        state.objects.get(exiled).card_def
    );
    aegis
}

/// Reanimate returns `player`'s Phyrexian Metamorph as a copy of `model`.
fn metamorph_copies(state: &mut GameState, player: PlayerId, model: ObjectId) -> ObjectId {
    let metamorph = put(state, player, "Phyrexian Metamorph", Zone::Graveyard);
    let reanimate = put(state, player, "Reanimate", Zone::Hand);
    pool(state, player, &[ManaColor::B], 0);
    cast(state, reanimate, &[Target::Object(metamorph)]);
    settle_choosing(state, model);
    assert_eq!(zone(state, metamorph), Zone::Battlefield);
    assert_eq!(
        state.objects.get(metamorph).card_def,
        state.objects.get(model).card_def
    );
    metamorph
}

/// The game goes on, and so does its save.
fn goes_on(state: &mut GameState) {
    next(state);
    *state = reload(state);
    next(state);
}

/// `object` is on the battlefield as Absorbing Man himself, or as a copy of him.
fn is_absorbing_man(state: &GameState, object: ObjectId) {
    assert_eq!(zone(state, object), Zone::Battlefield);
    assert_eq!(state.objects.get(object).card_def, id("Absorbing Man"));
    assert_eq!(engine::effective_name(state, object), "Absorbing Man");
}

/// Absorbing Man is a Golem, prototyped or not. An Assimilation Aegis hides that and
/// makes him a full Golem, which a returned Metamorph copies. The save loads, also
/// when he is his own Golem again, and when he is himself.
#[test]
fn cube_copies_load_accepts_a_copy_of_the_same_card_over_absorbing_mans_copy() {
    for actor in [P0, P1] {
        for prototyped in [true, false] {
            let (mut state, man) = man_as_golem(actor, prototyped);
            let exiled = golem(&mut state, actor.opponent(), false);
            let aegis = aegis_covers(&mut state, actor, man, exiled);
            let metamorph = metamorph_copies(&mut state, actor, man);
            let is_full = |state: &GameState| {
                is_golem(state, metamorph, "Boulderbranch Golem", (6, 5), false);
            };
            goes_on(&mut state);
            is_full(&state);
            die(&mut state, aegis);
            live_and_reloaded(state, actor, |state| {
                goes_on(state);
                is_golem(state, man, "Absorbing Man", (4, 4), prototyped);
                is_full(state);
                pass_until(state, |s| s.active_player == actor);
                goes_on(state);
                is_absorbing_man(state, man);
                is_full(state);
            });
        }
    }
}

/// The opponent's returned Metamorph copies Absorbing Man. In his next turn he copies
/// that one, so he shows his own card with the exceptions of his copy. Then a second
/// Metamorph copies him like that, and he is himself again. The save loads each time.
#[test]
fn cube_copies_load_accepts_a_copied_absorbing_man_who_copied_another_one() {
    for actor in [P0, P1] {
        let opponent = actor.opponent();
        let (mut state, stone) = main_phase_with_mind_stone(actor);
        let man = put(&mut state, actor, "Absorbing Man", Zone::Battlefield);
        let opponents_main = |state: &mut GameState| {
            pass_until(state, |s| {
                s.active_player == opponent && s.step == Step::Main1 && s.stack.is_empty()
            });
        };
        opponents_main(&mut state);
        let first = metamorph_copies(&mut state, opponent, man);
        is_absorbing_man(&state, first);
        assert_eq!(precombat_main_choices(&mut state, actor, first), [man]);
        assert!(engine::object_has_type(&state, man, CardType::Artifact));
        goes_on(&mut state);
        is_absorbing_man(&state, first);

        die(&mut state, first);
        opponents_main(&mut state);
        let second = metamorph_copies(&mut state, opponent, man);
        live_and_reloaded(state, actor, |state| {
            goes_on(state);
            assert!(engine::object_has_type(state, man, CardType::Artifact));
            is_absorbing_man(state, second);
            pass_until(state, |s| s.active_player == actor);
            goes_on(state);
            assert!(!engine::object_has_type(state, man, CardType::Artifact));
            is_absorbing_man(state, man);
            is_absorbing_man(state, second);
            pass_until(state, |s| s.step == Step::Main1);
            settle_choosing(state, stone);
            is_the_stone(state, man);
            goes_on(state);
            is_absorbing_man(state, second);
        });
    }
}

/// Absorbing Man is a Mind Stone, and an Assimilation Aegis makes him Llanowar Elves.
/// A returned Metamorph copies the Elves. The save loads, also once the Aegis is gone
/// and his own copy has ended, in either order.
#[test]
fn cube_copies_load_accepts_a_copy_of_another_card_over_absorbing_mans_copy() {
    for actor in [P0, P1] {
        let opponent = actor.opponent();
        let (mut state, stone) = main_phase_with_mind_stone(actor);
        let man = put(&mut state, actor, "Absorbing Man", Zone::Battlefield);
        pass_until(&mut state, |s| s.active_player == opponent);
        assert_eq!(precombat_main_choices(&mut state, actor, stone), [man]);
        let elves = put(&mut state, opponent, "Llanowar Elves", Zone::Battlefield);
        let aegis = aegis_covers(&mut state, actor, man, elves);
        let metamorph = metamorph_copies(&mut state, actor, man);
        let goes_on_with_elves = |state: &mut GameState| {
            goes_on(state);
            let shown = state.objects.get(metamorph).card_def;
            assert_eq!(shown, id("Llanowar Elves"));
            assert_eq!(engine::effective_name(state, metamorph), "Llanowar Elves");
            assert_eq!(power_toughness(state, metamorph), (1, 1));
            let artifact = engine::object_has_type(state, metamorph, CardType::Artifact);
            assert!(artifact);
        };
        goes_on_with_elves(&mut state);
        for aegis_first in [true, false] {
            live_and_reloaded(state.clone(), actor, |state| {
                goes_on_with_elves(state);
                if aegis_first {
                    die(state, aegis);
                    goes_on_with_elves(state);
                    is_the_stone(state, man);
                }
                pass_until(state, |s| s.active_player == actor);
                goes_on_with_elves(state);
                if !aegis_first {
                    die(state, aegis);
                    goes_on_with_elves(state);
                }
                is_absorbing_man(state, man);
            });
        }
    }
}
