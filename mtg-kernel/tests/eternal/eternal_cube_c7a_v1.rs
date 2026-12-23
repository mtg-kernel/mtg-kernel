//! Vintage Cube wave C7a: native rules and public-session tests for the
//! partial promotions, deferred C6 cards, and Brain Freeze Storm fix.
#![cfg(feature = "eternal-fixtures")]
#![allow(dead_code)]

use crate::eternal_catalog_v1::{play_observed, Policy};
use mtg_kernel::card_def::{
    card_id_by_name, CardCapability, CardDef, CardType, Keywords, Subtype, Supertype, CARD_DEFS,
};
use mtg_kernel::engine::{self, Action, Decision, OptionalCostChoice};
use mtg_kernel::eternal_cube_c7a_v1::chorus_counters;
use mtg_kernel::ids::{ObjectId, PlayerId};
use mtg_kernel::limited_session_v1::{CustomCardCountV1, CustomDeckV1};
use mtg_kernel::mana::{ManaColor, Pip};
use mtg_kernel::planeswalker_v1::{change_loyalty, loyalty};
use mtg_kernel::policy_surface_v5::PolicySurfaceV5;
use mtg_kernel::rl::{observe_policy_v5, observe_v2};
use mtg_kernel::state::{GameObject, GameState, ObjectStateV4, Step, Target, Zone};
use mtg_kernel::surface_v2::HarnessSurfaceV2;
use serde_json::Value;

#[path = "eternal_cube_c7a_v1/fanatic_face_down.rs"]
mod fanatic_face_down;

const P0: PlayerId = PlayerId::P0;
const P1: PlayerId = PlayerId::P1;

const C7A_CARDS: [&str; 7] = [
    "Hullbreacher",
    "Gandalf, Goblins' Bane",
    "Headliner Scarlett",
    "Metamorphosis Fanatic",
    "Inti, Seneschal of the Sun",
    "Malcolm, Alluring Scoundrel",
    "Chandra, Torch of Defiance",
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
        0x4355_4245_0000 + 0x3761,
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

fn settle_with(state: &mut GameState, mut answer: impl FnMut(&GameState, Decision) -> Action) {
    while let Some(decision) = settle(state) {
        let action = answer(state, decision);
        act(state, action);
    }
}

fn settle_first(state: &mut GameState) {
    settle_with(state, |_, decision| first_answer(decision));
}

fn priority(state: &mut GameState) -> (Vec<ObjectId>, Vec<(ObjectId, u8)>, Vec<ObjectId>) {
    match next(state) {
        Decision::CastSpellOrPass {
            castable_spells,
            activatable_abilities,
            land_drops,
            ..
        } => (castable_spells, activatable_abilities, land_drops),
        other => panic!("expected priority, got {other:?}"),
    }
}

fn castable(state: &mut GameState, spell: ObjectId) -> bool {
    priority(state).0.contains(&spell)
}

fn activatable(state: &mut GameState, source: ObjectId, index: u8) -> bool {
    priority(state).1.contains(&(source, index))
}

fn playable_land(state: &mut GameState, land: ObjectId) -> bool {
    priority(state).2.contains(&land)
}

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

fn pass_until(state: &mut GameState, stop: impl Fn(&GameState) -> bool) {
    run_until(state, stop, |_, _| None);
}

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

fn mana(state: &GameState, player: PlayerId, color: ManaColor) -> u8 {
    state.players[player.index()].mana_pool[color.pool_index()]
}

fn life(state: &GameState, player: PlayerId) -> i32 {
    state.players[player.index()].life
}

fn therapy_name_options(name: &str) -> (u16, u16) {
    let mut seen: Vec<&str> = Vec::new();
    let mut groups: Vec<(char, Vec<&str>)> = Vec::new();
    for def in CARD_DEFS.iter() {
        if def.is_token
            || def.is_land
            || !def.is_executable()
            || def.object_name.is_empty()
            || seen.contains(&def.object_name)
        {
            continue;
        }
        seen.push(def.object_name);
        let letter = def
            .object_name
            .chars()
            .next()
            .map_or(' ', |letter| letter.to_ascii_uppercase());
        match groups.iter_mut().find(|(group, _)| *group == letter) {
            Some((_, names)) => names.push(def.object_name),
            None => groups.push((letter, vec![def.object_name])),
        }
    }
    groups.sort_by_key(|(letter, _)| *letter);
    let group = groups
        .iter()
        .position(|(_, names)| names.contains(&name))
        .unwrap();
    let within = groups[group]
        .1
        .iter()
        .position(|&candidate| candidate == name)
        .unwrap();
    (group as u16, within as u16)
}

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
fn c7a_cards_are_full() {
    for name in C7A_CARDS {
        let card = def(name);
        assert_eq!(card.capability, CardCapability::Full, "{name}");
        assert!(card.is_executable(), "{name}");
        assert!(card.has_full_support(), "{name}");
    }
    let scarlett = def("Headliner Scarlett");
    assert!(scarlett.keywords.has(Keywords::HASTE));
    assert_eq!((scarlett.power, scarlett.toughness), (Some(3), Some(3)));
    assert_eq!(scarlett.supertypes, &[Supertype::Legendary]);

    let gandalf = def("Gandalf, Goblins' Bane");
    assert_eq!((gandalf.power, gandalf.toughness), (Some(2), Some(3)));
    assert!(gandalf.subtypes.contains(&Subtype::Wizard));
    let adventure = gandalf
        .adventure
        .as_ref()
        .expect("Gandalf has Flameshape adventure");
    assert_eq!(adventure.name, "Flameshape");
    assert_eq!(adventure.cost.generic, 1);
    assert_eq!(adventure.cost.pips, &[Pip::Colored(ManaColor::R)]);
    assert_eq!(adventure.types, &[CardType::Sorcery]);

    let inti = def("Inti, Seneschal of the Sun");
    assert_eq!((inti.power, inti.toughness), (Some(2), Some(2)));
    assert_eq!(inti.cost.generic, 1);
    assert_eq!(inti.cost.pips, &[Pip::Colored(ManaColor::R)]);

    let malcolm = def("Malcolm, Alluring Scoundrel");
    assert!(malcolm.keywords.has(Keywords::FLASH));
    assert!(malcolm.keywords.has(Keywords::FLYING));
    assert_eq!((malcolm.power, malcolm.toughness), (Some(2), Some(1)));

    let chandra = def("Chandra, Torch of Defiance");
    assert_eq!(chandra.types, &[CardType::Planeswalker]);
    assert_eq!(chandra.subtypes, &[Subtype::Chandra]);
    assert_eq!(chandra.starting_loyalty, Some(4));
    assert_eq!(chandra.cost.generic, 2);
    assert_eq!(chandra.cost.pips, &[Pip::Colored(ManaColor::R); 2]);
    assert_eq!(chandra.activated_abilities.len(), 4);
}

// ---- Brain Freeze graveyard Storm fix (#710) -----------------------------------

#[test]
fn brain_freeze_flashback_via_snapcaster_resolves_storm_copies_for_self_and_opponent() {
    for target_player in [P1, P0] {
        let mut state = game(&["Island"; 24]);
        let freeze = put(&mut state, P0, "Brain Freeze", Zone::Graveyard);
        let petal = put(&mut state, P0, "Lotus Petal", Zone::Hand);
        cast(&mut state, petal, &[]);
        settled(&mut state);

        let snap = put(&mut state, P0, "Snapcaster Mage", Zone::Hand);
        pool(&mut state, P0, &[ManaColor::U], 1);
        cast(&mut state, snap, &[]);
        assert!(matches!(
            settle(&mut state),
            Some(Decision::ChooseTargets { .. })
        ));
        act(&mut state, Action::ChooseTarget(Target::Object(freeze)));
        settled(&mut state);
        assert_eq!(state.players[0].spells_cast_this_turn, 2);

        // Flash back Brain Freeze via Snapcaster Mage's granted Flashback.
        // Storm count is 2 (Lotus Petal + Snapcaster Mage) -> 3 total resolutions = 9 milled.
        pool(&mut state, P0, &[ManaColor::U], 1);
        cast(&mut state, freeze, &[Target::Player(target_player)]);
        let saved = serde_json::to_vec(&state).unwrap();
        let mut restored: GameState = serde_json::from_slice(&saved).unwrap();
        let milled_before = state.players[target_player.index()].graveyard.len();
        for branch in [&mut state, &mut restored] {
            settle_with(branch, |_, decision| match decision {
                Decision::ChooseTargets { .. } => {
                    Action::ChooseTarget(Target::Player(target_player))
                }
                other => first_answer(other),
            });
            assert_eq!(zone(branch, freeze), Zone::Exile);
            assert_eq!(
                branch.players[target_player.index()].graveyard.len(),
                milled_before + 9
            );
        }
        assert_eq!(state.state_hash(), restored.state_hash());
    }
}

#[test]
fn brain_freeze_escape_via_underworld_breach_and_yawgmoths_will_resolve_storm_copies() {
    // 1. Escape via Underworld Breach (GraveyardEscape).
    let mut state = game(&["Island"; 20]);
    put(&mut state, P0, "Underworld Breach", Zone::Battlefield);
    let freeze = put(&mut state, P0, "Brain Freeze", Zone::Graveyard);
    for _ in 0..3 {
        put(&mut state, P0, "Plains", Zone::Graveyard);
    }
    let petal = put(&mut state, P0, "Lotus Petal", Zone::Hand);
    cast(&mut state, petal, &[]);
    settled(&mut state);

    pool(&mut state, P0, &[ManaColor::U], 1);
    assert!(castable(&mut state, freeze));
    act(&mut state, Action::CastSpell(freeze));
    settle_with(&mut state, |_, decision| match decision {
        Decision::ChooseTargets { .. } => Action::ChooseTarget(Target::Player(P1)),
        other => first_answer(other),
    });
    assert_eq!(zone(&state, freeze), Zone::Graveyard);
    assert_eq!(
        state.players[1].graveyard.len(),
        6,
        "original + 1 Storm copy"
    );

    // 2. GraveyardPermissionV1 via Yawgmoth's Will.
    let mut will_state = game(&["Island"; 20]);
    let freeze2 = put(&mut will_state, P0, "Brain Freeze", Zone::Graveyard);
    let will = put(&mut will_state, P0, "Yawgmoth's Will", Zone::Hand);
    pool(&mut will_state, P0, &[ManaColor::B], 2);
    cast(&mut will_state, will, &[]);
    settled(&mut will_state);
    pool(&mut will_state, P0, &[ManaColor::U], 1);
    cast(&mut will_state, freeze2, &[Target::Player(P1)]);
    settle_with(&mut will_state, |_, decision| match decision {
        Decision::ChooseTargets { .. } => Action::ChooseTarget(Target::Player(P1)),
        other => first_answer(other),
    });
    assert_eq!(
        will_state.players[1].graveyard.len(),
        6,
        "original + 1 Storm copy from Yawgmoth's Will"
    );
}

/// #945: Remand or Reprieve returns Brain Freeze to hand while its first Storm
/// trigger waits, and Brain Freeze is cast again. The returned card is a new
/// object (CR 400.7), so the second cast is its own cast with its own Storm
/// trigger. The first trigger still copies the first cast from its
/// last-known information with the count frozen when it triggered
/// (CR 702.40a, 707.10).
#[test]
fn brain_freeze_recast_after_remand_or_reprieve_keeps_its_first_storm_trigger() {
    for (bounce, colors) in [
        ("Remand", [ManaColor::U, ManaColor::U, ManaColor::U]),
        ("Reprieve", [ManaColor::U, ManaColor::U, ManaColor::W]),
    ] {
        let mut state = game(&["Island"; 40]);
        let petal = put(&mut state, P0, "Lotus Petal", Zone::Hand);
        cast(&mut state, petal, &[]);
        settled(&mut state);

        let freeze = put(&mut state, P0, "Brain Freeze", Zone::Hand);
        let counter = put(&mut state, P0, bounce, Zone::Hand);
        pool(&mut state, P0, &colors, 3);
        cast(&mut state, freeze, &[Target::Player(P1)]);
        // Brain Freeze sits under its Storm trigger (one copy: Lotus Petal).
        assert!(castable(&mut state, counter), "{bounce}");
        act(&mut state, Action::CastSpell(counter));
        choose_target(&mut state, Target::Object(freeze));
        pass_until(&mut state, |state| zone(state, counter) == Zone::Graveyard);
        assert_eq!(zone(&state, freeze), Zone::Hand, "{bounce}");
        assert_eq!(
            state.stack.len(),
            1,
            "{bounce}: the first Storm trigger waits"
        );
        assert_eq!(state.players[0].spells_cast_this_turn, 3, "{bounce}");

        // The second cast counts Lotus Petal, the first Brain Freeze and the
        // bounce spell: three copies.
        let own_before = state.players[0].library.len();
        let other_before = state.players[1].library.len();
        cast(&mut state, freeze, &[Target::Player(P0)]);
        assert!(
            matches!(
                next(&mut state),
                Decision::CastSpellOrPass { player: P0, .. }
            ),
            "{bounce}"
        );
        assert_eq!(state.players[0].spells_cast_this_turn, 4, "{bounce}");
        assert_eq!(
            state.stack.len(),
            3,
            "{bounce}: the first trigger, the second cast and its trigger"
        );
        let two_triggers = serde_json::to_vec(&state).unwrap();
        for (from, into, replace_contract) in [(2, 0, false), (2, 0, true), (0, 2, true)] {
            let mut substituted: GameState = serde_json::from_slice(&two_triggers).unwrap();
            let effect = substituted.stack[from].inline_effect.clone();
            let Some(mtg_kernel::effect::EffectOp::CreateStormCopies { binding }) = &effect else {
                panic!("both Storm triggers have bound copy effects");
            };
            let other_contract = Some(binding.source_contract);
            assert_ne!(
                substituted.stack[into].v4.source_contract, other_contract,
                "the recast is a distinct incarnation"
            );
            substituted.stack[into].inline_effect = effect;
            if replace_contract {
                substituted.stack[into].v4.source_contract = other_contract;
            }
            let before = substituted.state_hash();
            let priority = (
                substituted.priority_player,
                substituted.engine.priority_passes,
                substituted.engine.priority_round,
            );
            assert!(engine::step(&mut substituted, Action::Pass)
                .unwrap_err()
                .contains("Storm trigger changed its exact producing cast binding"));
            assert_eq!(substituted.state_hash(), before);
            assert_eq!(
                engine::advance_until_decision(&mut substituted),
                Decision::Halted {
                    mechanic: engine::UnsupportedMechanic::InvalidEffectContinuation,
                    source: freeze,
                },
            );
            assert_eq!(
                (
                    substituted.priority_player,
                    substituted.engine.priority_passes,
                    substituted.engine.priority_round,
                ),
                priority,
            );
        }

        let recast_id = state
            .stack
            .iter()
            .find(|item| {
                item.source == freeze && item.kind == mtg_kernel::state::StackItemKind::Spell
            })
            .unwrap()
            .v4
            .stack_item_id;
        pass_until(&mut state, |state| {
            zone(state, freeze) == Zone::Graveyard && state.stack.len() == 1
        });
        assert_eq!(state.players[0].library.len(), own_before - 12, "{bounce}");
        assert_eq!(state.players[1].library.len(), other_before, "{bounce}");

        let saved = serde_json::to_vec(&state).unwrap();
        let mut restored: GameState = serde_json::from_slice(&saved).unwrap();
        let mut forged: GameState = serde_json::from_slice(&saved).unwrap();
        let Some(mtg_kernel::effect::EffectOp::CreateStormCopies { binding }) =
            forged.stack[0].inline_effect.as_mut()
        else {
            panic!("first Storm trigger has no bound copy effect");
        };
        binding.producing_stack_item = recast_id;
        for _ in 0..4 {
            match engine::advance_until_decision(&mut forged) {
                Decision::CastSpellOrPass { .. } => act(&mut forged, Action::Pass),
                Decision::Halted {
                    mechanic: engine::UnsupportedMechanic::InvalidEffectContinuation,
                    ..
                } => break,
                other => panic!("forged producer reached {other:?}"),
            }
        }
        assert!(matches!(
            engine::advance_until_decision(&mut forged),
            Decision::Halted { .. }
        ));
        assert_eq!(forged.players[1].library.len(), other_before, "{bounce}");

        for branch in [&mut state, &mut restored] {
            settle_first(branch);
            assert!(branch.stack.is_empty(), "{bounce}");
            assert_eq!(branch.players[0].library.len(), own_before - 12, "{bounce}");
            assert_eq!(
                branch.players[1].library.len(),
                other_before - 3,
                "{bounce}"
            );
        }
        assert_eq!(state.state_hash(), restored.state_hash(), "{bounce}");
    }
}

// ---- Hullbreacher audited Eternal draw leaves ----------------------------------

#[test]
fn hullbreacher_competes_with_jace_on_audited_eternal_draw_leaves() {
    // Ice half of Fire // Ice (P1aOpV1::IceV1) on empty library with Jace + Hullbreacher.
    let mut state = game(&[]);
    let jace = put(&mut state, P0, "Jace, Wielder of Mysteries", Zone::Hand);
    mtg_kernel::event::propose_and_commit(
        &mut state,
        mtg_kernel::event::ProposedEvent::zone_change(jace, Zone::Battlefield),
    );
    assert_eq!(loyalty(&state, jace), Some(4));
    put(&mut state, P1, "Hullbreacher", Zone::Battlefield);
    let target = put(&mut state, P1, "Plains", Zone::Battlefield);
    let fire_ice = put(&mut state, P0, "Fire // Ice", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::U], 1);
    cast_mode(&mut state, fire_ice, 1, &[Target::Object(target)]);
    let choice = settle(&mut state).expect("Ice draw must offer Jace vs Hullbreacher");
    assert!(matches!(
        choice,
        Decision::ChooseEffectTargets {
            player: P0,
            can_finish: true,
            ref legal_targets,
            ..
        } if legal_targets == &[Target::Object(jace)]
    ));

    // Choosing Jace wins the game; declining lets Hullbreacher create a Treasure.
    let mut jace_branch = state.clone();
    act(
        &mut jace_branch,
        Action::ChooseEffectTarget(Target::Object(jace)),
    );
    assert!(matches!(
        next(&mut jace_branch),
        Decision::GameOver { winner: Some(P0) }
    ));

    let mut hull_branch = state;
    act(&mut hull_branch, Action::FinishEffectSelection);
    settled(&mut hull_branch);
    assert_eq!(named(&hull_branch, P1, "Treasure Token").len(), 1);
}

// ---- Headliner Scarlett & Gandalf concealed exile privacy ----------------------

#[test]
fn headliner_scarlett_haste_etb_cant_block_and_upkeep_concealed_exile() {
    let mut state = game(&[
        "Mountain",
        "Lightning Bolt",
        "Plains",
        "Plains",
        "Plains",
        "Plains",
        "Plains",
        "Plains",
    ]);
    let blocker = put(&mut state, P1, "Wall of Blossoms", Zone::Battlefield);
    let scarlett = put(&mut state, P0, "Headliner Scarlett", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::R], 3);
    cast(&mut state, scarlett, &[]);
    assert!(matches!(
        settle(&mut state),
        Some(Decision::ChooseTargets { .. })
    ));
    act(&mut state, Action::ChooseTarget(Target::Player(P1)));
    settled(&mut state);
    assert!(keyword(&state, scarlett, Keywords::HASTE));

    // Newly entered creature controlled by P1 also cannot block this turn.
    let late_blocker = put(&mut state, P1, "Llanowar Elves", Zone::Battlefield);
    let blockers = legal_blockers(&mut state, scarlett);
    assert!(!blockers.contains(&blocker));
    assert!(!blockers.contains(&late_blocker));

    // Next turn, P0's upkeep exiles top of library (Mountain) face down; P0 can play it.
    let top_land = state.players[0].library[0];
    assert_eq!(
        CARD_DEFS[state.objects.get(top_land).card_def as usize].name,
        "Mountain"
    );
    pass_until(&mut state, |s| {
        s.active_player == P0 && s.step == Step::Main1
    });
    assert_eq!(zone(&state, top_land), Zone::Exile);
    assert!(state.objects.get(top_land).v4.face_down_v1.is_some());
    assert!(playable_land(&mut state, top_land));
    act(&mut state, Action::PlayLand(top_land));
    settled(&mut state);
    assert_eq!(zone(&state, top_land), Zone::Battlefield);
    assert!(state.objects.get(top_land).v4.face_down_v1.is_none());

    // Blocking restriction ended on the new turn.
    let blockers_next = legal_blockers(&mut state, scarlett);
    assert!(blockers_next.contains(&blocker));

    // Following P0 upkeep exiles Lightning Bolt (after drawing 1 card in Draw step? Check top!).
    let next_upkeep_card = put(&mut state, P0, "Lightning Bolt", Zone::Library);
    pass_until(&mut state, |s| {
        s.active_player == P0 && s.step == Step::Main1
    });
    assert_eq!(zone(&state, next_upkeep_card), Zone::Exile);
    pool(&mut state, P0, &[ManaColor::R], 0);
    assert!(castable(&mut state, next_upkeep_card));
    // Leave it uncast until next turn: permission expires at end of turn.
    pass_until(&mut state, |s| {
        s.active_player == P1 && s.step == Step::Main1
    });
    pass_until(&mut state, |s| {
        s.active_player == P0 && s.step == Step::Main1
    });
    pool(&mut state, P0, &[ManaColor::R], 0);
    assert!(!castable(&mut state, next_upkeep_card));
}

#[test]
fn scarlett_cleanup_keeps_the_grant_through_discard_and_preserves_policy_knowledge() {
    let mut state = plains();
    put(&mut state, P0, "Headliner Scarlett", Zone::Battlefield);
    let land = put(&mut state, P0, "Mountain", Zone::Library);
    pass_until(&mut state, |s| {
        s.active_player == P1 && s.step == Step::Main1
    });
    pass_until(&mut state, |s| {
        s.active_player == P0 && s.step == Step::Main1
    });
    assert_eq!(zone(&state, land), Zone::Exile);
    let surface = PolicySurfaceV5::new();
    let observe =
        |s: &GameState, viewer| observe_policy_v5(s, &surface, viewer, 0, 0, 0, 1).unwrap();
    assert_eq!(
        observe(&state, P0)
            .projection
            .surface
            .exile_play_permissions
            .len(),
        1
    );
    while state.players[0].hand.len() < 8 {
        put(&mut state, P0, "Plains", Zone::Hand);
    }
    pass_until(&mut state, |s| s.engine.pending_discard.is_some());
    let Decision::Discard {
        player: P0,
        count: 1,
        choices,
    } = next(&mut state)
    else {
        panic!("expected a single cleanup discard");
    };
    assert_eq!(state.step, Step::Cleanup);
    assert_eq!(state.engine.exile_play_permissions.len(), 1);
    assert_eq!(state.engine.exile_play_permissions[0].object, land);
    for viewer in [P0, P1] {
        let view = observe(&state, viewer);
        assert!(view.projection.surface.exile_play_permissions.is_empty());
        assert_eq!(view.known_face_down_cards.len(), usize::from(viewer == P0));
    }
    // A grant that will still be usable after cleanup remains visible.
    let mut lasting = state.clone();
    lasting.engine.exile_play_permissions[0].expiry =
        engine::PlayPermissionExpiry::UntilHoldersNextTurn {
            holder_turn_started: false,
        };
    assert_eq!(
        observe(&lasting, P0)
            .projection
            .surface
            .exile_play_permissions
            .len(),
        1
    );
    act(&mut state, Action::Discard(vec![choices[0]]));
    pass_until(&mut state, |s| {
        s.active_player == P1 && s.step == Step::Main1
    });
    assert!(state.engine.exile_play_permissions.is_empty());
    assert_eq!(observe(&state, P0).known_face_down_cards.len(), 1);
}

#[test]
fn concealed_exile_play_permissions_hide_land_vs_spell_from_opponent_in_v2_and_v5() {
    // Verify BOTH Headliner Scarlett and Gandalf's Flameshape produce
    // bit-identical opponent ObservationV2 and ObservationV5 when exiling a
    // land (Mountain) versus a spell (Lightning Bolt) face down.
    let run_scarlett = |top_card: &str| {
        let mut state = game(&["Plains"; 10]);
        put(&mut state, P0, "Headliner Scarlett", Zone::Battlefield);
        let card = put(&mut state, P0, top_card, Zone::Library);
        // Advance through P1's turn into P0's next Main1 so Scarlett's upkeep
        // trigger exiles `card` face down and its EndOfTurn permission is live.
        pass_until(&mut state, |s| {
            s.active_player == P1 && s.step == Step::Main1
        });
        pass_until(&mut state, |s| {
            s.active_player == P0 && s.step == Step::Main1 && s.priority_player == P0
        });
        assert_eq!(zone(&state, card), Zone::Exile);
        (state, card)
    };
    let (land_state, land_card) = run_scarlett("Mountain");
    let (spell_state, spell_card) = run_scarlett("Lightning Bolt");

    let surface_v2 = HarnessSurfaceV2::new();
    let surface_v5 = PolicySurfaceV5::new();

    // Holder knows exact identity.
    let owner_land = observe_v2(&land_state, &surface_v2, P0, 0).unwrap();
    let owner_spell = observe_v2(&spell_state, &surface_v2, P0, 0).unwrap();
    assert_eq!(owner_land.known_face_down_cards.len(), 1);
    assert_eq!(
        owner_land.known_face_down_cards[0].card_db_id,
        id("Mountain")
    );
    assert_eq!(owner_spell.known_face_down_cards.len(), 1);
    assert_eq!(
        owner_spell.known_face_down_cards[0].card_db_id,
        id("Lightning Bolt")
    );
    assert_eq!(land_card, spell_card);

    // Opponent cannot distinguish land vs spell in ObservationV2 OR ObservationV5.
    let opp_land_v2 = observe_v2(&land_state, &surface_v2, P1, 0).unwrap();
    let opp_spell_v2 = observe_v2(&spell_state, &surface_v2, P1, 0).unwrap();
    assert!(opp_land_v2.known_face_down_cards.is_empty());
    assert!(opp_spell_v2.known_face_down_cards.is_empty());
    assert_eq!(
        opp_land_v2.visible_projection_hash,
        opp_spell_v2.visible_projection_hash
    );
    assert_eq!(
        serde_json::to_string(&opp_land_v2).unwrap(),
        serde_json::to_string(&opp_spell_v2).unwrap()
    );

    let opp_land_v5 = observe_policy_v5(&land_state, &surface_v5, P1, 0, 0, 0, 1).unwrap();
    let opp_spell_v5 = observe_policy_v5(&spell_state, &surface_v5, P1, 0, 0, 0, 1).unwrap();
    assert_eq!(
        opp_land_v5.visible_projection_hash,
        opp_spell_v5.visible_projection_hash
    );
    assert_eq!(
        serde_json::to_string(&opp_land_v5).unwrap(),
        serde_json::to_string(&opp_spell_v5).unwrap()
    );

    // Repeat the same indistinguishability check for Gandalf's Flameshape (2 cards).
    let run_flameshape = |top_two: [&str; 2]| {
        let mut state = game(&["Plains"; 10]);
        put(&mut state, P0, top_two[1], Zone::Library);
        put(&mut state, P0, top_two[0], Zone::Library);
        let gandalf = put(&mut state, P0, "Gandalf, Goblins' Bane", Zone::Hand);
        pool(&mut state, P0, &[ManaColor::R], 1);
        cast_mode(&mut state, gandalf, 1, &[]);
        settled(&mut state);
        state
    };
    let flame_lands = run_flameshape(["Mountain", "Island"]);
    let flame_spells = run_flameshape(["Lightning Bolt", "Opt"]);

    let f_opp_land_v2 = observe_v2(&flame_lands, &surface_v2, P1, 0).unwrap();
    let f_opp_spell_v2 = observe_v2(&flame_spells, &surface_v2, P1, 0).unwrap();
    assert!(f_opp_land_v2.known_face_down_cards.is_empty());
    assert_eq!(
        f_opp_land_v2.visible_projection_hash,
        f_opp_spell_v2.visible_projection_hash
    );
    assert_eq!(
        serde_json::to_string(&f_opp_land_v2).unwrap(),
        serde_json::to_string(&f_opp_spell_v2).unwrap()
    );

    let f_opp_land_v5 = observe_policy_v5(&flame_lands, &surface_v5, P1, 0, 0, 0, 1).unwrap();
    let f_opp_spell_v5 = observe_policy_v5(&flame_spells, &surface_v5, P1, 0, 0, 0, 1).unwrap();
    assert_eq!(
        f_opp_land_v5.visible_projection_hash,
        f_opp_spell_v5.visible_projection_hash
    );
    assert_eq!(
        serde_json::to_string(&f_opp_land_v5).unwrap(),
        serde_json::to_string(&f_opp_spell_v5).unwrap()
    );
}

#[test]
fn gandalf_flameshape_wizard_gated_unbounded_play_and_front_face_trigger() {
    let mut state = game(&["Plains"; 10]);
    let bolt = put(&mut state, P0, "Lightning Bolt", Zone::Library);
    let mountain = put(&mut state, P0, "Mountain", Zone::Library);
    let gandalf = put(&mut state, P0, "Gandalf, Goblins' Bane", Zone::Hand);

    // Cast Flameshape ({1}{R} Sorcery Adventure).
    pool(&mut state, P0, &[ManaColor::R], 1);
    cast_mode(&mut state, gandalf, 1, &[]);
    settled(&mut state);
    assert_eq!(zone(&state, gandalf), Zone::Exile);
    assert!(state.objects.get(gandalf).v4.on_adventure);
    assert_eq!(zone(&state, mountain), Zone::Exile);
    assert_eq!(zone(&state, bolt), Zone::Exile);

    // Without a Wizard, neither exiled card may be played.
    pool(&mut state, P0, &[ManaColor::R], 0);
    assert!(!playable_land(&mut state, mountain));
    assert!(!castable(&mut state, bolt));

    // Across turns the permission does NOT expire.
    pass_until(&mut state, |s| {
        s.active_player == P1 && s.step == Step::Main1
    });
    pass_until(&mut state, |s| {
        s.active_player == P0 && s.step == Step::Main1
    });
    pool(&mut state, P0, &[ManaColor::R], 0);
    assert!(!playable_land(&mut state, mountain));
    assert!(!castable(&mut state, bolt));

    // Cast Gandalf (a Wizard!) from adventure exile -> both exiled cards unlock.
    pool(&mut state, P0, &[ManaColor::R], 2);
    cast(&mut state, gandalf, &[]);
    settled(&mut state);
    assert_eq!(zone(&state, gandalf), Zone::Battlefield);
    assert!(playable_land(&mut state, mountain));
    act(&mut state, Action::PlayLand(mountain));
    settled(&mut state);
    assert_eq!(zone(&state, mountain), Zone::Battlefield);

    // Cast the exiled Lightning Bolt -> triggers Gandalf's front-face ability (+1/+1 EOT and 1 damage to P1).
    pool(&mut state, P0, &[ManaColor::R], 0);
    assert!(castable(&mut state, bolt));
    let life_before = life(&state, P1);
    cast(&mut state, bolt, &[Target::Player(P1)]);
    settled(&mut state);
    assert_eq!(power_toughness(&state, gandalf), (3, 4));
    assert_eq!(
        life(&state, P1),
        life_before - 4,
        "3 from Bolt + 1 from Gandalf"
    );

    // Casting a creature spell does NOT trigger Gandalf.
    let elves = put(&mut state, P0, "Llanowar Elves", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::G], 0);
    cast(&mut state, elves, &[]);
    settled(&mut state);
    assert_eq!(power_toughness(&state, gandalf), (3, 4));
    assert_eq!(life(&state, P1), life_before - 4);
}

// ---- Metamorphosis Fanatic -----------------------------------------------------

#[test]
fn metamorphosis_fanatic_entry_time_lifelink_counter_and_metamorph_copy_self() {
    // 1. Entry-time lifelink counter is present immediately as the returned
    //    creature enters so its ETB damage (Orcish Bowmasters) gains life.
    let mut state = plains();
    let bowmasters = put(&mut state, P0, "Orcish Bowmasters", Zone::Graveyard);
    let fanatic = put(&mut state, P0, "Metamorphosis Fanatic", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::B, ManaColor::B], 4);
    cast(&mut state, fanatic, &[]);
    settle_with(&mut state, |_, decision| match decision {
        Decision::ChooseTargets { legal_targets, .. }
            if legal_targets.contains(&Target::Player(P1)) =>
        {
            Action::ChooseTarget(Target::Player(P1))
        }
        Decision::ChooseTargets { legal_targets, .. }
            if legal_targets.contains(&Target::Object(bowmasters)) =>
        {
            Action::ChooseTarget(Target::Object(bowmasters))
        }
        other => first_answer(other),
    });
    assert_eq!(zone(&state, bowmasters), Zone::Battlefield);
    assert_eq!(
        state.objects.get(bowmasters).v4.lifelink_keyword_counters,
        1
    );
    assert!(keyword(&state, bowmasters, Keywords::LIFELINK));
    assert_eq!(life(&state, P0), 21, "Bowmasters ETB damage gained 1 life");
    assert_eq!(life(&state, P1), 19);

    // 2. Returning Phyrexian Metamorph and copying Fanatic itself triggers a
    //    second Fanatic ETB that returns a third creature with a lifelink counter.
    let mut chain = plains();
    let metamorph = put(&mut chain, P0, "Phyrexian Metamorph", Zone::Graveyard);
    let wall = put(&mut chain, P0, "Wall of Blossoms", Zone::Graveyard);
    let fanatic2 = put(&mut chain, P0, "Metamorphosis Fanatic", Zone::Hand);
    pool(&mut chain, P0, &[ManaColor::B, ManaColor::B], 4);
    cast(&mut chain, fanatic2, &[]);
    assert!(matches!(
        settle(&mut chain),
        Some(Decision::ChooseTargets { .. })
    ));
    act(&mut chain, Action::ChooseTarget(Target::Object(metamorph)));
    let copy_choice = settle(&mut chain).expect("Metamorph offers copy choice");
    assert!(matches!(
        copy_choice,
        Decision::ChooseEffectTargets {
            player: P0,
            min_targets: 0,
            max_targets: 1,
            ref legal_targets,
            ..
        } if legal_targets.contains(&Target::Object(fanatic2))
    ));
    act(
        &mut chain,
        Action::ChooseEffectTarget(Target::Object(fanatic2)),
    );
    assert!(matches!(
        settle(&mut chain),
        Some(Decision::ChooseTargets { .. })
    ));
    act(&mut chain, Action::ChooseTarget(Target::Object(wall)));
    settled(&mut chain);
    assert_eq!(zone(&chain, metamorph), Zone::Battlefield);
    assert_eq!(
        chain.objects.get(metamorph).card_def,
        id("Metamorphosis Fanatic")
    );
    assert!(engine::object_has_type(
        &chain,
        metamorph,
        CardType::Artifact
    ));
    assert_eq!(chain.objects.get(metamorph).v4.lifelink_keyword_counters, 1);
    assert_eq!(zone(&chain, wall), Zone::Battlefield);
    assert_eq!(chain.objects.get(wall).v4.lifelink_keyword_counters, 1);
    assert!(keyword(&chain, wall, Keywords::LIFELINK));

    // 3. Returning Phyrexian Metamorph and declining to copy -> enters as 0/0 and dies.
    let mut declined = plains();
    let metamorph2 = put(&mut declined, P0, "Phyrexian Metamorph", Zone::Graveyard);
    let fanatic3 = put(&mut declined, P0, "Metamorphosis Fanatic", Zone::Hand);
    pool(&mut declined, P0, &[ManaColor::B, ManaColor::B], 4);
    cast(&mut declined, fanatic3, &[]);
    assert!(matches!(
        settle(&mut declined),
        Some(Decision::ChooseTargets { .. })
    ));
    act(
        &mut declined,
        Action::ChooseTarget(Target::Object(metamorph2)),
    );
    assert!(matches!(
        settle(&mut declined),
        Some(Decision::ChooseEffectTargets {
            can_finish: true,
            ..
        })
    ));
    act(&mut declined, Action::FinishEffectSelection);
    settled(&mut declined);
    assert_eq!(zone(&declined, metamorph2), Zone::Graveyard);
}

// ---- Inti, Seneschal of the Sun + multi-card discard batching ------------------

#[test]
fn inti_attack_reflexive_trigger_and_batched_discard_impulse_draw() {
    // 1. Attack trigger: optional discard triggers BOTH reflexive +1/+1 & trample
    //    on target attacking creature AND Inti's own impulse draw.
    let mut state = game(&["Mountain"; 12]);
    let inti = put(
        &mut state,
        P0,
        "Inti, Seneschal of the Sun",
        Zone::Battlefield,
    );
    let mate = put(&mut state, P0, "Llanowar Elves", Zone::Battlefield);
    let discard_card = put(&mut state, P0, "Plains", Zone::Hand);

    pass_until(&mut state, |s| s.step == Step::DeclareAttackers);
    act(&mut state, Action::DeclareAttackers(vec![inti, mate]));
    let choice = settle(&mut state).expect("Inti attack offers optional discard");
    assert!(matches!(
        choice,
        Decision::ChooseEffectTargets {
            player: P0,
            min_targets: 0,
            max_targets: 1,
            can_finish: true,
            ..
        }
    ));
    act(
        &mut state,
        Action::ChooseEffectTarget(Target::Object(discard_card)),
    );
    // Order triggers (impulse draw + reflexive pump) and target `mate`.
    settle_with(&mut state, |_, decision| match decision {
        Decision::ChooseTargets { legal_targets, .. }
            if legal_targets.contains(&Target::Object(mate)) =>
        {
            Action::ChooseTarget(Target::Object(mate))
        }
        other => first_answer(other),
    });
    assert_eq!(zone(&state, discard_card), Zone::Graveyard);
    assert_eq!(state.objects.get(mate).counters.plus1_plus1, 1);
    assert!(keyword(&state, mate, Keywords::TRAMPLE));
    assert_eq!(
        state.exile.len(),
        1,
        "one impulse exile from discarding 1 card"
    );

    // 2. Multi-card discard batching: Faithless Looting (discard 2), Breakthrough
    //    (X=0 discard whole hand, X=1 keep 1 discard 2), Cabal Therapy (2 copies),
    //    Lion's Eye Diamond (discard whole hand), and ordinary cleanup (discard 2)
    //    MUST each trigger Inti EXACTLY ONCE!
    // (a) Faithless Looting (discard 2).
    let mut looting_state = game(&["Mountain"; 12]);
    put(
        &mut looting_state,
        P0,
        "Inti, Seneschal of the Sun",
        Zone::Battlefield,
    );
    let looting = put(&mut looting_state, P0, "Faithless Looting", Zone::Hand);
    pool(&mut looting_state, P0, &[ManaColor::R], 0);
    cast(&mut looting_state, looting, &[]);
    settle_first(&mut looting_state);
    assert_eq!(
        looting_state.exile.len(),
        1,
        "Faithless Looting discarding 2 triggers Inti once"
    );

    // (b) Breakthrough X=0 discarding 3 cards.
    let mut bt0 = game(&["Mountain"; 12]);
    put(
        &mut bt0,
        P0,
        "Inti, Seneschal of the Sun",
        Zone::Battlefield,
    );
    let bt = put(&mut bt0, P0, "Breakthrough", Zone::Hand);
    pool(&mut bt0, P0, &[ManaColor::U], 0);
    cast(&mut bt0, bt, &[]);
    settle_first(&mut bt0);
    assert_eq!(
        bt0.exile.len(),
        1,
        "Breakthrough X=0 discarding 4 drawn cards triggers Inti once"
    );

    // (c) Breakthrough X=1 keeping 1, discarding 3 cards.
    let mut bt1 = game(&["Mountain"; 12]);
    put(
        &mut bt1,
        P0,
        "Inti, Seneschal of the Sun",
        Zone::Battlefield,
    );
    let bt_x1 = put(&mut bt1, P0, "Breakthrough", Zone::Hand);
    pool(&mut bt1, P0, &[ManaColor::U], 1);
    cast(&mut bt1, bt_x1, &[]);
    settle_with(&mut bt1, |_, decision| match decision {
        Decision::ChooseEffectOption { option_count, .. } => {
            Action::ChooseEffectOption(option_count - 1)
        }
        other => first_answer(other),
    });
    assert_eq!(
        bt1.exile.len(),
        1,
        "Breakthrough X=1 discarding 3 cards triggers Inti once"
    );

    // (d) Cabal Therapy hitting 2 copies in P0's hand.
    let mut therapy = game(&["Mountain"; 12]);
    put(
        &mut therapy,
        P0,
        "Inti, Seneschal of the Sun",
        Zone::Battlefield,
    );
    put(&mut therapy, P0, "Opt", Zone::Hand);
    put(&mut therapy, P0, "Opt", Zone::Hand);
    let cabal = put(&mut therapy, P0, "Cabal Therapy", Zone::Hand);
    pool(&mut therapy, P0, &[ManaColor::B], 0);
    cast(&mut therapy, cabal, &[Target::Player(P0)]);
    let (group, within) = therapy_name_options("Opt");
    let mut answers = vec![within, group];
    settle_with(&mut therapy, |_, decision| match decision {
        Decision::ChooseEffectOption { .. } => Action::ChooseEffectOption(answers.pop().unwrap()),
        other => first_answer(other),
    });
    assert_eq!(
        therapy.exile.len(),
        1,
        "Cabal Therapy discarding 2 copies triggers Inti once"
    );

    // (e) Lion's Eye Diamond discarding 3 cards in hand.
    let mut led_state = game(&["Mountain"; 12]);
    put(
        &mut led_state,
        P0,
        "Inti, Seneschal of the Sun",
        Zone::Battlefield,
    );
    put(&mut led_state, P0, "Plains", Zone::Hand);
    put(&mut led_state, P0, "Plains", Zone::Hand);
    put(&mut led_state, P0, "Plains", Zone::Hand);
    let led = put(&mut led_state, P0, "Lion's Eye Diamond", Zone::Battlefield);
    next(&mut led_state);
    act(
        &mut led_state,
        Action::ActivateManaAbilityChoice(led, ManaColor::R),
    );
    settled(&mut led_state);
    assert_eq!(
        led_state.exile.len(),
        1,
        "Lion's Eye Diamond discarding 3 cards triggers Inti once"
    );

    // (f) Ordinary cleanup step discarding 2 cards (9 -> 7).
    let mut cleanup = game(&["Mountain"; 12]);
    put(
        &mut cleanup,
        P0,
        "Inti, Seneschal of the Sun",
        Zone::Battlefield,
    );
    for _ in 0..9 {
        put(&mut cleanup, P0, "Plains", Zone::Hand);
    }
    pass_until(&mut cleanup, |s| {
        s.active_player == P1 && s.step == Step::Main1
    });
    assert_eq!(
        cleanup.exile.len(),
        1,
        "cleanup step discarding 2 cards triggers Inti once"
    );

    // 3. Impulse draw duration: exiled during cleanup (after P0's end step) stays
    //    playable through P1's turn and P0's next Main1, then expires at P0's next end step!
    let exiled_land = cleanup.exile[0];
    pass_until(&mut cleanup, |s| {
        s.active_player == P0 && s.step == Step::Main1
    });
    assert!(playable_land(&mut cleanup, exiled_land));
    pass_until(&mut cleanup, |s| {
        s.active_player == P1 && s.step == Step::Main1
    });
    pass_until(&mut cleanup, |s| {
        s.active_player == P0 && s.step == Step::Main1
    });
    assert!(!playable_land(&mut cleanup, exiled_land));
}

// After each discard Inti gives both players a chance to cast instants.
// Spending two cards and drawing three with Recall forces another cleanup.
fn prepare_inti_cleanup(state: &mut GameState) -> (ObjectId, ObjectId) {
    let inti = put(state, P0, "Inti, Seneschal of the Sun", Zone::Hand);
    pool(state, P0, &[ManaColor::R], 1);
    cast(state, inti, &[]);
    settled(state);
    let recall = put(state, P0, "Ancestral Recall", Zone::Hand);
    while state.players[0].hand.len() < 8 {
        put(state, P0, "Plains", Zone::Hand);
    }
    (inti, recall)
}

fn discard_for_inti(
    state: &mut GameState,
    inti: ObjectId,
    before_expiry: impl FnOnce(&GameState),
) -> ObjectId {
    let turn = state.turn;
    assert_eq!(state.players[0].hand.len(), 8);
    pass_until(state, |s| {
        s.engine.pending_discard.is_some() || s.active_player == P1
    });
    let Decision::Discard {
        player: P0,
        count: 1,
        choices,
    } = next(state)
    else {
        panic!("expected one cleanup discard");
    };
    assert_eq!((state.turn, state.step), (turn, Step::Cleanup));
    before_expiry(state);
    let land = choices
        .into_iter()
        .find(|&card| state.objects.get(card).card_def == id("Plains"))
        .unwrap();
    act(state, Action::Discard(vec![land]));
    priority(state);
    assert_eq!((state.turn, state.step), (turn, Step::Cleanup));
    assert_eq!((state.active_player, state.priority_player), (P0, P0));
    assert_eq!(state.stack.len(), 1);
    assert_eq!(state.stack[0].source, inti);
    land
}

fn cast_blaze(state: &mut GameState, blaze: ObjectId, creature: ObjectId) {
    let target = state.objects.get(creature).controller;
    pool(state, target.opponent(), &[ManaColor::R, ManaColor::R], 0);
    cast(
        state,
        blaze,
        &[Target::Player(target), Target::Object(creature)],
    );
}

fn check_blaze_damage(state: &mut GameState, blaze: ObjectId, creature: ObjectId, amount: u32) {
    let target = state.objects.get(creature).controller;
    let before = life(state, target);
    cast_blaze(state, blaze, creature);
    settled(state);
    assert_eq!(before - life(state, target), amount as i32);
    assert_eq!(state.objects.get(creature).damage, amount);
}

#[test]
fn searing_blaze_sees_a_fetch_in_response_without_spending_a_land_play() {
    let mut state = plains();
    let passage = put(&mut state, P0, "Fabled Passage", Zone::Battlefield);
    let angler = put(&mut state, P1, "Gurmag Angler", Zone::Battlefield);
    let blaze = put(&mut state, P0, "Searing Blaze", Zone::Hand);
    let first = put(&mut state, P0, "Island", Zone::Hand);
    let second = put(&mut state, P0, "Mountain", Zone::Hand);
    let basic = state.players[0].library[0];
    cast_blaze(&mut state, blaze, angler);
    activate(&mut state, passage, 0, &[]);
    assert!(matches!(
        settle(&mut state),
        Some(Decision::ChooseEffectTargets {
            can_finish: true,
            ..
        })
    ));
    assert_eq!(zone(&state, passage), Zone::Graveyard);

    let mut miss = state.clone();
    act(&mut miss, Action::FinishEffectSelection);
    settled(&mut miss);
    assert_eq!(zone(&miss, basic), Zone::Library);
    assert_eq!((life(&miss, P1), miss.objects.get(angler).damage), (19, 1));

    choose_target(&mut state, Target::Object(basic));
    settled(&mut state);
    assert_eq!(zone(&state, basic), Zone::Battlefield);
    assert_eq!(
        (life(&state, P1), state.objects.get(angler).damage),
        (17, 3)
    );
    assert_eq!(state.players[0].lands_played_this_turn, 0);
    assert!(playable_land(&mut state, first));
    act(&mut state, Action::PlayLand(first));
    assert_eq!(state.players[0].lands_played_this_turn, 1);
    assert!(!playable_land(&mut state, second));
}

#[test]
fn wildfire_counts_for_the_recipient_even_after_the_land_leaves_but_only_this_turn() {
    let mut state = plains();
    let island = put(&mut state, P1, "Island", Zone::Battlefield);
    let basic = state.players[1].library[0];
    let own = put(&mut state, P0, "Gurmag Angler", Zone::Battlefield);
    let other = put(&mut state, P1, "Gurmag Angler", Zone::Battlefield);
    let mine = put(&mut state, P0, "Searing Blaze", Zone::Hand);
    let theirs = put(&mut state, P1, "Searing Blaze", Zone::Hand);
    // P0 casts both spells. Only P1 receives a land, then declines
    // the second search. No land remains on either battlefield.
    for (land, search) in [(island, true), (basic, false)] {
        let wildfire = put(&mut state, P0, "Cleansing Wildfire", Zone::Hand);
        pool(&mut state, P0, &[ManaColor::R], 1);
        cast(&mut state, wildfire, &[Target::Object(land)]);
        assert!(matches!(
            settle(&mut state),
            Some(Decision::ChooseEffectBoolean { player: P1, .. })
        ));
        act(&mut state, Action::ChooseEffectBoolean(search));
        if search {
            choose_target(&mut state, Target::Object(basic));
        }
        settled(&mut state);
        assert_eq!(zone(&state, land), Zone::Graveyard);
        if search {
            assert_eq!(zone(&state, basic), Zone::Battlefield);
        }
    }
    assert!(state.players.iter().all(|p| p.lands_played_this_turn == 0));
    check_blaze_damage(&mut state.clone(), mine, other, 1);
    let mut restored: GameState =
        serde_json::from_slice(&serde_json::to_vec(&state).unwrap()).unwrap();
    assert_eq!(state.state_hash(), restored.state_hash());
    act(&mut restored, Action::Pass);
    check_blaze_damage(&mut restored, theirs, own, 3);

    pass_until(&mut state, |s| {
        s.active_player == P1 && s.step == Step::Main1
    });
    check_blaze_damage(&mut state, theirs, own, 1);
}

/// `owner` plays the land side of the modal card `name` for 3 life. `caster`
/// casts Cleansing Wildfire at it, on the same turn or on their next one, and
/// the spell resolves up to the question about the search. Returns the game,
/// the land and the spell.
fn issue1826_wildfire(
    owner: PlayerId,
    caster: PlayerId,
    name: &str,
) -> (GameState, ObjectId, ObjectId) {
    let mut state = plains();
    state.active_player = owner;
    state.priority_player = owner;
    let land = put(&mut state, owner, name, Zone::Hand);
    assert!(playable_land(&mut state, land), "{name}");
    act(&mut state, Action::PlayLand(land));
    assert!(matches!(
        next(&mut state),
        Decision::ChooseEffectOption { source, option_count: 2, .. } if source == land
    ));
    act(&mut state, Action::ChooseEffectOption(1));
    assert_eq!(life(&state, owner), 17, "{name}");
    pass_until(&mut state, |s| {
        s.active_player == caster && s.step == Step::Main1
    });
    assert_eq!(state.objects.get(land).v4.face_index, 1, "{name}");
    assert!(engine::object_has_type(&state, land, CardType::Land));

    let wildfire = put(&mut state, caster, "Cleansing Wildfire", Zone::Hand);
    pool(&mut state, caster, &[ManaColor::R], 1);
    cast(&mut state, wildfire, &[Target::Object(land)]);
    match settle(&mut state) {
        Some(Decision::ChooseEffectBoolean { player, .. }) => assert_eq!(player, owner, "{name}"),
        other => panic!("{name}: expected the search question, got {other:?}"),
    }
    assert_eq!(zone(&state, land), Zone::Graveyard, "{name}");
    (state, land, wildfire)
}

/// Saves `state` as JSON and loads it. The loaded game must ask what the live
/// one asks.
fn issue1826_reloaded(state: &mut GameState) -> GameState {
    let mut restored: GameState =
        serde_json::from_slice(&serde_json::to_vec(state).unwrap()).unwrap();
    assert_eq!(next(&mut restored), next(state));
    assert_eq!(restored.state_hash(), state.state_hash());
    restored
}

/// Cleansing Wildfire destroys a modal card that was played as its land, and
/// the land's controller may search. Both seats own and cast, with and
/// without the search, live and reloaded at each question.
#[test]
fn issue1826_cleansing_wildfire_destroys_the_land_side_of_a_modal_card() {
    for name in ["Boggart Trawler", "Bridgeworks Battle"] {
        assert!(!def(name).has_type(CardType::Land), "{name}");
        for (owner, caster) in [(P0, P0), (P0, P1), (P1, P0), (P1, P1)] {
            let context = format!("{name}, {owner:?} owns, {caster:?} casts");
            let (mut asked, land, wildfire) = issue1826_wildfire(owner, caster, name);
            let restored = issue1826_reloaded(&mut asked);
            for search in [true, false] {
                for mut game in [asked.clone(), restored.clone()] {
                    let hand = game.players[caster.index()].hand.len();
                    let basic = game.players[owner.index()].library[0];
                    act(&mut game, Action::ChooseEffectBoolean(search));
                    let mut games = vec![game];
                    if search {
                        let copy = issue1826_reloaded(&mut games[0]);
                        games.push(copy);
                    }
                    for mut game in games {
                        if search {
                            choose_target(&mut game, Target::Object(basic));
                        }
                        settled(&mut game);
                        assert_eq!(zone(&game, land), Zone::Graveyard, "{context}");
                        assert_eq!(zone(&game, wildfire), Zone::Graveyard, "{context}");
                        let found = named(&game, owner, "Plains");
                        if search {
                            assert_eq!(found, vec![basic], "{context}");
                            assert!(game.objects.get(basic).tapped, "{context}");
                        } else {
                            assert!(found.is_empty(), "{context}");
                        }
                        assert!(
                            named(&game, owner.opponent(), "Plains").is_empty(),
                            "{context}"
                        );
                        // The caster draws a card either way.
                        assert_eq!(
                            game.players[caster.index()].hand.len(),
                            hand + 1,
                            "{context}"
                        );
                    }
                }
            }
        }
    }
}

#[test]
fn landfall_uses_the_entering_controller_and_survives_the_other_players_land_play() {
    use mtg_kernel::event::{propose_and_commit, ProposedEvent};

    let mut state = plains();
    let island = put(&mut state, P0, "Island", Zone::Graveyard);
    let mountain = put(&mut state, P0, "Mountain", Zone::Hand);
    let own = put(&mut state, P0, "Gurmag Angler", Zone::Battlefield);
    let other = put(&mut state, P1, "Gurmag Angler", Zone::Battlefield);
    let mine = put(&mut state, P0, "Searing Blaze", Zone::Hand);
    let theirs = put(&mut state, P1, "Searing Blaze", Zone::Hand);
    propose_and_commit(
        &mut state,
        ProposedEvent::zone_change_to_battlefield_under_controller(island, P1),
    );
    assert_eq!(state.objects.get(island).controller, P1);
    check_blaze_damage(&mut state.clone(), mine, other, 1);
    act(&mut state, Action::PlayLand(mountain));
    check_blaze_damage(&mut state.clone(), mine, other, 3);
    act(&mut state, Action::Pass);
    check_blaze_damage(&mut state, theirs, own, 3);
}

#[test]
fn a_played_land_counts_for_searing_blaze_through_repeat_cleanup() {
    let mut state = plains();
    let mountain = put(&mut state, P0, "Mountain", Zone::Hand);
    act(&mut state, Action::PlayLand(mountain));
    // An ordinary play still fits the original save format.
    let saved = serde_json::to_value(&state).unwrap();
    assert!(saved.get("land_entries_this_turn_v1").is_none());
    let mut state: GameState = serde_json::from_value(saved).unwrap();
    let angler = put(&mut state, P1, "Gurmag Angler", Zone::Battlefield);
    let first = put(&mut state, P0, "Searing Blaze", Zone::Hand);
    let second = put(&mut state, P0, "Searing Blaze", Zone::Hand);
    let (inti, recall) = prepare_inti_cleanup(&mut state);
    check_blaze_damage(&mut state.clone(), first, angler, 3);
    discard_for_inti(&mut state, inti, |s| {
        assert_eq!(s.players[0].lands_played_this_turn, 1)
    });
    check_blaze_damage(&mut state, first, angler, 3);
    pool(&mut state, P0, &[ManaColor::U], 0);
    cast(&mut state, recall, &[Target::Player(P0)]);
    settled(&mut state);
    discard_for_inti(&mut state, inti, |s| {
        assert_eq!(s.objects.get(angler).damage, 3)
    });
    assert_eq!(state.objects.get(angler).damage, 0);
    check_blaze_damage(&mut state, second, angler, 3);
    assert_eq!(life(&state, P1), 14);
}

fn give_bolt_flashback(state: &mut GameState, mage: ObjectId, bolt: ObjectId) {
    pool(state, P0, &[ManaColor::U], 1);
    cast(state, mage, &[]);
    assert!(matches!(
        settle(state),
        Some(Decision::ChooseTargets { .. })
    ));
    choose_target(state, Target::Object(bolt));
    settled(state);
}

// Snapcaster, Jace and Yawgmoth's Will all exile the cast Bolt.
// Cast on a branch so the original card stays in the graveyard for cleanup.
fn check_graveyard_bolt(state: &GameState, bolt: ObjectId, gaze: ObjectId, granted: bool) {
    let mut probe = state.clone();
    pool(&mut probe, P0, &[ManaColor::R, ManaColor::U], 1);
    let spells = priority(&mut probe).0;
    assert!(spells.contains(&gaze), "printed flashback");
    assert_eq!(spells.contains(&bolt), granted, "temporary permission");
    if granted {
        cast(&mut probe, bolt, &[Target::Player(P1)]);
        settled(&mut probe);
        assert_eq!(zone(&probe, bolt), Zone::Exile);
        assert_eq!(life(&probe, P1), 17);
    }
}

#[test]
fn snapcaster_flashback_expires_before_each_cleanup_priority() {
    let mut state = plains();
    let bolt = put(&mut state, P0, "Lightning Bolt", Zone::Graveyard);
    let gaze = put(&mut state, P0, "Otherworldly Gaze", Zone::Graveyard);
    let first = put(&mut state, P0, "Snapcaster Mage", Zone::Hand);
    let second = put(&mut state, P0, "Snapcaster Mage", Zone::Hand);
    give_bolt_flashback(&mut state, first, bolt);
    let (inti, recall) = prepare_inti_cleanup(&mut state);

    for repeat in [false, true] {
        check_graveyard_bolt(&state, bolt, gaze, true);
        discard_for_inti(&mut state, inti, |s| {
            assert_eq!(
                s.eternal_v1.as_ref().unwrap().lurrus.flashback_grants.len(),
                1
            );
        });
        check_graveyard_bolt(&state, bolt, gaze, false);
        if !repeat {
            give_bolt_flashback(&mut state, second, bolt);
            pool(&mut state, P0, &[ManaColor::U], 0);
            cast(&mut state, recall, &[Target::Player(P0)]);
            settled(&mut state);
        }
    }
}

#[test]
fn jaces_graveyard_permission_expires_before_cleanup_priority() {
    let mut state = plains();
    let jace = put(&mut state, P0, "Jace, Vryn's Prodigy", Zone::Battlefield);
    let bolt = put(&mut state, P0, "Lightning Bolt", Zone::Graveyard);
    let gaze = put(&mut state, P0, "Otherworldly Gaze", Zone::Graveyard);
    for _ in 0..2 {
        put(&mut state, P0, "Plains", Zone::Graveyard);
    }
    // Jace draws and discards the fifth card, then returns transformed.
    activate(&mut state, jace, 0, &[]);
    settle_first(&mut state);
    assert_eq!(loyalty(&state, jace), Some(5));
    activate(&mut state, jace, 2, &[Target::Object(bolt)]);
    settled(&mut state);
    assert_eq!(loyalty(&state, jace), Some(2));
    let (inti, _) = prepare_inti_cleanup(&mut state);
    check_graveyard_bolt(&state, bolt, gaze, true);
    discard_for_inti(&mut state, inti, |s| {
        let grants = &s.eternal_v1.as_ref().unwrap().c8a.jace_graveyard_casts;
        assert_eq!(grants.len(), 1);
        assert_eq!(grants[0].card.object, bolt);
    });
    assert_eq!(zone(&state, bolt), Zone::Graveyard);
    check_graveyard_bolt(&state, bolt, gaze, false);
}

#[test]
fn yawgmoths_will_exiles_the_discard_but_not_the_response_to_inti() {
    let mut state = plains();
    let bolt = put(&mut state, P0, "Lightning Bolt", Zone::Graveyard);
    let gaze = put(&mut state, P0, "Otherworldly Gaze", Zone::Graveyard);
    let will = put(&mut state, P0, "Yawgmoth's Will", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::B], 2);
    cast(&mut state, will, &[]);
    settled(&mut state);
    let (inti, recall) = prepare_inti_cleanup(&mut state);
    check_graveyard_bolt(&state, bolt, gaze, true);
    let discarded = discard_for_inti(&mut state, inti, |s| {
        assert_eq!(s.eternal_v1.as_ref().unwrap().e5a.wills.len(), 1);
    });
    assert_eq!(zone(&state, discarded), Zone::Exile);
    check_graveyard_bolt(&state, bolt, gaze, false);
    pool(&mut state, P0, &[ManaColor::U], 0);
    cast(&mut state, recall, &[Target::Player(P1)]);
    settled(&mut state);
    assert_eq!(zone(&state, recall), Zone::Graveyard);
}

#[test]
fn suplex_stops_exiling_the_survivor_when_its_damage_wears_off() {
    let mut state = plains();
    let angler = put(&mut state, P1, "Gurmag Angler", Zone::Battlefield);
    let suplex = put(&mut state, P0, "Suplex", Zone::Hand);
    let removal = put(&mut state, P0, "Go for the Throat", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::R], 1);
    cast(&mut state, suplex, &[Target::Object(angler)]);
    settled(&mut state);
    let (inti, _) = prepare_inti_cleanup(&mut state);
    assert_eq!(
        destroy_with_throat(&mut state.clone(), removal, angler),
        Zone::Exile
    );
    discard_for_inti(&mut state, inti, |s| {
        assert_eq!(s.objects.get(angler).damage, 3);
    });
    assert_eq!(state.objects.get(angler).damage, 0);
    assert_eq!(
        destroy_with_throat(&mut state, removal, angler),
        Zone::Graveyard
    );
}

fn destroy_with_throat(state: &mut GameState, removal: ObjectId, creature: ObjectId) -> Zone {
    pool(state, P0, &[ManaColor::B], 1);
    cast(state, removal, &[Target::Object(creature)]);
    settled(state);
    zone(state, creature)
}

fn shield_with_hollow(state: &mut GameState, hollow: ObjectId, creature: ObjectId) {
    pool(state, P0, &[ManaColor::G], 0);
    activate(state, hollow, 0, &[Target::Object(creature)]);
    settled(state);
    assert_eq!(state.eternal_v1.as_ref().unwrap().e7b.shields.len(), 1);
}

#[test]
fn yavimaya_hollows_unused_regeneration_shield_expires_before_cleanup_priority() {
    let mut state = plains();
    let hollow = put(&mut state, P0, "Yavimaya Hollow", Zone::Battlefield);
    let angler = put(&mut state, P0, "Gurmag Angler", Zone::Battlefield);
    let removal = put(&mut state, P0, "Go for the Throat", Zone::Hand);
    shield_with_hollow(&mut state, hollow, angler);
    let (inti, _) = prepare_inti_cleanup(&mut state);
    let mut before = state.clone();
    assert_eq!(
        destroy_with_throat(&mut before, removal, angler),
        Zone::Battlefield
    );
    assert!(before.objects.get(angler).tapped);
    discard_for_inti(&mut state, inti, |s| {
        assert_eq!(s.eternal_v1.as_ref().unwrap().e7b.shields.len(), 1);
    });
    assert_eq!(
        destroy_with_throat(&mut state, removal, angler),
        Zone::Graveyard
    );
}

#[test]
fn incinerate_allows_a_fresh_regeneration_shield_when_its_damage_wears_off() {
    let mut state = plains();
    let hollow = put(&mut state, P0, "Yavimaya Hollow", Zone::Battlefield);
    let angler = put(&mut state, P0, "Gurmag Angler", Zone::Battlefield);
    let burn = put(&mut state, P0, "Incinerate", Zone::Hand);
    let removal = put(&mut state, P0, "Go for the Throat", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::R], 1);
    cast(&mut state, burn, &[Target::Object(angler)]);
    settled(&mut state);
    let (inti, _) = prepare_inti_cleanup(&mut state);
    let mut before = state.clone();
    shield_with_hollow(&mut before, hollow, angler);
    assert_eq!(
        destroy_with_throat(&mut before, removal, angler),
        Zone::Graveyard
    );
    discard_for_inti(&mut state, inti, |s| {
        assert_eq!(s.objects.get(angler).damage, 3);
        assert_eq!(s.eternal_v1.as_ref().unwrap().p1a.no_regeneration.len(), 1);
    });
    assert_eq!(state.objects.get(angler).damage, 0);
    shield_with_hollow(&mut state, hollow, angler);
    assert_eq!(state.step, Step::Cleanup);
    assert_eq!(
        destroy_with_throat(&mut state, removal, angler),
        Zone::Battlefield
    );
    assert!(state.objects.get(angler).tapped);
}

#[test]
fn circle_of_protection_stops_preventing_seal_of_fire_damage_at_cleanup() {
    let mut state = plains();
    let circle = put(
        &mut state,
        P0,
        "Circle of Protection: Red",
        Zone::Battlefield,
    );
    let seal = put(&mut state, P0, "Seal of Fire", Zone::Battlefield);
    // Before Inti enters, the Seal is the only red source.
    pool(&mut state, P0, &[], 1);
    activate(&mut state, circle, 0, &[]);
    settled(&mut state);
    let (inti, _) = prepare_inti_cleanup(&mut state);
    let fire = |s: &mut GameState| {
        activate(s, seal, 0, &[Target::Player(P0)]);
        settled(s);
        assert_eq!(zone(s, seal), Zone::Graveyard);
        life(s, P0)
    };
    assert_eq!(fire(&mut state.clone()), 20);
    discard_for_inti(&mut state, inti, |s| {
        assert_eq!(s.eternal_v1.as_ref().unwrap().s1d.cop_shields.len(), 1);
    });
    assert_eq!(fire(&mut state), 18);
}

#[test]
fn ethereal_haze_stops_preventing_ballista_damage_at_cleanup() {
    let mut state = plains();
    let ballista = put(&mut state, P0, "Walking Ballista", Zone::Hand);
    pool(&mut state, P0, &[], 4);
    cast(&mut state, ballista, &[]);
    settle_with(&mut state, |_, decision| match decision {
        Decision::ChooseEffectOption { .. } => Action::ChooseEffectOption(2),
        other => first_answer(other),
    });
    let haze = put(&mut state, P0, "Ethereal Haze", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::W], 0);
    cast(&mut state, haze, &[]);
    settled(&mut state);
    let (inti, _) = prepare_inti_cleanup(&mut state);
    // Leave a counter on Ballista so the damage source is still a creature.
    let ping = |s: &mut GameState| {
        activate(s, ballista, 1, &[Target::Player(P1)]);
        settled(s);
        assert_eq!(zone(s, ballista), Zone::Battlefield);
        assert_eq!(s.objects.get(ballista).counters.plus1_plus1, 1);
        life(s, P1)
    };
    assert_eq!(ping(&mut state.clone()), 20);
    discard_for_inti(&mut state, inti, |s| {
        assert_eq!(s.eternal_v1.as_ref().unwrap().e6a.fogs.len(), 1);
    });
    assert_eq!(ping(&mut state), 19);
}

#[test]
fn emry_stops_offering_a_flash_artifact_in_the_graveyard_at_cleanup() {
    let mut state = plains();
    let emry = put(
        &mut state,
        P0,
        "Emry, Lurker of the Loch",
        Zone::Battlefield,
    );
    let grave = put(&mut state, P0, "Sewer-veillance Cam", Zone::Graveyard);
    let hand = put(&mut state, P0, "Sewer-veillance Cam", Zone::Hand);
    activate(&mut state, emry, 0, &[Target::Object(grave)]);
    settled(&mut state);
    let (inti, _) = prepare_inti_cleanup(&mut state);
    let check = |s: &mut GameState, granted: bool| {
        pool(s, P0, &[ManaColor::U], 0);
        let spells = priority(s).0;
        assert!(spells.contains(&hand));
        assert_eq!(spells.contains(&grave), granted);
    };
    pass_until(&mut state, |s| s.step == Step::End);
    check(&mut state, true);
    discard_for_inti(&mut state, inti, |s| {
        assert_eq!(s.eternal_v1.as_ref().unwrap().e7a.emry_permissions.len(), 1);
    });
    assert_eq!(zone(&state, grave), Zone::Graveyard);
    check(&mut state, false);
}

#[test]
fn shadowspear_stops_removing_hexproof_and_indestructible_at_cleanup() {
    let mut state = plains();
    let spear = put(&mut state, P0, "Shadowspear", Zone::Battlefield);
    let bogle = put(&mut state, P1, "Slippery Bogle", Zone::Battlefield);
    let bridge = put(&mut state, P1, "Razortide Bridge", Zone::Battlefield);
    let bolt = put(&mut state, P0, "Lightning Bolt", Zone::Hand);
    let disenchant = put(&mut state, P0, "Disenchant", Zone::Hand);
    let (inti, _) = prepare_inti_cleanup(&mut state);
    let strip = |s: &mut GameState| {
        pool(s, P0, &[], 1);
        activate(s, spear, 0, &[]);
        settled(s);
    };
    let check = |s: &GameState, stripped: bool| {
        let mut targets = s.clone();
        pool(&mut targets, P0, &[ManaColor::R], 0);
        cast(&mut targets, bolt, &[]);
        let Decision::ChooseTargets { legal_targets, .. } = next(&mut targets) else {
            panic!("expected Lightning Bolt targets");
        };
        assert!(legal_targets.contains(&Target::Object(inti)));
        assert_eq!(legal_targets.contains(&Target::Object(bogle)), stripped);

        let mut destroy = s.clone();
        pool(&mut destroy, P0, &[ManaColor::W], 1);
        cast(&mut destroy, disenchant, &[Target::Object(bridge)]);
        settled(&mut destroy);
        let expected = if stripped {
            Zone::Graveyard
        } else {
            Zone::Battlefield
        };
        assert_eq!(zone(&destroy, bridge), expected);
    };
    strip(&mut state);
    check(&state, true);
    discard_for_inti(&mut state, inti, |s| {
        assert!(!keyword(s, bogle, Keywords::HEXPROOF));
        assert!(!keyword(s, bridge, Keywords::INDESTRUCTIBLE));
    });
    check(&state, false);
    strip(&mut state);
    check(&state, true);
}

#[test]
fn rain_of_filth_expires_after_each_cleanup_discard() {
    let mut state = plains();
    let island = put(&mut state, P0, "Island", Zone::Battlefield);
    let first = put(&mut state, P0, "Rain of Filth", Zone::Hand);
    let second = put(&mut state, P0, "Rain of Filth", Zone::Hand);
    let index = u8::try_from(def("Island").activated_abilities.len()).unwrap();
    let rain = |s: &mut GameState, spell: ObjectId| {
        pool(s, P0, &[ManaColor::B], 0);
        cast(s, spell, &[]);
        settled(s);
    };
    rain(&mut state, first);
    let (inti, recall) = prepare_inti_cleanup(&mut state);
    for repeat in [false, true] {
        let mut probe = state.clone();
        activate(&mut probe, island, index, &[]);
        assert_eq!(zone(&probe, island), Zone::Graveyard);
        assert_eq!(mana(&probe, P0, ManaColor::B), 1);
        discard_for_inti(&mut state, inti, |s| {
            let e8a = &s.eternal_v1.as_ref().unwrap().e8a;
            assert_eq!(e8a.rain_lands.len(), 1);
            assert_eq!(e8a.rain_grant_timestamps.0.len(), 1);
        });
        let e8a = &state.eternal_v1.as_ref().unwrap().e8a;
        assert!(e8a.rain_lands.is_empty());
        assert!(e8a.rain_grant_timestamps.0.is_empty());
        assert!(!activatable(&mut state, island, index));
        if !repeat {
            rain(&mut state, second);
            pool(&mut state, P0, &[ManaColor::U], 0);
            cast(&mut state, recall, &[Target::Player(P0)]);
            settled(&mut state);
        }
    }
}

#[test]
fn wild_mongrels_color_expires_with_its_bonus_before_cleanup_priority() {
    let mut state = plains();
    let mongrel = put(&mut state, P0, "Wild Mongrel", Zone::Battlefield);
    put(&mut state, P0, "Plains", Zone::Hand);
    activate(&mut state, mongrel, 0, &[]);
    settle_with(&mut state, |_, decision| match decision {
        Decision::ChooseEffectOption { .. } => Action::ChooseEffectOption(1), // blue
        other => first_answer(other),
    });
    let blast = put(&mut state, P0, "Pyroblast", Zone::Hand);
    let (inti, _) = prepare_inti_cleanup(&mut state);
    let pyroblast = |s: &mut GameState| {
        pool(s, P0, &[ManaColor::R], 0);
        cast_mode(s, blast, 1, &[Target::Object(mongrel)]);
        settled(s);
        zone(s, mongrel)
    };
    assert_eq!(pyroblast(&mut state.clone()), Zone::Graveyard);
    discard_for_inti(&mut state, inti, |s| {
        assert_eq!(power_toughness(s, mongrel), (3, 3));
        assert_eq!(
            engine::object_color_mask(s, mongrel),
            mtg_kernel::card_def::mana_color_mask(ManaColor::U)
        );
    });
    assert_eq!(power_toughness(&state, mongrel), (2, 2));
    assert_eq!(pyroblast(&mut state), Zone::Battlefield);
}

fn turn_islands_into_forests(state: &mut GameState, charm: ObjectId) {
    pool(state, P0, &[ManaColor::U], 0);
    cast_mode(state, charm, 1, &[]);
    for option in [1, 4] {
        // Island, then Forest
        assert!(matches!(
            settle(state),
            Some(Decision::ChooseEffectOption { .. })
        ));
        act(state, Action::ChooseEffectOption(option));
    }
    settled(state);
}

#[test]
fn vision_charm_restores_island_mana_after_each_cleanup_discard() {
    let mut state = plains();
    let island = put(&mut state, P0, "Island", Zone::Battlefield);
    let first = put(&mut state, P0, "Vision Charm", Zone::Hand);
    let second = put(&mut state, P0, "Vision Charm", Zone::Hand);
    turn_islands_into_forests(&mut state, first);
    let (inti, recall) = prepare_inti_cleanup(&mut state);
    let tap = |s: &GameState| {
        let mut probe = s.clone();
        act(&mut probe, Action::ActivateManaAbility(island));
        (
            mana(&probe, P0, ManaColor::G),
            mana(&probe, P0, ManaColor::U),
        )
    };
    for repeat in [false, true] {
        assert_eq!(tap(&state), (1, 0));
        discard_for_inti(&mut state, inti, |s| {
            assert!(engine::has_effective_subtype(s, island, Subtype::Forest));
        });
        assert_eq!(tap(&state), (0, 1));
        if !repeat {
            turn_islands_into_forests(&mut state, second);
            pool(&mut state, P0, &[ManaColor::U], 0);
            cast(&mut state, recall, &[Target::Player(P0)]);
            settled(&mut state);
        }
    }
}

#[test]
fn vision_charm_ending_drops_utopia_sprawl_and_opens_priority_without_a_discard() {
    let mut state = plains();
    let island = put(&mut state, P0, "Island", Zone::Battlefield);
    let charm = put(&mut state, P0, "Vision Charm", Zone::Hand);
    turn_islands_into_forests(&mut state, charm);
    check_sprawl_on_temporary_forest(state, island);
}

fn island_with_compass_forest() -> (GameState, ObjectId) {
    let mut state = plains();
    let island = put(&mut state, P0, "Island", Zone::Battlefield);
    let compass = put(&mut state, P0, "Navigator's Compass", Zone::Battlefield);
    activate(&mut state, compass, 0, &[Target::Object(island)]);
    settle_with(&mut state, |_, decision| match decision {
        Decision::ChooseEffectOption { .. } => Action::ChooseEffectOption(4), // Forest
        other => first_answer(other),
    });
    (state, island)
}

#[test]
fn navigators_compass_loses_only_the_added_mana_ability_after_the_cleanup_discard() {
    let (mut state, island) = island_with_compass_forest();
    let (inti, _) = prepare_inti_cleanup(&mut state);
    let mut before = state.clone();
    act(
        &mut before,
        Action::ActivateManaAbilityChoice(island, ManaColor::G),
    );
    assert_eq!(mana(&before, P0, ManaColor::G), 1);
    discard_for_inti(&mut state, inti, |s| {
        assert!(engine::has_effective_subtype(s, island, Subtype::Island));
        assert!(engine::has_effective_subtype(s, island, Subtype::Forest));
    });
    assert!(!engine::has_effective_subtype(
        &state,
        island,
        Subtype::Forest
    ));
    // The single-choice action succeeds only when blue is the sole option.
    act(&mut state, Action::ActivateManaAbility(island));
    assert_eq!(mana(&state, P0, ManaColor::U), 1);
    assert_eq!(mana(&state, P0, ManaColor::G), 0);
}

#[test]
fn navigators_compass_ending_drops_utopia_sprawl_and_opens_priority_without_a_discard() {
    let (state, island) = island_with_compass_forest();
    check_sprawl_on_temporary_forest(state, island);
}

fn check_sprawl_on_temporary_forest(mut state: GameState, island: ObjectId) {
    assert!(engine::has_effective_subtype(
        &state,
        island,
        Subtype::Forest
    ));
    for _ in 0..7 {
        put(&mut state, P0, "Plains", Zone::Hand);
    }
    let mut bare = state.clone();
    let cleanup_or_next_turn = |s: &GameState| s.step == Step::Cleanup || s.active_player == P1;
    pass_until(&mut bare, cleanup_or_next_turn);
    assert_eq!(bare.active_player, P1);

    let sprawl = put(&mut state, P0, "Utopia Sprawl", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::G], 0);
    cast(&mut state, sprawl, &[Target::Object(island)]);
    settle_first(&mut state);
    assert!(state.objects.get(island).attachments.contains(&sprawl));
    assert_eq!(state.players[0].hand.len(), 7);
    pass_until(&mut state, cleanup_or_next_turn);
    assert_eq!((state.step, state.active_player), (Step::Cleanup, P0));
    priority(&mut state);
    assert!(state.stack.is_empty());
    assert!(engine::has_effective_subtype(
        &state,
        island,
        Subtype::Island
    ));
    assert!(!engine::has_effective_subtype(
        &state,
        island,
        Subtype::Forest
    ));
    assert_eq!(zone(&state, sprawl), Zone::Graveyard);
    assert!(!state.objects.get(island).attachments.contains(&sprawl));
    pass_until(&mut state, |s| s.active_player == P1);
}

fn chant_at_opponent(state: &mut GameState, chant: ObjectId) {
    pool(state, P0, &[ManaColor::W], 0);
    cast(state, chant, &[]);
    settle_with(state, |_, decision| match decision {
        Decision::ChooseTargets { .. } => Action::ChooseTarget(Target::Player(P1)),
        other => first_answer(other),
    });
}

fn check_cast_restriction_at_cleanup(mut state: GameState) {
    let bolt = put(&mut state, P1, "Lightning Bolt", Zone::Hand);
    let chant = put(&mut state, P0, "Orim's Chant", Zone::Hand);
    let (inti, recall) = prepare_inti_cleanup(&mut state);
    for repeat in [false, true] {
        let mut blocked = state.clone();
        act(&mut blocked, Action::Pass);
        assert_eq!(blocked.priority_player, P1);
        pool(&mut blocked, P1, &[ManaColor::R], 0);
        assert!(!castable(&mut blocked, bolt));

        discard_for_inti(&mut state, inti, |s| {
            assert_eq!(s.eternal_v1.as_ref().unwrap().e9a.cast_bans.len(), 1);
        });
        let mut response = state.clone();
        act(&mut response, Action::Pass);
        assert_eq!(response.priority_player, P1);
        pool(&mut response, P1, &[ManaColor::R], 0);
        cast(&mut response, bolt, &[Target::Player(P0)]);
        settled(&mut response);
        assert_eq!(life(&response, P0), 17);

        if !repeat {
            chant_at_opponent(&mut state, chant);
            pool(&mut state, P0, &[ManaColor::U], 0);
            cast(&mut state, recall, &[Target::Player(P0)]);
            settled(&mut state);
        }
    }
}

#[test]
fn orims_chant_expires_before_each_cleanup_priority() {
    let mut state = plains();
    let chant = put(&mut state, P0, "Orim's Chant", Zone::Hand);
    chant_at_opponent(&mut state, chant);
    check_cast_restriction_at_cleanup(state);
}

#[test]
fn xantid_swarm_allows_the_defending_player_to_cast_again_at_cleanup() {
    let mut state = plains();
    let swarm = put(&mut state, P0, "Xantid Swarm", Zone::Battlefield);
    pass_until(&mut state, |s| s.step == Step::DeclareAttackers);
    act(&mut state, Action::DeclareAttackers(vec![swarm]));
    pass_until(&mut state, |s| s.step == Step::Main2);
    check_cast_restriction_at_cleanup(state);
}

#[test]
fn abeyance_allows_instants_and_nonmana_abilities_again_at_cleanup() {
    let mut state = plains();
    let bolt = put(&mut state, P1, "Lightning Bolt", Zone::Hand);
    let seal = put(&mut state, P1, "Seal of Fire", Zone::Battlefield);
    let elves = put(&mut state, P1, "Llanowar Elves", Zone::Battlefield);
    let abeyance = put(&mut state, P0, "Abeyance", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::W], 1);
    cast(&mut state, abeyance, &[Target::Player(P1)]);
    settled(&mut state);
    let (inti, _) = prepare_inti_cleanup(&mut state);

    let response = |s: &GameState| {
        let mut probe = s.clone();
        act(&mut probe, Action::Pass);
        assert_eq!(probe.priority_player, P1);
        act(&mut probe, Action::ActivateManaAbility(elves));
        assert_eq!(probe.players[1].mana_pool[ManaColor::G.pool_index()], 1);
        pool(&mut probe, P1, &[ManaColor::R], 0);
        probe
    };
    let mut blocked = response(&state);
    assert!(!castable(&mut blocked, bolt));
    assert!(!activatable(&mut blocked, seal, 0));
    discard_for_inti(&mut state, inti, |s| {
        assert_eq!(s.eternal_v1.as_ref().unwrap().p3d.abeyances.len(), 1);
    });
    let mut instant = response(&state);
    cast(&mut instant, bolt, &[Target::Player(P0)]);
    settled(&mut instant);
    assert_eq!(life(&instant, P0), 17);
    let mut ability = response(&state);
    activate(&mut ability, seal, 0, &[Target::Player(P0)]);
    settled(&mut ability);
    assert_eq!(zone(&ability, seal), Zone::Graveyard);
    assert_eq!(life(&ability, P0), 18);
}

fn check_bolt_after_protection(
    state: &mut GameState,
    inti: ObjectId,
    bolt: ObjectId,
    elves: ObjectId,
    before_expiry: impl FnOnce(&GameState),
) {
    let check_bolt = |s: &GameState, can_target: bool| {
        let mut probe = s.clone();
        act(&mut probe, Action::Pass);
        assert_eq!(probe.priority_player, P1);
        pool(&mut probe, P1, &[ManaColor::R], 0);
        cast(&mut probe, bolt, &[]);
        let Decision::ChooseTargets { legal_targets, .. } = next(&mut probe) else {
            panic!("expected Lightning Bolt targets");
        };
        assert!(legal_targets.contains(&Target::Object(inti)));
        assert_eq!(legal_targets.contains(&Target::Object(elves)), can_target);
        if can_target {
            choose_target(&mut probe, Target::Object(elves));
            settled(&mut probe);
            assert_eq!(zone(&probe, elves), Zone::Graveyard);
        }
    };
    check_bolt(state, false);
    discard_for_inti(state, inti, before_expiry);
    check_bolt(state, true);
}

#[test]
fn devoted_caretaker_allows_spell_targets_again_at_cleanup() {
    let mut state = plains();
    let caretaker = put(&mut state, P0, "Devoted Caretaker", Zone::Battlefield);
    let elves = put(&mut state, P0, "Llanowar Elves", Zone::Battlefield);
    let bolt = put(&mut state, P1, "Lightning Bolt", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::W], 0);
    activate(&mut state, caretaker, 0, &[Target::Object(elves)]);
    settled(&mut state);
    let (inti, _) = prepare_inti_cleanup(&mut state);
    check_bolt_after_protection(&mut state, inti, bolt, elves, |s| {
        assert_eq!(s.eternal_v1.as_ref().unwrap().p2d.spell_protection.len(), 1);
    });
}

#[test]
fn sejiri_steppe_allows_red_targets_again_at_cleanup_in_both_save_formats() {
    let mut state = plains();
    let elves = put(&mut state, P0, "Llanowar Elves", Zone::Battlefield);
    let steppe = put(&mut state, P0, "Sejiri Steppe", Zone::Hand);
    let bolt = put(&mut state, P1, "Lightning Bolt", Zone::Hand);
    act(&mut state, Action::PlayLand(steppe));
    // The Elves are the only creature. Pick red from the five colors.
    settle_with(&mut state, |_, decision| match decision {
        Decision::ChooseEffectOption { .. } => Action::ChooseEffectOption(3),
        other => first_answer(other),
    });
    let (inti, _) = prepare_inti_cleanup(&mut state);
    for legacy in [false, true] {
        let mut branch = state.clone();
        if legacy {
            // Older saves stored the same grant without its timestamp.
            let e9a = &mut branch.eternal_v1.as_mut().unwrap().e9a;
            let grant = e9a.timed_protections.pop().unwrap();
            e9a.protections.push((grant.host, grant.color, grant.turn));
        }
        let saved = serde_json::to_vec(&branch).unwrap();
        let mut restored: GameState = serde_json::from_slice(&saved).unwrap();
        check_bolt_after_protection(&mut restored, inti, bolt, elves, |s| {
            let e9a = &s.eternal_v1.as_ref().unwrap().e9a;
            assert_eq!(e9a.protections.len() + e9a.timed_protections.len(), 1);
        });
    }
}

#[test]
fn apostles_blessing_expires_before_each_cleanup_priority_for_color_and_artifacts() {
    let mut state = plains();
    let elves = put(&mut state, P0, "Llanowar Elves", Zone::Battlefield);
    let bolt = put(&mut state, P1, "Lightning Bolt", Zone::Hand);
    let spellbomb = put(&mut state, P1, "Aether Spellbomb", Zone::Battlefield);
    let first = put(&mut state, P0, "Apostle's Blessing", Zone::Hand);
    let second = put(&mut state, P0, "Apostle's Blessing", Zone::Hand);
    let bless = |s: &mut GameState, spell: ObjectId, choice: u16| {
        pool(s, P0, &[ManaColor::W], 1);
        cast(s, spell, &[Target::Object(elves)]);
        assert!(matches!(
            settle(s),
            Some(Decision::ChooseEffectOption {
                option_count: 6,
                ..
            })
        ));
        act(s, Action::ChooseEffectOption(choice));
        settled(s);
    };
    bless(&mut state, first, 4); // Red.
    let (inti, recall) = prepare_inti_cleanup(&mut state);
    let check_targets = |s: &GameState, blocked: Option<ObjectId>| {
        for (source, destination) in [(bolt, Zone::Graveyard), (spellbomb, Zone::Hand)] {
            let mut probe = s.clone();
            act(&mut probe, Action::Pass);
            assert_eq!(probe.priority_player, P1);
            if source == bolt {
                pool(&mut probe, P1, &[ManaColor::R], 0);
                cast(&mut probe, bolt, &[]);
            } else {
                pool(&mut probe, P1, &[ManaColor::U], 0);
                activate(&mut probe, spellbomb, 0, &[]);
            }
            let Decision::ChooseTargets { legal_targets, .. } = next(&mut probe) else {
                panic!("expected a target choice");
            };
            assert!(legal_targets.contains(&Target::Object(inti)));
            let legal = Some(source) != blocked;
            assert_eq!(legal_targets.contains(&Target::Object(elves)), legal);
            if legal {
                choose_target(&mut probe, Target::Object(elves));
                settled(&mut probe);
                assert_eq!(zone(&probe, elves), destination);
            }
        }
    };
    for blocked in [bolt, spellbomb] {
        check_targets(&state, Some(blocked));
        discard_for_inti(&mut state, inti, |s| {
            assert_eq!(s.eternal_v1.as_ref().unwrap().s1n.blessings.len(), 1);
        });
        check_targets(&state, None);
        if blocked == bolt {
            bless(&mut state, second, 0); // Artifacts.
            pool(&mut state, P0, &[ManaColor::U], 0);
            cast(&mut state, recall, &[Target::Player(P0)]);
            settled(&mut state);
        }
    }
}

#[test]
fn nomads_en_kor_loses_the_unused_redirect_at_cleanup_and_can_make_another() {
    let mut state = plains();
    let nomads = put(&mut state, P0, "Nomads en-Kor", Zone::Battlefield);
    let elves = put(&mut state, P0, "Llanowar Elves", Zone::Battlefield);
    let dart = put(&mut state, P0, "Lava Dart", Zone::Hand);
    let redirect = |s: &mut GameState| {
        activate(s, nomads, 0, &[Target::Object(elves)]);
        settled(s);
    };
    // Spend the shield only on the branch that deals the damage.
    let check_dart = |s: &GameState, killed: ObjectId, survivor: ObjectId| {
        let mut probe = s.clone();
        pool(&mut probe, P0, &[ManaColor::R], 0);
        cast(&mut probe, dart, &[Target::Object(nomads)]);
        settled(&mut probe);
        assert_eq!(zone(&probe, killed), Zone::Graveyard);
        assert_eq!(zone(&probe, survivor), Zone::Battlefield);
    };
    redirect(&mut state);
    let (inti, _) = prepare_inti_cleanup(&mut state);
    check_dart(&state, elves, nomads);
    discard_for_inti(&mut state, inti, |s| {
        assert_eq!(s.eternal_v1.as_ref().unwrap().e9a.redirects.len(), 1);
    });
    check_dart(&state, nomads, elves);
    redirect(&mut state);
    check_dart(&state, elves, nomads);
}

#[test]
fn legolas_quick_reflexes_tap_trigger_expires_with_reach_before_each_cleanup_priority() {
    let mut state = plains();
    let elves = put(&mut state, P0, "Llanowar Elves", Zone::Battlefield);
    let target = put(&mut state, P1, "Monastery Swiftspear", Zone::Battlefield);
    let first = put(&mut state, P0, "Legolas's Quick Reflexes", Zone::Hand);
    let second = put(&mut state, P0, "Legolas's Quick Reflexes", Zone::Hand);
    let grant = |s: &mut GameState, spell: ObjectId| {
        pool(s, P0, &[ManaColor::G], 0);
        cast(s, spell, &[Target::Object(elves)]);
        settled(s);
    };
    let check_tap = |s: &GameState, granted: bool| {
        assert_eq!(keyword(s, elves, Keywords::REACH), granted);
        assert_eq!(keyword(s, elves, Keywords::HEXPROOF), granted);
        let mut probe = s.clone();
        act(&mut probe, Action::ActivateManaAbility(elves));
        assert!(probe.objects.get(elves).tapped);
        let prompt = settle(&mut probe);
        assert_eq!(prompt.is_some(), granted, "damage trigger: {prompt:?}");
        if granted {
            choose_target(&mut probe, Target::Object(target));
            settle_first(&mut probe);
        }
        assert_eq!(probe.objects.get(target).damage, u32::from(granted));
    };
    grant(&mut state, first);
    let (inti, recall) = prepare_inti_cleanup(&mut state);
    for repeat in [false, true] {
        check_tap(&state, true);
        discard_for_inti(&mut state, inti, |s| {
            assert_eq!(s.eternal_v1.as_ref().unwrap().e9a.reflexes.len(), 1);
        });
        check_tap(&state, false);
        if !repeat {
            grant(&mut state, second);
            pool(&mut state, P0, &[ManaColor::U], 0);
            cast(&mut state, recall, &[Target::Player(P0)]);
            settled(&mut state);
        }
    }
}

// Teferi lets us cast Reanimate in response to Inti's discard trigger.
// Check the actual copy choice and answer it after resuming the game.
fn check_cleanup_copy_menu(
    mut state: GameState,
    reanimate: ObjectId,
    metamorph: ObjectId,
    forest: ObjectId,
    seat: ObjectId,
    forest_eligible: bool,
) {
    assert_eq!(state.step, Step::Cleanup);
    pool(&mut state, P0, &[ManaColor::B], 0);
    cast(&mut state, reanimate, &[Target::Object(metamorph)]);
    let choice = settle(&mut state).expect("Reanimate offers Metamorph a copy");
    let Decision::ChooseEffectTargets {
        source,
        player: P0,
        min_targets: 0,
        max_targets: 1,
        ref legal_targets,
        ..
    } = choice
    else {
        panic!("unexpected copy choice {choice:?}");
    };
    assert_eq!(source, metamorph);
    assert!(legal_targets.contains(&Target::Object(seat)));
    assert_eq!(
        legal_targets.contains(&Target::Object(forest)),
        forest_eligible
    );
    let mut resumed: GameState =
        serde_json::from_slice(&serde_json::to_vec(&state).unwrap()).unwrap();
    assert_eq!(next(&mut resumed), choice);
    let model = if forest_eligible { forest } else { seat };
    act(
        &mut resumed,
        Action::ChooseEffectTarget(Target::Object(model)),
    );
    settled(&mut resumed);
    assert_eq!(zone(&resumed, metamorph), Zone::Battlefield);
    assert_eq!(
        resumed.objects.get(metamorph).card_def,
        resumed.objects.get(model).card_def
    );
}

fn check_land_grant_at_cleanup(granted: CardType) {
    let mut state = plains();
    let forest = put(&mut state, P0, "Forest", Zone::Battlefield);
    let generation = state.objects.get(forest).zone_change_count;
    let seat = put(&mut state, P0, "Seat of the Synod", Zone::Battlefield);
    let inti = put(
        &mut state,
        P0,
        "Inti, Seneschal of the Sun",
        Zone::Battlefield,
    );
    let teferi = put(&mut state, P0, "Teferi, Time Raveler", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::W, ManaColor::U], 1);
    cast(&mut state, teferi, &[]);
    settled(&mut state);
    activate(&mut state, teferi, 0, &[]);
    settled(&mut state);
    assert_eq!(loyalty(&state, teferi), Some(5));

    let (name, from) = match granted {
        CardType::Artifact => ("Liquimetal Coating", Zone::Battlefield),
        CardType::Creature => ("Life // Death", Zone::Hand),
        _ => unreachable!(),
    };
    let first = put(&mut state, P0, name, from);
    let second = put(&mut state, P0, name, from);
    let apply = |s: &mut GameState, source| {
        if granted == CardType::Artifact {
            activate(s, source, 0, &[Target::Object(forest)]);
            settled(s);
        } else {
            pool(s, P0, &[ManaColor::G], 0);
            cast(s, source, &[]);
            settle_first(s); // Life is the first half.
            assert_eq!(zone(s, source), Zone::Graveyard);
        }
    };
    let check_land = |s: &GameState, active: bool| {
        assert_eq!(s.objects.get(forest).zone_change_count, generation);
        assert!(engine::object_has_type(s, forest, CardType::Land));
        assert!(engine::object_has_type(s, seat, CardType::Artifact));
        assert_eq!(engine::object_has_type(s, forest, granted), active);
        let base = (active && granted == CardType::Creature).then_some(1);
        assert_eq!(engine::effective_base_power(s, forest), base);
        assert_eq!(engine::effective_base_toughness(s, forest), base);
    };
    check_land(&state, false);
    apply(&mut state, first);
    let metamorph = put(&mut state, P0, "Phyrexian Metamorph", Zone::Hand);
    let reanimate = put(&mut state, P0, "Reanimate", Zone::Hand);
    let recall = put(&mut state, P0, "Ancestral Recall", Zone::Hand);
    while state.players[0].hand.len() < 8 {
        put(&mut state, P0, "Plains", Zone::Hand);
    }

    // The first cleanup discards Metamorph. A new grant and Recall during
    // priority force another discard and expiration in the very same turn.
    let turn = state.turn;
    for repeat in [false, true] {
        pass_until(&mut state, |s| s.engine.pending_discard.is_some());
        let Decision::Discard {
            player: P0,
            count,
            choices,
        } = next(&mut state)
        else {
            panic!("expected cleanup discard");
        };
        assert_eq!((state.step, state.turn), (Step::Cleanup, turn));
        check_land(&state, true);
        let discard = if repeat {
            choices
                .into_iter()
                .filter(|&card| state.objects.get(card).card_def == id("Plains"))
                .take(count as usize)
                .collect()
        } else {
            assert_eq!(count, 1);
            assert!(choices.contains(&metamorph));
            vec![metamorph]
        };
        act(&mut state, Action::Discard(discard));
        priority(&mut state);
        assert_eq!((state.step, state.turn), (Step::Cleanup, turn));
        assert_eq!(state.priority_player, P0);
        assert_eq!(state.stack.len(), 1);
        assert_eq!(state.stack[0].source, inti);
        check_land(&state, false);
        check_cleanup_copy_menu(state.clone(), reanimate, metamorph, forest, seat, false);
        if !repeat {
            apply(&mut state, second);
            check_land(&state, true);
            check_cleanup_copy_menu(state.clone(), reanimate, metamorph, forest, seat, true);
            pool(&mut state, P0, &[ManaColor::U], 0);
            cast(&mut state, recall, &[Target::Player(P0)]);
            settled(&mut state);
            assert!(state.players[0].hand.len() > 7);
        }
    }
}

#[test]
fn liquimetal_coating_expires_after_discard_before_each_cleanup_copy_choice() {
    check_land_grant_at_cleanup(CardType::Artifact);
}

#[test]
fn life_expires_after_discard_before_each_cleanup_copy_choice() {
    check_land_grant_at_cleanup(CardType::Creature);
}

// Ending a type grant or copy can make an Aura fall off even without a discard.
// Its trigger belongs to this cleanup, before the turn changes.
fn check_aura_falls_in_cleanup(state: &mut GameState, host: ObjectId, aura: ObjectId) {
    cast(state, aura, &[Target::Object(host)]);
    settled(state);
    check_attached_aura_falls_in_cleanup(state, host, aura);
}

fn check_attached_aura_falls_in_cleanup(state: &mut GameState, host: ObjectId, aura: ObjectId) {
    assert!(state.objects.get(host).attachments.contains(&aura));
    assert!(state.players[0].hand.len() <= 7);
    pass_until(state, |s| s.step == Step::Cleanup || s.active_player == P1);
    assert_eq!((state.step, state.active_player), (Step::Cleanup, P0));
    priority(state);
    assert_eq!(zone(state, aura), Zone::Graveyard);
    assert!(!state.objects.get(host).attachments.contains(&aura));
    assert!(!engine::object_has_type(state, host, CardType::Creature));
    assert_eq!(state.stack.len(), 1);
    assert_eq!(state.stack[0].source, aura);
}

fn check_aura_falls_from_land(state: &mut GameState, land: ObjectId, aura: ObjectId) {
    check_aura_falls_in_cleanup(state, land, aura);
    assert!(!engine::object_has_type(state, land, CardType::Artifact));
}

#[test]
fn coating_expiration_puts_zoetic_glyphs_trigger_in_cleanup_without_a_discard() {
    let mut state = plains();
    let forest = put(&mut state, P0, "Forest", Zone::Battlefield);
    let coating = put(&mut state, P0, "Liquimetal Coating", Zone::Battlefield);
    activate(&mut state, coating, 0, &[Target::Object(forest)]);
    settled(&mut state);
    let glyph = put(&mut state, P0, "Zoetic Glyph", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::U], 2);
    check_aura_falls_from_land(&mut state, forest, glyph);
}

#[test]
fn life_expiration_returns_rancor_as_card_eight_and_repeats_cleanup() {
    let mut state = plains();
    let forest = put(&mut state, P0, "Forest", Zone::Battlefield);
    let coating = put(&mut state, P0, "Liquimetal Coating", Zone::Battlefield);
    let inti = put(
        &mut state,
        P0,
        "Inti, Seneschal of the Sun",
        Zone::Battlefield,
    );
    let life = put(&mut state, P0, "Life // Death", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::G], 0);
    cast(&mut state, life, &[]);
    settle_first(&mut state);
    for _ in 0..7 {
        put(&mut state, P0, "Plains", Zone::Hand);
    }
    let rancor = put(&mut state, P0, "Rancor", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::G], 0);
    check_aura_falls_from_land(&mut state, forest, rancor);
    assert_eq!(state.players[0].hand.len(), 7);

    // The new grant survives Rancor's return and the next discard.
    activate(&mut state, coating, 0, &[Target::Object(forest)]);
    settled(&mut state);
    assert_eq!(zone(&state, rancor), Zone::Hand);
    assert_eq!(state.players[0].hand.len(), 8);
    pass_until(&mut state, |s| {
        s.engine.pending_discard.is_some() || s.active_player == P1
    });
    assert_eq!((state.step, state.active_player), (Step::Cleanup, P0));
    assert!(matches!(
        next(&mut state),
        Decision::Discard { player: P0, count: 1, choices } if choices.contains(&rancor)
    ));
    assert!(engine::object_has_type(&state, forest, CardType::Artifact));
    act(&mut state, Action::Discard(vec![rancor]));
    priority(&mut state);
    assert_eq!((state.step, state.active_player), (Step::Cleanup, P0));
    assert_eq!(state.stack.len(), 1);
    assert_eq!(state.stack[0].source, inti);
    assert!(!engine::object_has_type(&state, forest, CardType::Artifact));
}

fn animate_land(state: &mut GameState, land: ObjectId, cost: u8) {
    let controller = state.objects.get(land).controller;
    if state.priority_player != controller {
        act(state, Action::Pass);
    }
    pool(state, controller, &[], cost);
    activate(state, land, 0, &[]);
    settled(state);
    assert!(engine::object_has_type(state, land, CardType::Creature));
}

#[test]
fn foundry_animation_ending_on_either_side_returns_rancor_and_repeats_cleanup() {
    for controller in [P0, P1] {
        let mut state = plains();
        let foundry = put(
            &mut state,
            controller,
            "Mishra's Foundry",
            Zone::Battlefield,
        );
        animate_land(&mut state, foundry, 2);
        for _ in 0..7 {
            put(&mut state, P0, "Plains", Zone::Hand);
        }
        let rancor = put(&mut state, P0, "Rancor", Zone::Hand);
        pool(&mut state, P0, &[ManaColor::G], 0);
        check_aura_falls_from_land(&mut state, foundry, rancor);
        assert_eq!(state.players[0].hand.len(), 7);
        settled(&mut state);
        assert_eq!((state.step, state.active_player), (Step::Cleanup, P0));
        assert_eq!(zone(&state, rancor), Zone::Hand);
        assert_eq!(state.players[0].hand.len(), 8);

        // Only the new animation can remain through the next discard.
        animate_land(&mut state, foundry, 2);
        pass_until(&mut state, |s| {
            s.engine.pending_discard.is_some() || s.active_player == P1
        });
        assert_eq!((state.step, state.active_player), (Step::Cleanup, P0));
        assert!(matches!(
            next(&mut state),
            Decision::Discard { player: P0, count: 1, choices } if choices.contains(&rancor)
        ));
        assert!(engine::object_has_type(&state, foundry, CardType::Creature));
        act(&mut state, Action::Discard(vec![rancor]));
        priority(&mut state);
        assert_eq!(state.active_player, P1);
        assert_eq!(zone(&state, rancor), Zone::Graveyard);
        assert!(!engine::object_has_type(
            &state,
            foundry,
            CardType::Creature
        ));
    }
}

#[test]
fn land_animations_without_an_illegal_aura_give_no_cleanup_priority() {
    for (name, cost, permanent) in [
        ("Mishra's Foundry", 2, false),
        ("Soulstone Sanctuary", 4, true),
    ] {
        let mut state = plains();
        let land = put(&mut state, P0, name, Zone::Battlefield);
        animate_land(&mut state, land, cost);
        let aura = permanent.then(|| {
            let rancor = put(&mut state, P0, "Rancor", Zone::Hand);
            pool(&mut state, P0, &[ManaColor::G], 0);
            cast(&mut state, rancor, &[Target::Object(land)]);
            settled(&mut state);
            rancor
        });
        pass_until(&mut state, |s| {
            s.step == Step::Cleanup || s.active_player == P1
        });
        assert_eq!(state.active_player, P1);
        assert_eq!(
            engine::object_has_type(&state, land, CardType::Creature),
            permanent
        );
        if let Some(rancor) = aura {
            assert_eq!(zone(&state, rancor), Zone::Battlefield);
            assert!(state.objects.get(land).attachments.contains(&rancor));
        }
    }
}

fn woodland_as_angler(state: &mut GameState) -> ObjectId {
    let land = put(state, P0, "Shifting Woodland", Zone::Battlefield);
    let angler = put(state, P0, "Gurmag Angler", Zone::Graveyard);
    for name in ["Lightning Bolt", "Mind Stone", "Island"] {
        put(state, P0, name, Zone::Graveyard);
    }
    pool(state, P0, &[ManaColor::G, ManaColor::G], 2);
    activate(state, land, 0, &[Target::Object(angler)]);
    settled(state);
    assert_eq!(engine::effective_name(state, land), "Gurmag Angler");
    land
}

fn sol_ring_as_elves(state: &mut GameState) -> ObjectId {
    let saheeli = put(state, P0, "Saheeli, Sublime Artificer", Zone::Hand);
    pool(state, P0, &[ManaColor::U, ManaColor::R], 1);
    cast(state, saheeli, &[]);
    settled(state);
    let ring = put(state, P0, "Sol Ring", Zone::Battlefield);
    let elves = put(state, P0, "Llanowar Elves", Zone::Battlefield);
    activate(
        state,
        saheeli,
        0,
        &[Target::Object(ring), Target::Object(elves)],
    );
    settled(state);
    assert_eq!(engine::effective_name(state, ring), "Llanowar Elves");
    ring
}

fn check_rancor_on_temporary_copy(state: &mut GameState, host: ObjectId, original: &str) {
    let incarnation = state.objects.get(host).zone_change_count;
    for _ in 0..7 {
        put(state, P0, "Plains", Zone::Hand);
    }
    let rancor = put(state, P0, "Rancor", Zone::Hand);
    pool(state, P0, &[ManaColor::G], 0);
    check_aura_falls_in_cleanup(state, host, rancor);
    assert_eq!(state.objects.get(host).zone_change_count, incarnation);
    assert_eq!(engine::effective_name(state, host), original);
    check_rancor_returns_and_forces_discard(state, rancor);
}

fn check_rancor_returns_and_forces_discard(state: &mut GameState, rancor: ObjectId) {
    assert_eq!(state.players[0].hand.len(), 7);
    settled(state);
    assert_eq!((state.step, state.active_player), (Step::Cleanup, P0));
    assert_eq!(zone(state, rancor), Zone::Hand);
    assert_eq!(state.players[0].hand.len(), 8);
    pass_until(state, |s| {
        s.engine.pending_discard.is_some() || s.active_player == P1
    });
    assert_eq!((state.step, state.active_player), (Step::Cleanup, P0));
    assert!(matches!(
        next(state),
        Decision::Discard { player: P0, count: 1, choices } if choices.contains(&rancor)
    ));
    act(state, Action::Discard(vec![rancor]));
    priority(state);
    assert_eq!(state.active_player, P1);
    assert_eq!(state.players[0].hand.len(), 7);
    assert_eq!(zone(state, rancor), Zone::Graveyard);
}

fn check_bare_artifact_cleanup(state: &GameState, artifact: ObjectId) {
    assert_eq!(state.players[0].hand.len(), 7);
    assert!(engine::object_has_type(state, artifact, CardType::Creature));
    let mut bare = state.clone();
    pass_until(&mut bare, |s| {
        s.step == Step::Cleanup || s.active_player == P1
    });
    assert_eq!(bare.active_player, P1);
    assert!(!engine::object_has_type(
        &bare,
        artifact,
        CardType::Creature
    ));
    assert!(engine::object_has_type(&bare, artifact, CardType::Artifact));
}

#[test]
fn tough_cookie_animation_ending_returns_rancor_and_repeats_cleanup() {
    let mut state = plains();
    let cookie = put(&mut state, P0, "Tough Cookie", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::G], 1);
    cast(&mut state, cookie, &[]);
    settled(&mut state);
    let food = named(&state, P0, "Food Token")[0];
    pool(&mut state, P0, &[ManaColor::G], 2);
    activate(&mut state, cookie, 0, &[Target::Object(food)]);
    settled(&mut state);
    assert_eq!(power_toughness(&state, food), (4, 4));
    for _ in 0..7 {
        put(&mut state, P0, "Plains", Zone::Hand);
    }
    check_bare_artifact_cleanup(&state, food);

    let rancor = put(&mut state, P0, "Rancor", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::G], 0);
    check_aura_falls_in_cleanup(&mut state, food, rancor);
    assert_eq!(zone(&state, food), Zone::Battlefield);
    assert!(engine::object_has_type(&state, food, CardType::Artifact));
    check_rancor_returns_and_forces_discard(&mut state, rancor);
}

#[test]
fn fantasticar_losing_its_animation_returns_rancor_and_repeats_cleanup() {
    let mut state = plains();
    let car = put(&mut state, P0, "The Fantasticar", Zone::Battlefield);
    let key = put(&mut state, P0, "Voltaic Key", Zone::Hand);
    pool(&mut state, P0, &[], 1);
    cast(&mut state, key, &[]);
    settle_first(&mut state);
    for _ in 0..7 {
        put(&mut state, P0, "Plains", Zone::Hand);
    }
    check_bare_artifact_cleanup(&state, car);

    let rancor = put(&mut state, P0, "Rancor", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::G], 0);
    cast(&mut state, rancor, &[Target::Object(car)]);
    // Rancor itself gives us another chance to animate the Vehicle.
    settle_first(&mut state);
    check_attached_aura_falls_in_cleanup(&mut state, car, rancor);
    assert!(engine::object_has_type(&state, car, CardType::Artifact));
    check_rancor_returns_and_forces_discard(&mut state, rancor);
}

#[test]
fn woodland_copy_ending_returns_rancor_and_repeats_cleanup() {
    let mut state = plains();
    let land = woodland_as_angler(&mut state);
    check_rancor_on_temporary_copy(&mut state, land, "Shifting Woodland");
    assert!(engine::object_has_type(&state, land, CardType::Land));
}

#[test]
fn saheeli_copy_ending_returns_rancor_and_repeats_cleanup() {
    let mut state = plains();
    let ring = sol_ring_as_elves(&mut state);
    check_rancor_on_temporary_copy(&mut state, ring, "Sol Ring");
    assert!(engine::object_has_type(&state, ring, CardType::Artifact));
}

#[test]
fn unenchanted_and_departed_copies_give_no_cleanup_priority() {
    for make_copy in [woodland_as_angler, sol_ring_as_elves] {
        for exile in [false, true] {
            let mut state = plains();
            let host = make_copy(&mut state);
            if exile {
                let swords = put(&mut state, P0, "Swords to Plowshares", Zone::Hand);
                pool(&mut state, P0, &[ManaColor::W], 0);
                cast(&mut state, swords, &[Target::Object(host)]);
                settled(&mut state);
                assert_eq!(zone(&state, host), Zone::Exile);
            }
            pass_until(&mut state, |s| {
                s.step == Step::Cleanup || s.active_player == P1
            });
            assert_eq!(state.active_player, P1);
            if exile {
                assert!(!state.engine.event_history.iter().any(|record| matches!(
                    record,
                    mtg_kernel::event::CommittedEvent::OrdinaryCleanupStageV1 { .. }
                )));
            } else {
                assert_eq!(zone(&state, host), Zone::Battlefield);
                assert!(!engine::object_has_type(&state, host, CardType::Creature));
            }
        }
    }
}

// ---- Malcolm, Alluring Scoundrel -----------------------------------------------

#[test]
fn malcolm_chorus_counters_free_graveyard_cast_and_edge_cases() {
    let mut state = game(&["Plains"; 20]);
    let malcolm = put(
        &mut state,
        P0,
        "Malcolm, Alluring Scoundrel",
        Zone::Battlefield,
    );
    let ground = put(&mut state, P1, "Llanowar Elves", Zone::Battlefield);
    let baloth = put(&mut state, P0, "Ravenous Baloth", Zone::Hand);

    // Hits 1..=3: flying cannot be blocked by ground creature; chorus counters
    // increment to 3; no free cast offered yet.
    for expected in 1..=3 {
        let blockers = legal_blockers(&mut state, malcolm);
        assert!(!blockers.contains(&ground), "Malcolm has flying");
        // Finish combat unblocked and discard a Plains (keeping baloth in hand).
        act(&mut state, Action::DeclareBlockers(Vec::new()));
        run_until(
            &mut state,
            |s| s.step == Step::Main2 && s.stack.is_empty() && s.engine.pending_triggers.is_empty(),
            |_, decision| match decision {
                Decision::ChooseEffectTargets { legal_targets, .. } => {
                    let pick = legal_targets
                        .iter()
                        .copied()
                        .find(|t| *t != Target::Object(baloth))
                        .unwrap_or(legal_targets[0]);
                    Some(Action::ChooseEffectTarget(pick))
                }
                _ => None,
            },
        );
        assert_eq!(chorus_counters(&state, malcolm), expected);
        assert_eq!(zone(&state, baloth), Zone::Hand);
        pass_until(&mut state, |s| {
            s.active_player == P1 && s.step == Step::Main1
        });
        pass_until(&mut state, |s| {
            s.active_player == P0 && s.step == Step::Main1
        });
    }

    // Hit 4: 4th chorus counter -> discard Ravenous Baloth -> cast it FREE during combat!
    pass_until(&mut state, |s| s.step == Step::DeclareAttackers);
    act(&mut state, Action::DeclareAttackers(vec![malcolm]));
    pass_until(&mut state, |s| s.step == Step::DeclareBlockers);
    act(&mut state, Action::DeclareBlockers(Vec::new()));
    pass_until(&mut state, |s| s.step == Step::CombatDamage);
    let discard_choice = settle(&mut state).expect("Malcolm asks which card to discard");
    assert!(matches!(
        discard_choice,
        Decision::ChooseEffectTargets {
            player: P0,
            min_targets: 1,
            max_targets: 1,
            ..
        }
    ));
    act(
        &mut state,
        Action::ChooseEffectTarget(Target::Object(baloth)),
    );
    let free_cast_choice = settle(&mut state).expect("4 chorus counters offers free cast");
    assert!(matches!(
        free_cast_choice,
        Decision::ChooseEffectTargets {
            player: P0,
            min_targets: 0,
            max_targets: 1,
            can_finish: true,
            ref legal_targets,
            ..
        } if legal_targets == &[Target::Object(baloth)]
    ));
    let saved = serde_json::to_vec(&state).unwrap();
    let mut restored: GameState = serde_json::from_slice(&saved).unwrap();
    for branch in [&mut state, &mut restored] {
        act(branch, Action::ChooseEffectTarget(Target::Object(baloth)));
        settled(branch);
        assert_eq!(chorus_counters(branch, malcolm), 4);
        assert_eq!(zone(branch, baloth), Zone::Battlefield);
        assert_eq!(mana(branch, P0, ManaColor::G), 0);
    }
    assert_eq!(state.state_hash(), restored.state_hash());

    // Hit 5: discarding a sorcery (Preordain) casts it free and sends it to the
    // graveyard (NOT exiled like Bilbo).
    let preordain = put(&mut state, P0, "Preordain", Zone::Hand);
    pass_until(&mut state, |s| {
        s.active_player == P1 && s.step == Step::Main1
    });
    pass_until(&mut state, |s| {
        s.active_player == P0 && s.step == Step::DeclareAttackers
    });
    act(&mut state, Action::DeclareAttackers(vec![malcolm]));
    pass_until(&mut state, |s| s.step == Step::DeclareBlockers);
    act(&mut state, Action::DeclareBlockers(Vec::new()));
    pass_until(&mut state, |s| s.step == Step::CombatDamage);
    assert!(matches!(
        settle(&mut state),
        Some(Decision::ChooseEffectTargets { .. })
    ));
    act(
        &mut state,
        Action::ChooseEffectTarget(Target::Object(preordain)),
    );
    assert!(matches!(
        settle(&mut state),
        Some(Decision::ChooseEffectTargets {
            can_finish: true,
            ref legal_targets,
            ..
        }) if legal_targets == &[Target::Object(preordain)]
    ));
    act(
        &mut state,
        Action::ChooseEffectTarget(Target::Object(preordain)),
    );
    settle_first(&mut state);
    assert_eq!(
        zone(&state, preordain),
        Zone::Graveyard,
        "Malcolm's free sorcery goes to graveyard, not exile"
    );

    // Hit 6: with Rest in Peace exiling the discarded card, no free cast is offered.
    put(&mut state, P1, "Rest in Peace", Zone::Battlefield);
    let bolt = put(&mut state, P0, "Lightning Bolt", Zone::Hand);
    pass_until(&mut state, |s| {
        s.active_player == P1 && s.step == Step::Main1
    });
    pass_until(&mut state, |s| {
        s.active_player == P0 && s.step == Step::DeclareAttackers
    });
    act(&mut state, Action::DeclareAttackers(vec![malcolm]));
    pass_until(&mut state, |s| s.step == Step::DeclareBlockers);
    act(&mut state, Action::DeclareBlockers(Vec::new()));
    pass_until(&mut state, |s| s.step == Step::CombatDamage);
    assert!(matches!(
        settle(&mut state),
        Some(Decision::ChooseEffectTargets { .. })
    ));
    act(&mut state, Action::ChooseEffectTarget(Target::Object(bolt)));
    settled(&mut state);
    assert_eq!(zone(&state, bolt), Zone::Exile);
}

// ---- Chandra, Torch of Defiance ------------------------------------------------

#[test]
fn chandra_torch_of_defiance_plus_one_exile_cast_decline_land_and_empty() {
    // 1. Castable spell (Lightning Bolt): cast paying {R} -> NO 2 damage; decline -> 2 damage.
    let mut state = game(&["Plains"; 8]);
    let bolt = put(&mut state, P0, "Lightning Bolt", Zone::Library);
    let chandra = put(&mut state, P0, "Chandra, Torch of Defiance", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::R, ManaColor::R], 2);
    cast(&mut state, chandra, &[]);
    settled(&mut state);
    assert_eq!(loyalty(&state, chandra), Some(4));

    pool(&mut state, P0, &[ManaColor::R], 0);
    activate(&mut state, chandra, 0, &[]);
    let choice = settle(&mut state).expect("Chandra +1 offers casting Bolt");
    assert_eq!(loyalty(&state, chandra), Some(5));
    assert_eq!(zone(&state, bolt), Zone::Exile);
    assert!(matches!(
        choice,
        Decision::ChooseEffectTargets {
            player: P0,
            min_targets: 0,
            max_targets: 1,
            can_finish: true,
            ref legal_targets,
            ..
        } if legal_targets == &[Target::Object(bolt)]
    ));

    // Branch A: cast Bolt paying {R} targeting P1 -> P1 takes 3 (NOT 5), mana spent.
    let mut cast_branch = state.clone();
    let saved = serde_json::to_vec(&cast_branch).unwrap();
    let mut restored: GameState = serde_json::from_slice(&saved).unwrap();
    for branch in [&mut cast_branch, &mut restored] {
        act(branch, Action::ChooseEffectTarget(Target::Object(bolt)));
        choose_target(branch, Target::Player(P1));
        settled(branch);
        assert_eq!(mana(branch, P0, ManaColor::R), 0);
        assert_eq!(life(branch, P1), 17, "3 from Bolt, 0 from Chandra");
        assert_eq!(zone(branch, bolt), Zone::Graveyard);
    }
    assert_eq!(cast_branch.state_hash(), restored.state_hash());

    // Branch B: decline casting Bolt -> Bolt stays exiled, P1 takes 2 from Chandra, {R} unspent.
    let mut decline_branch = state;
    act(&mut decline_branch, Action::FinishEffectSelection);
    settled(&mut decline_branch);
    assert_eq!(zone(&decline_branch, bolt), Zone::Exile);
    assert_eq!(mana(&decline_branch, P0, ManaColor::R), 1);
    assert_eq!(life(&decline_branch, P1), 18);

    // 2. Exiled land (Mountain) -> not castable -> immediate 2 damage.
    let mut land_state = game(&["Mountain"]);
    let chandra_l = put(
        &mut land_state,
        P0,
        "Chandra, Torch of Defiance",
        Zone::Hand,
    );
    pool(&mut land_state, P0, &[ManaColor::R, ManaColor::R], 2);
    cast(&mut land_state, chandra_l, &[]);
    settled(&mut land_state);
    activate(&mut land_state, chandra_l, 0, &[]);
    settled(&mut land_state);
    assert_eq!(life(&land_state, P1), 18);
    assert_eq!(land_state.exile.len(), 1);

    // 3. Unaffordable spell (Emrakul) -> immediate 2 damage.
    let mut unaffordable = game(&["Emrakul, the Aeons Torn"]);
    let chandra_u = put(
        &mut unaffordable,
        P0,
        "Chandra, Torch of Defiance",
        Zone::Hand,
    );
    pool(&mut unaffordable, P0, &[ManaColor::R, ManaColor::R], 2);
    cast(&mut unaffordable, chandra_u, &[]);
    settled(&mut unaffordable);
    activate(&mut unaffordable, chandra_u, 0, &[]);
    settled(&mut unaffordable);
    assert_eq!(life(&unaffordable, P1), 18);

    // 4. Empty library -> immediate 2 damage.
    let mut empty = game(&[]);
    let chandra_e = put(&mut empty, P0, "Chandra, Torch of Defiance", Zone::Hand);
    pool(&mut empty, P0, &[ManaColor::R, ManaColor::R], 2);
    cast(&mut empty, chandra_e, &[]);
    settled(&mut empty);
    activate(&mut empty, chandra_e, 0, &[]);
    settled(&mut empty);
    assert_eq!(life(&empty, P1), 18);
}

#[test]
fn chandra_torch_of_defiance_mana_minus_three_and_emblem() {
    let mut state = plains();
    let chandra = put(&mut state, P0, "Chandra, Torch of Defiance", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::R, ManaColor::R], 2);
    cast(&mut state, chandra, &[]);
    settled(&mut state);
    assert_eq!(loyalty(&state, chandra), Some(4));

    // +1: Add {R}{R} (uses the stack as a loyalty ability).
    activate(&mut state, chandra, 1, &[]);
    let _ = next(&mut state);
    assert_eq!(state.stack.len(), 1);
    assert_eq!(
        mana(&state, P0, ManaColor::R),
        0,
        "not added until resolution"
    );
    settled(&mut state);
    assert_eq!(loyalty(&state, chandra), Some(5));
    assert_eq!(mana(&state, P0, ManaColor::R), 2);

    // Next turn, -3 deals 4 damage to target creature (kills 0/4 Wall of Blossoms).
    pass_until(&mut state, |s| {
        s.active_player == P1 && s.step == Step::Main1
    });
    pass_until(&mut state, |s| {
        s.active_player == P0 && s.step == Step::Main1
    });
    let wall = put(&mut state, P1, "Wall of Blossoms", Zone::Battlefield);
    activate(&mut state, chandra, 2, &[Target::Object(wall)]);
    settled(&mut state);
    assert_eq!(loyalty(&state, chandra), Some(2));
    assert_eq!(zone(&state, wall), Zone::Graveyard);

    // Bump Chandra to 7 loyalty and activate -7 emblem (Chandra dies to 0 loyalty).
    change_loyalty(&mut state, chandra, 5);
    assert_eq!(loyalty(&state, chandra), Some(7));
    pass_until(&mut state, |s| {
        s.active_player == P1 && s.step == Step::Main1
    });
    pass_until(&mut state, |s| {
        s.active_player == P0 && s.step == Step::Main1
    });
    activate(&mut state, chandra, 3, &[]);
    settled(&mut state);
    assert_eq!(zone(&state, chandra), Zone::Graveyard);

    // Emblem persists after Chandra dies: casting Opt deals 5 damage to P1!
    let opt = put(&mut state, P0, "Opt", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::U], 0);
    cast(&mut state, opt, &[]);
    assert!(matches!(
        settle(&mut state),
        Some(Decision::ChooseTargets { .. })
    ));
    act(&mut state, Action::ChooseTarget(Target::Player(P1)));
    settle_first(&mut state);
    assert_eq!(life(&state, P1), 15);

    // Casting Brain Freeze (Storm count = 1 -> 1 cast + 1 copy) triggers emblem
    // ONLY ONCE for the cast, NOT for the Storm copy!
    let milled_before = state.players[1].graveyard.len();
    let freeze = put(&mut state, P0, "Brain Freeze", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::U], 1);
    cast(&mut state, freeze, &[Target::Player(P1)]);
    settle_with(&mut state, |_, decision| match decision {
        Decision::ChooseTargets { legal_targets, .. }
            if legal_targets.contains(&Target::Player(P1)) =>
        {
            Action::ChooseTarget(Target::Player(P1))
        }
        other => first_answer(other),
    });
    assert_eq!(
        state.players[1].graveyard.len(),
        milled_before + 6,
        "Brain Freeze + 1 Storm copy milled 6"
    );
    assert_eq!(
        life(&state, P1),
        10,
        "Storm copy does not trigger Chandra emblem"
    );
}

// ---- Public-session end-to-end replay ------------------------------------------

#[derive(Default)]
struct C7aEvents {
    casts: [u32; C7A_CARDS.len()],
}

impl C7aEvents {
    fn observe(&mut self, _decision: &Value, action: &Value) {
        let semantic = &action["semantic"];
        if semantic["action_kind"].as_str() != Some("cast_spell") {
            return;
        }
        let Some(card_id) = semantic["source"]["card_db_id"]
            .as_u64()
            .and_then(|id| usize::try_from(id).ok())
        else {
            return;
        };
        let name = CARD_DEFS[card_id].name;
        if let Some(index) = C7A_CARDS.iter().position(|&card| card == name) {
            self.casts[index] += 1;
        }
    }
}

#[test]
fn malcolm_free_casts_x_spell_and_alt_cost_spell_without_halting() {
    let mut state = game(&["Plains"; 20]);
    let malcolm = put(
        &mut state,
        P0,
        "Malcolm, Alluring Scoundrel",
        Zone::Battlefield,
    );
    let ballista = put(&mut state, P0, "Walking Ballista", Zone::Hand);
    let solitude = put(&mut state, P0, "Solitude", Zone::Hand);
    let white_card = put(&mut state, P0, "Swords to Plowshares", Zone::Hand);

    // Hits 1..=3: build to 3 chorus counters while keeping Ballista and Solitude in hand.
    for expected in 1..=3_u32 {
        pass_until(&mut state, |s| s.step == Step::DeclareAttackers);
        act(&mut state, Action::DeclareAttackers(vec![malcolm]));
        run_until(
            &mut state,
            |s| s.step == Step::Main2 && s.stack.is_empty() && s.engine.pending_triggers.is_empty(),
            |_, decision| match decision {
                Decision::ChooseEffectTargets { legal_targets, .. } => {
                    let pick = legal_targets
                        .iter()
                        .copied()
                        .find(|t| {
                            *t != Target::Object(ballista)
                                && *t != Target::Object(solitude)
                                && *t != Target::Object(white_card)
                        })
                        .unwrap_or(legal_targets[0]);
                    Some(Action::ChooseEffectTarget(pick))
                }
                _ => None,
            },
        );
        assert_eq!(chorus_counters(&state, malcolm), expected);
        pass_until(&mut state, |s| {
            s.active_player == P1 && s.step == Step::Main1
        });
        pass_until(&mut state, |s| {
            s.active_player == P0 && s.step == Step::Main1
        });
    }

    // Hit 4: discard Walking Ballista ({X}{X}) -> free cast resolves with X=0 without halting.
    pass_until(&mut state, |s| s.step == Step::DeclareAttackers);
    act(&mut state, Action::DeclareAttackers(vec![malcolm]));
    pass_until(&mut state, |s| s.step == Step::DeclareBlockers);
    act(&mut state, Action::DeclareBlockers(Vec::new()));
    pass_until(&mut state, |s| s.step == Step::CombatDamage);
    assert!(matches!(
        settle(&mut state),
        Some(Decision::ChooseEffectTargets { .. })
    ));
    act(
        &mut state,
        Action::ChooseEffectTarget(Target::Object(ballista)),
    );
    assert!(matches!(
        settle(&mut state),
        Some(Decision::ChooseEffectTargets {
            can_finish: true,
            ref legal_targets,
            ..
        }) if legal_targets == &[Target::Object(ballista)]
    ));
    act(
        &mut state,
        Action::ChooseEffectTarget(Target::Object(ballista)),
    );
    settled(&mut state);
    assert_eq!(
        zone(&state, ballista),
        Zone::Graveyard,
        "Walking Ballista cast free with X=0 enters as 0/0 and dies to SBA without halting"
    );

    // Hit 5: discard Solitude (which has Evoke alt cost, and a white card in hand) ->
    // free cast MUST NOT prompt ChooseCastMode or Evoke-sacrifice it!
    pass_until(&mut state, |s| {
        s.active_player == P1 && s.step == Step::Main1
    });
    pass_until(&mut state, |s| {
        s.active_player == P0 && s.step == Step::DeclareAttackers
    });
    act(&mut state, Action::DeclareAttackers(vec![malcolm]));
    pass_until(&mut state, |s| s.step == Step::DeclareBlockers);
    act(&mut state, Action::DeclareBlockers(Vec::new()));
    pass_until(&mut state, |s| s.step == Step::CombatDamage);
    assert!(matches!(
        settle(&mut state),
        Some(Decision::ChooseEffectTargets { .. })
    ));
    act(
        &mut state,
        Action::ChooseEffectTarget(Target::Object(solitude)),
    );
    assert!(matches!(
        settle(&mut state),
        Some(Decision::ChooseEffectTargets {
            can_finish: true,
            ref legal_targets,
            ..
        }) if legal_targets == &[Target::Object(solitude)]
    ));
    act(
        &mut state,
        Action::ChooseEffectTarget(Target::Object(solitude)),
    );
    settle_with(&mut state, |_, decision| match decision {
        Decision::ChooseCastMode { .. } => {
            panic!("Malcolm free cast must not prompt ChooseCastMode for an alt-cost spell")
        }
        Decision::ChooseTargets {
            can_finish: true, ..
        } => Action::FinishEffectSelection,
        other => first_answer(other),
    });
    assert_eq!(
        zone(&state, solitude),
        Zone::Battlefield,
        "Solitude cast free via Malcolm enters normally and stays on the battlefield"
    );
    assert_eq!(zone(&state, white_card), Zone::Hand);
}

#[test]
fn gandalf_flameshape_exiles_two_simultaneously_for_laelia() {
    let mut state = game(&["Plains"; 10]);
    let laelia = put(
        &mut state,
        P0,
        "Laelia, the Blade Reforged",
        Zone::Battlefield,
    );
    let gandalf = put(&mut state, P0, "Gandalf, Goblins' Bane", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::R], 1);
    cast_mode(&mut state, gandalf, 1, &[]);
    settled(&mut state);
    assert_eq!(
        state.objects.get(laelia).counters.plus1_plus1,
        1,
        "Flameshape exiles the top two cards in one event, triggering Laelia once"
    );
}

#[test]
fn inti_triggers_once_for_kicked_tourach_random_discard() {
    let mut state = game(&["Plains"; 10]);
    put(
        &mut state,
        P1,
        "Inti, Seneschal of the Sun",
        Zone::Battlefield,
    );
    put(&mut state, P1, "Mountain", Zone::Hand);
    put(&mut state, P1, "Plains", Zone::Hand);
    put(&mut state, P1, "Forest", Zone::Hand);
    let tourach = put(&mut state, P0, "Tourach, Dread Cantor", Zone::Hand);
    pool(
        &mut state,
        P0,
        &[ManaColor::B, ManaColor::B, ManaColor::B, ManaColor::B],
        0,
    );
    cast(&mut state, tourach, &[]);
    settle_with(&mut state, |_, decision| match decision {
        Decision::ChooseKicker { .. } => Action::ChooseKicker(true),
        Decision::ChooseTargets { legal_targets, .. }
            if legal_targets.contains(&Target::Player(P1)) =>
        {
            Action::ChooseTarget(Target::Player(P1))
        }
        other => first_answer(other),
    });
    assert_eq!(state.players[1].hand.len(), 1, "two discarded at random");
    assert_eq!(
        state.objects.get(tourach).counters.plus1_plus1,
        2,
        "Tourach still gets two +1/+1 counters for two discarded cards"
    );
    assert_eq!(
        state.exile.len(),
        1,
        "Tourach discards both cards as one batch, triggering Inti once"
    );
}

#[test]
fn metamorphosis_fanatic_metamorph_copy_runs_before_entry_tapped_checks() {
    let mut state = plains();
    put(&mut state, P1, "Archon of Emeria", Zone::Battlefield);
    let seat = put(&mut state, P0, "Seat of the Synod", Zone::Battlefield);
    let metamorph = put(&mut state, P0, "Phyrexian Metamorph", Zone::Graveyard);
    let fanatic = put(&mut state, P0, "Metamorphosis Fanatic", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::B, ManaColor::B], 4);
    cast(&mut state, fanatic, &[]);
    assert!(matches!(
        settle(&mut state),
        Some(Decision::ChooseTargets { .. })
    ));
    act(&mut state, Action::ChooseTarget(Target::Object(metamorph)));
    let copy_choice = settle(&mut state).expect("Metamorph offers copy choice");
    assert!(matches!(
        copy_choice,
        Decision::ChooseEffectTargets {
            ref legal_targets, ..
        } if legal_targets.contains(&Target::Object(seat))
    ));
    act(&mut state, Action::ChooseEffectTarget(Target::Object(seat)));
    settled(&mut state);
    assert_eq!(zone(&state, metamorph), Zone::Battlefield);
    assert_eq!(
        state.objects.get(metamorph).card_def,
        id("Seat of the Synod")
    );
    assert!(
        state.objects.get(metamorph).tapped,
        "Archon of Emeria sees Metamorph entering as a nonbasic land and taps it"
    );
    assert_eq!(
        state.objects.get(metamorph).v4.lifelink_keyword_counters,
        1,
        "Metamorphosis Fanatic still puts a lifelink counter on it"
    );
}

#[test]
fn c7a_decks_finish_and_replay_through_public_sessions_both_seats() {
    let grixis = deck(&[
        ("Volcanic Island", 12),
        ("Badlands", 8),
        ("Underground Sea", 4),
        ("Hullbreacher", 8),
        ("Malcolm, Alluring Scoundrel", 8),
        ("Metamorphosis Fanatic", 8),
        ("Chandra, Torch of Defiance", 8),
        ("Opt", 4),
    ]);
    let red = deck(&[
        ("Mountain", 24),
        ("Inti, Seneschal of the Sun", 12),
        ("Gandalf, Goblins' Bane", 12),
        ("Headliner Scarlett", 12),
    ]);
    let mut events = C7aEvents::default();
    // Twelve games plus their twelve replays, with both policies and seats.
    for pair in [[grixis.clone(), red.clone()], [red, grixis]] {
        for seed in 0xC7A0_u64..0xC7A3 {
            for policy in [Policy::Ranked, Policy::Random(seed + 0x100)] {
                let played = play_observed(pair.clone(), None, seed, policy, &mut |d, a| {
                    events.observe(d, a)
                });
                let replay = play_observed(pair.clone(), None, seed, policy, &mut |_, _| {});
                assert_eq!(played.transcript_sha256, replay.transcript_sha256);
            }
        }
    }
    for (name, casts) in C7A_CARDS.into_iter().zip(events.casts) {
        assert!(casts > 0, "{name} never cast through a public session");
    }
}
