//! Vintage Cube wave C1c: native rules and public-session tests for the
//! red and multicolor instants and sorceries.
#![cfg(feature = "eternal-fixtures")]
#![allow(dead_code)]

use crate::eternal_catalog_v1::{in_parallel, play_observed, Policy};
use mtg_kernel::card_def::{
    card_id_by_name, AltCostCondition, CardCapability, CardDef, CardType, Keywords, Subtype,
    CARD_DEFS,
};
use mtg_kernel::engine::{self, Action, Decision, OptionalCostChoice};
use mtg_kernel::event::{self, ProposedEvent};
use mtg_kernel::ids::{ObjectId, PlayerId};
use mtg_kernel::limited_session_v1::{CustomCardCountV1, CustomDeckV1};
use mtg_kernel::mana::{ManaColor, Pip};
use mtg_kernel::state::{GameObject, GameState, ObjectStateV4, Step, Target, Zone};
use serde_json::Value;

const P0: PlayerId = PlayerId::P0;
const P1: PlayerId = PlayerId::P1;

/// The cards of this wave that are finished (Full, with tests below).
const C1C_CARDS: [&str; 18] = [
    "Dead // Gone",
    "Delayed Blast Fireball",
    "Escape to the Wilds",
    "Expressive Iteration",
    "Fire Covenant",
    "Flame Slash",
    "Flashback",
    "Impractical Joke",
    "Kolaghan's Command",
    "Lingering Souls",
    "Mine Collapse",
    "No More Lies",
    "Pillage the Bog",
    "Sear",
    "Tarfire",
    "Traumatic Critique",
    "Vicious Rivalry",
    "Wheel of Fortune",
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
        0x4355_4245_0000 + 0x3163,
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

// ---- Helpers of this wave ------------------------------------------------------

/// A turn of `active` in its first main phase, `priority` holding priority.
fn set_active(state: &mut GameState, active: PlayerId, priority: PlayerId) {
    state.active_player = active;
    state.priority_player = priority;
    state.step = Step::Main1;
}

/// Casts `spell` announcing `x` and answering each target prompt from
/// `targets` in order.
fn cast_x(state: &mut GameState, spell: ObjectId, x: u16, targets: &[Target]) {
    assert!(
        castable(state, spell),
        "{} not castable",
        state.objects.get(spell).name
    );
    act(state, Action::CastSpell(spell));
    let mut targets = targets.iter();
    for _ in 0..8 {
        match next(state) {
            Decision::ChooseEffectOption { option_count, .. } => {
                assert!(x < option_count, "X {x} of {option_count}");
                act(state, Action::ChooseEffectOption(x));
            }
            Decision::ChooseTargets { legal_targets, .. } => {
                let target = *targets.next().expect("a target answer");
                assert!(
                    legal_targets.contains(&target),
                    "{target:?} not in {legal_targets:?}"
                );
                act(state, Action::ChooseTarget(target));
            }
            _ => return,
        }
    }
    panic!("the cast never finished announcing");
}

/// P1 (holding priority as the active player) casts `spell` from its hand
/// with `targets`, then passes, leaving it on the stack with P0 to respond.
fn opponent_casts(state: &mut GameState, spell: ObjectId, targets: &[Target]) {
    set_active(state, P1, P1);
    cast(state, spell, targets);
    match next(state) {
        Decision::CastSpellOrPass { player: P1, .. } => act(state, Action::Pass),
        other => panic!("{other:?}"),
    }
    assert!(matches!(
        next(state),
        Decision::CastSpellOrPass { player: P0, .. }
    ));
}

/// Settles, answering a "pay" question with `pay` and every other choice
/// with the first legal answer.
fn settle_paying(state: &mut GameState, pay: bool) {
    settle_with(state, |_, decision| match decision {
        Decision::ChooseEffectBoolean { .. } => Action::ChooseEffectBoolean(pay),
        other => first_answer(other),
    });
}

/// Passes priority once the engine has advanced to the current player's
/// priority window.
fn pass_priority(state: &mut GameState) {
    match next(state) {
        Decision::CastSpellOrPass { .. } => act(state, Action::Pass),
        other => panic!("expected priority, got {other:?}"),
    }
}

fn loyalty(state: &GameState, object: ObjectId) -> Option<u32> {
    mtg_kernel::planeswalker_v1::loyalty(state, object)
}

fn hand_len(state: &GameState, player: PlayerId) -> usize {
    state.players[player.index()].hand.len()
}

fn library_len(state: &GameState, player: PlayerId) -> usize {
    state.players[player.index()].library.len()
}

// ---- Characteristics -----------------------------------------------------------

#[test]
fn c1c_cards_are_full_with_their_printed_characteristics() {
    let (w, u, r) = (ManaColor::W, ManaColor::U, ManaColor::R);
    let (b, g) = (ManaColor::B, ManaColor::G);
    let colored = |color: ManaColor| Pip::Colored(color);
    for (name, generic, x_count, pips, card_type, subtypes, colors) in [
        (
            "Dead // Gone",
            0,
            0,
            vec![colored(r)],
            CardType::Instant,
            vec![],
            vec![r],
        ),
        (
            "Delayed Blast Fireball",
            1,
            0,
            vec![colored(r), colored(r)],
            CardType::Instant,
            vec![],
            vec![r],
        ),
        (
            "Escape to the Wilds",
            3,
            0,
            vec![colored(r), colored(g)],
            CardType::Sorcery,
            vec![],
            vec![r, g],
        ),
        (
            "Expressive Iteration",
            0,
            0,
            vec![colored(u), colored(r)],
            CardType::Sorcery,
            vec![],
            vec![u, r],
        ),
        (
            "Fire Covenant",
            1,
            0,
            vec![colored(b), colored(r)],
            CardType::Instant,
            vec![],
            vec![b, r],
        ),
        (
            "Flashback",
            0,
            0,
            vec![colored(r)],
            CardType::Instant,
            vec![],
            vec![r],
        ),
        (
            "Impractical Joke",
            0,
            0,
            vec![colored(r)],
            CardType::Sorcery,
            vec![],
            vec![r],
        ),
        (
            "Pillage the Bog",
            0,
            0,
            vec![colored(b), colored(g)],
            CardType::Sorcery,
            vec![],
            vec![b, g],
        ),
        (
            "Vicious Rivalry",
            2,
            0,
            vec![colored(b), colored(g)],
            CardType::Sorcery,
            vec![],
            vec![b, g],
        ),
        (
            "Flame Slash",
            0,
            0,
            vec![colored(r)],
            CardType::Sorcery,
            vec![],
            vec![r],
        ),
        (
            "Kolaghan's Command",
            1,
            0,
            vec![colored(ManaColor::B), colored(r)],
            CardType::Instant,
            vec![],
            vec![ManaColor::B, r],
        ),
        (
            "Lingering Souls",
            2,
            0,
            vec![colored(w)],
            CardType::Sorcery,
            vec![],
            vec![w],
        ),
        (
            "Mine Collapse",
            3,
            0,
            vec![colored(r)],
            CardType::Instant,
            vec![],
            vec![r],
        ),
        (
            "No More Lies",
            0,
            0,
            vec![colored(w), colored(u)],
            CardType::Instant,
            vec![],
            vec![w, u],
        ),
        (
            "Sear",
            1,
            0,
            vec![colored(r)],
            CardType::Instant,
            vec![],
            vec![r],
        ),
        (
            "Tarfire",
            0,
            0,
            vec![colored(r)],
            CardType::Instant,
            vec![Subtype::Goblin],
            vec![r],
        ),
        (
            "Traumatic Critique",
            0,
            1,
            vec![colored(u), colored(r)],
            CardType::Instant,
            vec![],
            vec![u, r],
        ),
        (
            "Wheel of Fortune",
            2,
            0,
            vec![colored(r)],
            CardType::Sorcery,
            vec![],
            vec![r],
        ),
    ] {
        let card = def(name);
        assert_eq!(card.capability, CardCapability::Full, "{name}");
        assert!(card.is_executable(), "{name}");
        assert!(!card.is_token, "{name}");
        assert_eq!(card.cost.generic, generic, "{name}");
        assert_eq!(card.cost.x_count, x_count, "{name}");
        assert_eq!(card.cost.pips, pips.as_slice(), "{name}");
        if name == "Tarfire" {
            // A Kindred Instant (#716).
            assert_eq!(card.types, &[CardType::Kindred, card_type], "{name}");
        } else {
            assert_eq!(card.types, &[card_type], "{name}");
        }
        assert_eq!(card.subtypes, subtypes.as_slice(), "{name}");
        assert_eq!(card.colors.len(), colors.len(), "{name}");
        for color in colors {
            assert!(card.colors.contains(&color), "{name} is {color:?}");
        }
    }
    for name in C1C_CARDS {
        assert_eq!(def(name).capability, CardCapability::Full, "{name}");
        assert_eq!(
            def(name).alt_cost.is_some(),
            name == "Mine Collapse" || name == "Delayed Blast Fireball",
            "{name}"
        );
        assert_eq!(
            def(name).flashback.is_some(),
            name == "Lingering Souls",
            "{name}"
        );
        assert_eq!(
            def(name).plot_cost.is_some(),
            name == "Pillage the Bog",
            "{name}"
        );
        assert_eq!(
            def(name).adventure.is_some(),
            name == "Dead // Gone",
            "{name}"
        );
    }

    // Gone, the split card's second half: {2}{R}, an instant.
    let gone = def("Dead // Gone").adventure.as_ref().expect("Gone");
    assert_eq!(
        (gone.cost.generic, gone.cost.pips),
        (2, &[Pip::Colored(r)][..])
    );
    assert_eq!(gone.types, &[CardType::Instant]);

    // Delayed Blast Fireball: foretell {4}{R}{R} for the foretold card only,
    // and the foretell special action as its hand ability.
    let fireball = def("Delayed Blast Fireball");
    assert_eq!(
        fireball.alt_cost.expect("foretell cost").condition,
        AltCostCondition::ForetoldV1
    );
    assert_eq!(fireball.activated_abilities.len(), 1);

    // Pillage the Bog: Plot {1}{B}{G}.
    let plot = def("Pillage the Bog").plot_cost.expect("plot");
    assert_eq!(
        (plot.generic, plot.pips),
        (1, &[Pip::Colored(b), Pip::Colored(g)][..])
    );

    let spirit = def("White Flying Spirit Token");
    assert!(spirit.is_token);
    assert_eq!(spirit.types, &[CardType::Creature]);
    assert_eq!(spirit.subtypes, &[Subtype::Spirit]);
    assert_eq!(spirit.colors, &[ManaColor::W]);
    assert_eq!((spirit.power, spirit.toughness), (Some(1), Some(1)));
    assert!(spirit.keywords.has(Keywords::FLYING));
}

// ---- Flame Slash, Sear and Tarfire ----------------------------------------------

#[test]
fn flame_slash_deals_four_damage_to_a_creature_and_only_at_sorcery_speed() {
    let mut state = plains();
    let specter = put(&mut state, P1, "Hypnotic Specter", Zone::Battlefield);
    let wall = put(&mut state, P1, "Wall of Roots", Zone::Battlefield);
    let slash = put(&mut state, P0, "Flame Slash", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::R], 0);

    // Only creatures are legal targets: no players.
    let legal = cast_targets(&state, slash);
    assert!(legal.contains(&Target::Object(specter)));
    assert!(legal.contains(&Target::Object(wall)));
    assert!(!legal
        .iter()
        .any(|target| matches!(target, Target::Player(_))));

    cast(&mut state, slash, &[Target::Object(specter)]);
    settled(&mut state);
    assert_eq!(zone(&state, specter), Zone::Graveyard);
    assert_eq!(zone(&state, slash), Zone::Graveyard);
    assert_eq!((life(&state, P0), life(&state, P1)), (20, 20));

    // Four damage does not kill a 0/5.
    let slash = put(&mut state, P0, "Flame Slash", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::R], 0);
    cast(&mut state, slash, &[Target::Object(wall)]);
    settled(&mut state);
    assert_eq!(zone(&state, wall), Zone::Battlefield);
    assert_eq!(state.objects.get(wall).damage, 4);

    // A sorcery: not castable outside a main phase.
    let slash = put(&mut state, P0, "Flame Slash", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::R], 0);
    assert!(castable(&mut state, slash));
    state.step = Step::Upkeep;
    assert!(!castable(&mut state, slash));
}

#[test]
fn flame_slash_does_nothing_when_its_creature_is_gone() {
    let mut state = plains();
    let specter = put(&mut state, P1, "Hypnotic Specter", Zone::Battlefield);
    let slash = put(&mut state, P0, "Flame Slash", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::R], 0);
    cast(&mut state, slash, &[Target::Object(specter)]);
    assert!(matches!(
        next(&mut state),
        Decision::CastSpellOrPass { player: P0, .. }
    ));
    pass_priority(&mut state);
    // P1 kills its own Specter with a Bolt in response.
    let bolt = put(&mut state, P1, "Lightning Bolt", Zone::Hand);
    pool(&mut state, P1, &[ManaColor::R], 0);
    cast(&mut state, bolt, &[Target::Object(specter)]);
    settled(&mut state);
    assert_eq!(zone(&state, specter), Zone::Graveyard);
    assert_eq!(zone(&state, slash), Zone::Graveyard);
    assert_eq!((life(&state, P0), life(&state, P1)), (20, 20));
}

#[test]
fn sear_deals_four_to_a_creature_or_planeswalker_at_instant_speed() {
    let mut state = plains();
    let specter = put(&mut state, P1, "Hypnotic Specter", Zone::Battlefield);
    let karn = put(&mut state, P0, "Karn, the Great Creator", Zone::Hand);
    pool(&mut state, P0, &[], 4);
    cast(&mut state, karn, &[]);
    settled(&mut state);
    assert_eq!(loyalty(&state, karn), Some(5));

    let sear = put(&mut state, P0, "Sear", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::R], 1);
    // Creatures and planeswalkers, never players.
    let legal = cast_targets(&state, sear);
    assert!(legal.contains(&Target::Object(specter)));
    assert!(legal.contains(&Target::Object(karn)));
    assert!(!legal
        .iter()
        .any(|target| matches!(target, Target::Player(_))));

    // Four damage removes four loyalty from a planeswalker.
    cast(&mut state, sear, &[Target::Object(karn)]);
    settled(&mut state);
    assert_eq!(loyalty(&state, karn), Some(1));
    assert_eq!(zone(&state, sear), Zone::Graveyard);

    // At instant speed, outside a main phase, and it kills a creature.
    let sear = put(&mut state, P0, "Sear", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::R], 1);
    state.step = Step::Upkeep;
    cast(&mut state, sear, &[Target::Object(specter)]);
    settled(&mut state);
    assert_eq!(zone(&state, specter), Zone::Graveyard);
    assert_eq!((life(&state, P0), life(&state, P1)), (20, 20));
}

#[test]
fn sear_does_nothing_when_its_target_is_gone() {
    let mut state = plains();
    let specter = put(&mut state, P1, "Hypnotic Specter", Zone::Battlefield);
    let sear = put(&mut state, P0, "Sear", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::R], 1);
    cast(&mut state, sear, &[Target::Object(specter)]);
    pass_priority(&mut state);
    let bolt = put(&mut state, P1, "Lightning Bolt", Zone::Hand);
    pool(&mut state, P1, &[ManaColor::R], 0);
    cast(&mut state, bolt, &[Target::Object(specter)]);
    settled(&mut state);
    assert_eq!(zone(&state, specter), Zone::Graveyard);
    assert_eq!(zone(&state, sear), Zone::Graveyard);
}

#[test]
fn tarfire_deals_two_damage_to_any_target_at_instant_speed() {
    let mut state = plains();
    let specter = put(&mut state, P1, "Hypnotic Specter", Zone::Battlefield);
    let tarfire = put(&mut state, P0, "Tarfire", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::R], 0);
    // Any target: players and creatures.
    let legal = cast_targets(&state, tarfire);
    assert!(legal.contains(&Target::Player(P0)));
    assert!(legal.contains(&Target::Player(P1)));
    assert!(legal.contains(&Target::Object(specter)));

    state.step = Step::Upkeep;
    cast(&mut state, tarfire, &[Target::Player(P1)]);
    settled(&mut state);
    assert_eq!(life(&state, P1), 18);
    assert_eq!(zone(&state, tarfire), Zone::Graveyard);

    // Two damage kills a 2/2.
    let tarfire = put(&mut state, P0, "Tarfire", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::R], 0);
    cast(&mut state, tarfire, &[Target::Object(specter)]);
    settled(&mut state);
    assert_eq!(zone(&state, specter), Zone::Graveyard);

    // It can hit its own controller too.
    let tarfire = put(&mut state, P0, "Tarfire", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::R], 0);
    cast(&mut state, tarfire, &[Target::Player(P0)]);
    settled(&mut state);
    assert_eq!(life(&state, P0), 18);
}

#[test]
fn tarfire_does_nothing_when_its_creature_is_gone() {
    let mut state = plains();
    let specter = put(&mut state, P1, "Hypnotic Specter", Zone::Battlefield);
    let tarfire = put(&mut state, P0, "Tarfire", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::R], 0);
    cast(&mut state, tarfire, &[Target::Object(specter)]);
    pass_priority(&mut state);
    let bolt = put(&mut state, P1, "Lightning Bolt", Zone::Hand);
    pool(&mut state, P1, &[ManaColor::R], 0);
    cast(&mut state, bolt, &[Target::Object(specter)]);
    settled(&mut state);
    assert_eq!(zone(&state, specter), Zone::Graveyard);
    assert_eq!(zone(&state, tarfire), Zone::Graveyard);
    assert_eq!((life(&state, P0), life(&state, P1)), (20, 20));
}

// ---- Mine Collapse ---------------------------------------------------------------

#[test]
fn mine_collapse_deals_five_damage_to_a_creature_or_planeswalker() {
    let mut state = plains();
    let wall = put(&mut state, P1, "Wall of Roots", Zone::Battlefield);
    let karn = put(&mut state, P0, "Karn, the Great Creator", Zone::Hand);
    pool(&mut state, P0, &[], 4);
    cast(&mut state, karn, &[]);
    settled(&mut state);
    assert_eq!(loyalty(&state, karn), Some(5));

    // Hard cast for {3}{R}: not castable without the mana.
    let collapse = put(&mut state, P0, "Mine Collapse", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::R], 2);
    assert!(!castable(&mut state, collapse));
    pool(&mut state, P0, &[], 1);
    let legal = cast_targets(&state, collapse);
    assert!(legal.contains(&Target::Object(wall)));
    assert!(legal.contains(&Target::Object(karn)));
    assert!(!legal
        .iter()
        .any(|target| matches!(target, Target::Player(_))));

    // Five damage kills a 0/5.
    cast(&mut state, collapse, &[Target::Object(wall)]);
    settled(&mut state);
    assert_eq!(zone(&state, wall), Zone::Graveyard);
    assert_eq!(zone(&state, collapse), Zone::Graveyard);

    // And all of a planeswalker's loyalty, at instant speed.
    let collapse = put(&mut state, P0, "Mine Collapse", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::R], 3);
    state.step = Step::Upkeep;
    cast(&mut state, collapse, &[Target::Object(karn)]);
    settled(&mut state);
    assert_eq!(zone(&state, karn), Zone::Graveyard);
}

#[test]
fn mine_collapse_may_sacrifice_a_mountain_instead_of_its_cost_on_your_turn() {
    let mut state = plains();
    let wall = put(&mut state, P1, "Wall of Roots", Zone::Battlefield);
    let collapse = put(&mut state, P0, "Mine Collapse", Zone::Hand);
    // No Mountain: not castable without mana.
    let plains_land = put(&mut state, P0, "Plains", Zone::Battlefield);
    assert!(!castable(&mut state, collapse));

    // A Mountain (a basic or any land with the type) is the only candidate.
    let mountain = put(&mut state, P0, "Mountain", Zone::Battlefield);
    let island = put(&mut state, P0, "Volcanic Island", Zone::Battlefield);
    assert!(castable(&mut state, collapse));
    act(&mut state, Action::CastSpell(collapse));
    let mut offered = false;
    settle_with(&mut state, |_, decision| match decision {
        Decision::ChooseCastMode { options, .. } => {
            assert!(options.contains(&engine::CastMode::Alternative));
            Action::ChooseCastMode(engine::CastMode::Alternative)
        }
        Decision::ChooseCostTargets {
            cost_kind,
            candidates,
            ..
        } => {
            assert_eq!(cost_kind, engine::CostKind::SacrificeLands);
            assert!(candidates.contains(&mountain));
            assert!(candidates.contains(&island));
            assert!(!candidates.contains(&plains_land));
            offered = true;
            Action::ChooseCostTarget(mountain)
        }
        Decision::ChooseTargets { legal_targets, .. } => {
            assert!(legal_targets.contains(&Target::Object(wall)));
            Action::ChooseTarget(Target::Object(wall))
        }
        other => first_answer(other),
    });
    assert!(offered, "the Mountains were offered as the cost");
    assert_eq!(zone(&state, mountain), Zone::Graveyard);
    assert_eq!(zone(&state, island), Zone::Battlefield);
    assert_eq!(zone(&state, plains_land), Zone::Battlefield);
    assert_eq!(zone(&state, wall), Zone::Graveyard, "five damage");
    assert_eq!(zone(&state, collapse), Zone::Graveyard);
    assert_eq!(state.players[0].mana_pool, [0; 6], "no mana was spent");

    // A land that merely taps for red is not a Mountain.
    let mut state = plains();
    let collapse = put(&mut state, P0, "Mine Collapse", Zone::Hand);
    put(&mut state, P0, "Great Furnace", Zone::Battlefield);
    assert!(!castable(&mut state, collapse));
}

#[test]
fn mine_collapse_alternative_cost_is_only_offered_on_your_own_turn() {
    let mut state = plains();
    put(&mut state, P1, "Wall of Roots", Zone::Battlefield);
    let collapse = put(&mut state, P0, "Mine Collapse", Zone::Hand);
    let mountain = put(&mut state, P0, "Mountain", Zone::Battlefield);
    assert!(castable(&mut state, collapse), "your turn");

    // On the opponent's turn the Mountain does not pay for it.
    set_active(&mut state, P1, P0);
    assert!(!castable(&mut state, collapse), "opponent's turn");

    // With the mana, the printed cost is still available then, and the
    // Mountain is neither sacrificed nor offered.
    pool(&mut state, P0, &[ManaColor::R], 3);
    assert!(castable(&mut state, collapse));
    act(&mut state, Action::CastSpell(collapse));
    let mut offered_mode = false;
    settle_with(&mut state, |_, decision| match decision {
        Decision::ChooseCastMode { .. } => {
            offered_mode = true;
            Action::ChooseCastMode(engine::CastMode::Normal)
        }
        other => first_answer(other),
    });
    assert!(!offered_mode, "no choice of cost on another player's turn");
    assert_eq!(zone(&state, mountain), Zone::Battlefield);
}

// ---- Wheel of Fortune ------------------------------------------------------------

#[test]
fn wheel_of_fortune_makes_each_player_discard_their_hand_then_draw_seven() {
    let mut state = plains();
    let wheel = put(&mut state, P0, "Wheel of Fortune", Zone::Hand);
    let mine: Vec<ObjectId> = (0..2)
        .map(|_| put(&mut state, P0, "Plains", Zone::Hand))
        .collect();
    let theirs: Vec<ObjectId> = (0..4)
        .map(|_| put(&mut state, P1, "Mountain", Zone::Hand))
        .collect();
    pool(&mut state, P0, &[ManaColor::R], 2);
    cast(&mut state, wheel, &[]);
    settled(&mut state);

    for card in mine.into_iter().chain(theirs) {
        assert_eq!(zone(&state, card), Zone::Graveyard);
    }
    assert_eq!(zone(&state, wheel), Zone::Graveyard);
    assert_eq!(hand_len(&state, P0), 7);
    assert_eq!(hand_len(&state, P1), 7);
    assert_eq!(library_len(&state, P0), 13);
    assert_eq!(library_len(&state, P1), 13);
    assert_eq!(
        state.players[0].graveyard.len(),
        3,
        "two discards and Wheel"
    );
    assert_eq!(state.players[1].graveyard.len(), 4);
}

#[test]
fn wheel_of_fortune_draws_seven_for_a_player_with_an_empty_hand() {
    let mut state = plains();
    let wheel = put(&mut state, P0, "Wheel of Fortune", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::R], 2);
    cast(&mut state, wheel, &[]);
    settled(&mut state);
    assert_eq!(hand_len(&state, P0), 7);
    assert_eq!(hand_len(&state, P1), 7);
    assert_eq!(state.players[1].graveyard.len(), 0);
}

#[test]
fn wheel_of_fortune_ends_the_game_when_the_first_draw_wins_it() {
    // Both players would win on their draw from an empty library (Jace,
    // Wielder of Mysteries); the caster draws first and the game is over.
    let mut state = game(&[]);
    for player in [P0, P1] {
        let jace = put(&mut state, player, "Jace, Wielder of Mysteries", Zone::Hand);
        event::propose_and_commit(
            &mut state,
            ProposedEvent::zone_change(jace, Zone::Battlefield),
        );
    }
    let wheel = put(&mut state, P0, "Wheel of Fortune", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::R], 2);
    cast(&mut state, wheel, &[]);
    let mut over = None;
    for _ in 0..40 {
        match next(&mut state) {
            Decision::GameOver { winner } => {
                over = Some(winner);
                break;
            }
            Decision::CastSpellOrPass { .. } => act(&mut state, Action::Pass),
            other => act(&mut state, first_answer(other)),
        }
    }
    assert_eq!(over, Some(Some(P0)));
}

#[test]
fn wheel_of_fortune_draws_can_be_replaced_by_dredge() {
    let mut state = plains();
    let wheel = put(&mut state, P0, "Wheel of Fortune", Zone::Hand);
    let imp = put(&mut state, P1, "Stinkweed Imp", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::R], 2);
    cast(&mut state, wheel, &[]);
    // The Wheel discards the Imp, so its Dredge 5 may replace a draw.
    match settle(&mut state) {
        Some(Decision::ChooseEffectTargets {
            player,
            legal_targets,
            can_finish: true,
            ..
        }) => {
            assert_eq!(player, P1);
            assert_eq!(legal_targets, vec![Target::Object(imp)]);
            act(&mut state, Action::ChooseEffectTarget(Target::Object(imp)));
        }
        other => panic!("expected Dredge prompt for the discarded Stinkweed Imp, got {other:?}"),
    }
    settled(&mut state);
    assert_eq!(zone(&state, imp), Zone::Hand);
    assert_eq!(hand_len(&state, P1), 7, "the Imp and six draws");
    assert_eq!(hand_len(&state, P0), 7);
    assert_eq!(library_len(&state, P1), 9, "five milled, six drawn");
}

// ---- Lingering Souls -------------------------------------------------------------

#[test]
fn lingering_souls_makes_two_flying_spirits_and_has_flashback() {
    let mut state = plains();
    let souls = put(&mut state, P0, "Lingering Souls", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::W], 2);
    cast(&mut state, souls, &[]);
    settled(&mut state);
    let spirits = named(&state, P0, "White Flying Spirit Token");
    assert_eq!(spirits.len(), 2);
    for &spirit in &spirits {
        assert_eq!(power_toughness(&state, spirit), (1, 1));
        assert!(keyword(&state, spirit, Keywords::FLYING));
        assert!(state.objects.get(spirit).v4.is_token);
    }
    assert_eq!(zone(&state, souls), Zone::Graveyard);

    // Flashback {1}{B}: not without black mana.
    pool(&mut state, P0, &[ManaColor::R, ManaColor::R], 0);
    assert!(!castable(&mut state, souls));
    state.players[0].mana_pool = [0; 6];
    pool(&mut state, P0, &[ManaColor::B], 1);
    cast(&mut state, souls, &[]);
    settled(&mut state);
    assert_eq!(named(&state, P0, "White Flying Spirit Token").len(), 4);
    assert_eq!(zone(&state, souls), Zone::Exile, "flashback exiles it");
    assert!(!castable(&mut state, souls));
}

#[test]
fn lingering_souls_tokens_belong_to_the_caster_of_the_flashback() {
    let mut state = plains();
    let souls = put(&mut state, P1, "Lingering Souls", Zone::Graveyard);
    set_active(&mut state, P1, P1);
    pool(&mut state, P1, &[ManaColor::B], 1);
    cast(&mut state, souls, &[]);
    settled(&mut state);
    assert_eq!(named(&state, P1, "White Flying Spirit Token").len(), 2);
    assert_eq!(named(&state, P0, "White Flying Spirit Token").len(), 0);
    assert_eq!(zone(&state, souls), Zone::Exile);
}

// ---- No More Lies ----------------------------------------------------------------

#[test]
fn no_more_lies_exiles_a_spell_its_controller_cannot_pay_for() {
    let mut state = plains();
    let bolt = put(&mut state, P1, "Lightning Bolt", Zone::Hand);
    let lies = put(&mut state, P0, "No More Lies", Zone::Hand);
    pool(&mut state, P1, &[ManaColor::R], 0);
    opponent_casts(&mut state, bolt, &[Target::Player(P0)]);
    pool(&mut state, P0, &[ManaColor::W, ManaColor::U], 0);
    cast(&mut state, lies, &[Target::Object(bolt)]);
    settle_paying(&mut state, true);
    assert_eq!(
        zone(&state, bolt),
        Zone::Exile,
        "exiled, not in a graveyard"
    );
    assert_eq!(life(&state, P0), 20, "the Bolt was countered");
    assert_eq!(zone(&state, lies), Zone::Graveyard);
    assert!(state.players[1].graveyard.is_empty());
}

#[test]
fn no_more_lies_lets_its_controller_pay_three_to_keep_the_spell() {
    let mut state = plains();
    let bolt = put(&mut state, P1, "Lightning Bolt", Zone::Hand);
    let lies = put(&mut state, P0, "No More Lies", Zone::Hand);
    pool(&mut state, P1, &[ManaColor::R], 3);
    opponent_casts(&mut state, bolt, &[Target::Player(P0)]);
    pool(&mut state, P0, &[ManaColor::W, ManaColor::U], 0);
    cast(&mut state, lies, &[Target::Object(bolt)]);
    settle_paying(&mut state, true);
    assert_eq!(zone(&state, bolt), Zone::Graveyard, "paid, so it resolved");
    assert_eq!(life(&state, P0), 17);
    assert_eq!(state.players[1].mana_pool, [0; 6], "the {{3}} was paid");
}

#[test]
fn no_more_lies_exiles_the_spell_when_its_controller_declines_to_pay() {
    let mut state = plains();
    let bolt = put(&mut state, P1, "Lightning Bolt", Zone::Hand);
    let lies = put(&mut state, P0, "No More Lies", Zone::Hand);
    pool(&mut state, P1, &[ManaColor::R], 3);
    opponent_casts(&mut state, bolt, &[Target::Player(P0)]);
    pool(&mut state, P0, &[ManaColor::W, ManaColor::U], 0);
    cast(&mut state, lies, &[Target::Object(bolt)]);
    settle_paying(&mut state, false);
    assert_eq!(zone(&state, bolt), Zone::Exile);
    assert_eq!(life(&state, P0), 20);
}

#[test]
fn no_more_lies_counters_any_spell_and_a_flashback_spell_stays_exiled() {
    let mut state = plains();
    // A creature spell.
    let specter = put(&mut state, P1, "Hypnotic Specter", Zone::Hand);
    let lies = put(&mut state, P0, "No More Lies", Zone::Hand);
    pool(&mut state, P1, &[ManaColor::B, ManaColor::B], 1);
    opponent_casts(&mut state, specter, &[]);
    pool(&mut state, P0, &[ManaColor::W, ManaColor::U], 0);
    cast(&mut state, lies, &[Target::Object(specter)]);
    settle_paying(&mut state, true);
    assert_eq!(zone(&state, specter), Zone::Exile);

    // A spell cast with flashback is exiled either way.
    let mut state = plains();
    let souls = put(&mut state, P1, "Lingering Souls", Zone::Graveyard);
    let lies = put(&mut state, P0, "No More Lies", Zone::Hand);
    pool(&mut state, P1, &[ManaColor::B], 1);
    opponent_casts(&mut state, souls, &[]);
    pool(&mut state, P0, &[ManaColor::W, ManaColor::U], 0);
    cast(&mut state, lies, &[Target::Object(souls)]);
    settle_paying(&mut state, true);
    assert_eq!(zone(&state, souls), Zone::Exile);
    assert!(named(&state, P1, "White Flying Spirit Token").is_empty());
}

#[test]
fn no_more_lies_does_nothing_when_its_target_spell_is_already_gone() {
    let mut state = plains();
    let bolt = put(&mut state, P1, "Lightning Bolt", Zone::Hand);
    let lies = put(&mut state, P0, "No More Lies", Zone::Hand);
    let second = put(&mut state, P0, "No More Lies", Zone::Hand);
    pool(&mut state, P1, &[ManaColor::R], 0);
    opponent_casts(&mut state, bolt, &[Target::Player(P0)]);
    pool(
        &mut state,
        P0,
        &[ManaColor::W, ManaColor::U, ManaColor::W, ManaColor::U],
        0,
    );
    // The second No More Lies resolves first and exiles the Bolt; the first
    // then has no legal target and does nothing.
    cast(&mut state, lies, &[Target::Object(bolt)]);
    cast(&mut state, second, &[Target::Object(bolt)]);
    settle_paying(&mut state, true);
    assert_eq!(zone(&state, bolt), Zone::Exile);
    assert_eq!(zone(&state, lies), Zone::Graveyard);
    assert_eq!(zone(&state, second), Zone::Graveyard);
}

// ---- Traumatic Critique ----------------------------------------------------------

#[test]
fn traumatic_critique_deals_x_damage_then_draws_two_and_discards_one() {
    let mut state = plains();
    let critique = put(&mut state, P0, "Traumatic Critique", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::U, ManaColor::R], 3);
    cast_x(&mut state, critique, 3, &[Target::Player(P1)]);
    settle_first(&mut state);
    assert_eq!(life(&state, P1), 17);
    assert_eq!(hand_len(&state, P0), 1, "drew two, discarded one");
    assert_eq!(library_len(&state, P0), 18);
    // The critique and the discarded card.
    assert_eq!(state.players[0].graveyard.len(), 2);
    assert_eq!(
        state.players[0].mana_pool, [0; 6],
        "X, {{U}} and {{R}} paid"
    );
}

#[test]
fn lutri_copied_traumatic_critique_waits_for_its_own_discard_after_damage_and_draws() {
    let mut state = plains();
    let critique = put(&mut state, P0, "Traumatic Critique", Zone::Hand);
    let lutri = put(&mut state, P0, "Lutri, the Spellchaser", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::U, ManaColor::R], 3);
    cast_x(&mut state, critique, 3, &[Target::Player(P1)]);
    pool(&mut state, P0, &[ManaColor::U; 2], 1);
    cast(&mut state, lutri, &[]);
    assert!(matches!(
        settle(&mut state),
        Some(Decision::ChooseTargets { player: P0, legal_targets, .. })
            if legal_targets == [Target::Object(critique)]
    ));
    choose_target(&mut state, Target::Object(critique));
    assert!(matches!(
        settle(&mut state),
        Some(Decision::ChooseEffectOption { player: P0, source, .. }) if source == lutri
    ));
    act(&mut state, Action::ChooseEffectOption(0));
    let Some(Decision::Discard {
        player: P0,
        count: 1,
        choices,
    }) = settle(&mut state)
    else {
        panic!("the copy should wait for one discard");
    };
    assert_eq!(choices, state.players[0].hand);
    assert_eq!(choices.len(), 2);
    assert_eq!(life(&state, P1), 17);
    let [original, copy] = state.stack.as_slice() else {
        panic!("both spells must still be on the stack");
    };
    assert_eq!(original.source, critique);
    assert!(copy.is_copy);
    let copy_id = copy.v4.stack_item_id;
    assert!(state.engine.event_history.iter().any(|event| matches!(
        event,
        event::CommittedEvent::ResolutionDiscardWaitsV1 { stack_item_id, player: P0, .. }
            if *stack_item_id == copy_id
    )));

    let saved = serde_json::to_vec(&state).unwrap();
    for mutation in 0..4 {
        let mut invalid: GameState = serde_json::from_slice(&saved).unwrap();
        let discard = &mut invalid.engine.pending_discard;
        match mutation {
            0 => *discard = None,
            1 => discard.as_mut().unwrap().resume = engine::DiscardResume::None,
            2 => discard.as_mut().unwrap().count = 2,
            _ => {
                *discard = None;
                invalid
                    .engine
                    .pending_effect
                    .as_mut()
                    .unwrap()
                    .frames
                    .clear();
            }
        }
        let answer = if mutation == 2 {
            choices.clone()
        } else {
            vec![choices[0]]
        };
        assert!(engine::step(&mut invalid, Action::Discard(answer)).is_err());
        assert!(matches!(
            engine::advance_until_decision(&mut invalid),
            Decision::Halted {
                mechanic: engine::UnsupportedMechanic::InvalidEffectContinuation,
                ..
            }
        ));
        assert_eq!(invalid.players[0].hand, choices);
        assert_eq!(invalid.stack, state.stack);
    }

    let mut restored: GameState = serde_json::from_slice(&saved).unwrap();
    for branch in [&mut state, &mut restored] {
        act(branch, Action::Discard(vec![choices[0]]));
        priority(branch);
        assert_eq!(branch.stack.len(), 1);
        assert_eq!(branch.stack[0].source, critique);
        assert_eq!(branch.players[0].hand, [choices[1]]);
        assert_eq!(life(branch, P1), 17);
        let Some(Decision::Discard {
            player: P0,
            count: 1,
            choices: remaining,
        }) = settle(branch)
        else {
            panic!("the original should offer its own discard");
        };
        assert_eq!(remaining.len(), 3);
        act(branch, Action::Discard(vec![choices[1]]));
        settled(branch);
        assert_eq!(life(branch, P1), 14);
        assert_eq!(branch.players[0].draws_this_turn, 4);
        assert_eq!(
            branch.players[0].graveyard,
            [choices[0], choices[1], critique]
        );
    }
    assert_eq!(
        serde_json::to_value(&restored).unwrap(),
        serde_json::to_value(&state).unwrap()
    );
}

#[test]
fn traumatic_critique_with_x_zero_still_draws_and_discards() {
    let mut state = plains();
    let critique = put(&mut state, P0, "Traumatic Critique", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::U, ManaColor::R], 0);
    cast_x(&mut state, critique, 0, &[Target::Player(P1)]);
    settle_first(&mut state);
    assert_eq!(life(&state, P1), 20);
    assert_eq!(hand_len(&state, P0), 1);
    assert_eq!(state.players[0].graveyard.len(), 2);
}

#[test]
fn traumatic_critique_x_damage_hits_creatures_and_the_caster_chooses_the_discard() {
    let mut state = plains();
    let specter = put(&mut state, P1, "Hypnotic Specter", Zone::Battlefield);
    let keep = put(&mut state, P0, "Mountain", Zone::Hand);
    let critique = put(&mut state, P0, "Traumatic Critique", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::U, ManaColor::R], 2);
    cast_x(&mut state, critique, 2, &[Target::Object(specter)]);
    // The discard is the caster's choice among the hand, which holds the
    // Mountain and the two drawn Plains.
    let mut hand_at_discard = Vec::new();
    settle_with(&mut state, |_, decision| match decision {
        Decision::Discard {
            player,
            count,
            choices,
            ..
        } => {
            assert_eq!((player, count), (P0, 1));
            hand_at_discard = choices.clone();
            Action::Discard(vec![choices
                .into_iter()
                .find(|&card| card != keep)
                .unwrap()])
        }
        other => first_answer(other),
    });
    assert_eq!(
        zone(&state, specter),
        Zone::Graveyard,
        "two damage to a 2/2"
    );
    assert_eq!(hand_at_discard.len(), 3);
    assert!(hand_at_discard.contains(&keep));
    assert!(hand_contains(&state, P0, keep));
    assert_eq!(hand_len(&state, P0), 2);
}

#[test]
fn traumatic_critique_needs_red_and_blue_and_does_nothing_if_its_target_is_gone() {
    let mut state = plains();
    let critique = put(&mut state, P0, "Traumatic Critique", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::U], 0);
    assert!(!castable(&mut state, critique), "needs {{R}} as well");

    let specter = put(&mut state, P1, "Hypnotic Specter", Zone::Battlefield);
    pool(&mut state, P0, &[ManaColor::R], 2);
    cast_x(&mut state, critique, 2, &[Target::Object(specter)]);
    pass_priority(&mut state);
    let bolt = put(&mut state, P1, "Lightning Bolt", Zone::Hand);
    pool(&mut state, P1, &[ManaColor::R], 0);
    cast(&mut state, bolt, &[Target::Object(specter)]);
    settled(&mut state);
    assert_eq!(zone(&state, specter), Zone::Graveyard);
    // With its only target gone the whole spell is countered on resolution:
    // nothing is drawn or discarded.
    assert_eq!(hand_len(&state, P0), 0);
    assert_eq!(library_len(&state, P0), 20);
    assert_eq!(zone(&state, critique), Zone::Graveyard);
}

// ---- Kolaghan's Command ----------------------------------------------------------

/// The mode index of each pair of Kolaghan's Command's modes, in printed
/// order: return a creature card (A), discard (B), destroy an artifact (C),
/// 2 damage (D).
const KC_AB: u8 = 0;
const KC_AC: u8 = 1;
const KC_AD: u8 = 2;
const KC_BC: u8 = 3;
const KC_BD: u8 = 4;
const KC_CD: u8 = 5;

/// P0's hand holds Kolaghan's Command with {1}{B}{R} floating.
fn kolaghans_command_in_hand(state: &mut GameState) -> ObjectId {
    let command = put(state, P0, "Kolaghan's Command", Zone::Hand);
    pool(state, P0, &[ManaColor::B, ManaColor::R], 1);
    command
}

/// The modes offered when casting `spell`.
fn offered_modes(state: &GameState, spell: ObjectId) -> Vec<u8> {
    let mut probe = state.clone();
    act(&mut probe, Action::CastSpell(spell));
    match next(&mut probe) {
        Decision::ChooseSpellMode { legal_modes, .. } => legal_modes,
        // A single legal mode is chosen silently.
        Decision::ChooseTargets { .. } => {
            vec![probe
                .engine
                .pending_cast
                .as_ref()
                .and_then(|cast| cast.mode_chosen)
                .expect("a chosen mode")]
        }
        other => panic!("expected the mode choice, got {other:?}"),
    }
}

#[test]
fn kolaghans_command_returns_a_creature_card_and_makes_a_player_discard() {
    let mut state = plains();
    let specter = put(&mut state, P0, "Hypnotic Specter", Zone::Graveyard);
    let land = put(&mut state, P0, "Plains", Zone::Graveyard);
    put(&mut state, P1, "Mountain", Zone::Hand);
    put(&mut state, P1, "Island", Zone::Hand);
    let command = kolaghans_command_in_hand(&mut state);
    // Only creature cards of your own graveyard are legal for the first.
    assert!(offered_modes(&state, command).contains(&KC_AB));
    cast_mode(
        &mut state,
        command,
        KC_AB,
        &[Target::Object(specter), Target::Player(P1)],
    );
    settle_first(&mut state);
    assert!(hand_contains(&state, P0, specter));
    assert_eq!(zone(&state, land), Zone::Graveyard);
    assert_eq!(hand_len(&state, P1), 1, "P1 discarded a card");
    assert_eq!(state.players[1].graveyard.len(), 1);
    assert_eq!(zone(&state, command), Zone::Graveyard);
}

#[test]
fn kolaghans_command_returns_a_creature_card_and_destroys_an_artifact() {
    let mut state = plains();
    let specter = put(&mut state, P0, "Hypnotic Specter", Zone::Graveyard);
    let ring = put(&mut state, P1, "Sol Ring", Zone::Battlefield);
    let elves = put(&mut state, P1, "Llanowar Elves", Zone::Battlefield);
    let command = kolaghans_command_in_hand(&mut state);
    // The opponent's graveyard creature is not legal, nor is a non-artifact.
    let foe = put(&mut state, P1, "Hypnotic Specter", Zone::Graveyard);
    act(&mut state, Action::CastSpell(command));
    match next(&mut state) {
        Decision::ChooseSpellMode { legal_modes, .. } => {
            assert!(legal_modes.contains(&KC_AC));
            act(&mut state, Action::ChooseSpellMode(KC_AC));
        }
        other => panic!("{other:?}"),
    }
    match next(&mut state) {
        Decision::ChooseTargets { legal_targets, .. } => {
            assert!(legal_targets.contains(&Target::Object(specter)));
            assert!(!legal_targets.contains(&Target::Object(foe)));
            act(&mut state, Action::ChooseTarget(Target::Object(specter)));
        }
        other => panic!("{other:?}"),
    }
    match next(&mut state) {
        Decision::ChooseTargets { legal_targets, .. } => {
            assert!(legal_targets.contains(&Target::Object(ring)));
            assert!(!legal_targets.contains(&Target::Object(elves)));
            act(&mut state, Action::ChooseTarget(Target::Object(ring)));
        }
        other => panic!("{other:?}"),
    }
    settle_first(&mut state);
    assert!(hand_contains(&state, P0, specter));
    assert_eq!(zone(&state, ring), Zone::Graveyard);
    assert_eq!(zone(&state, elves), Zone::Battlefield);
}

#[test]
fn kolaghans_command_returns_a_creature_card_and_deals_two_to_any_target() {
    let mut state = plains();
    let specter = put(&mut state, P0, "Hypnotic Specter", Zone::Graveyard);
    let foe = put(&mut state, P1, "Hypnotic Specter", Zone::Battlefield);
    let command = kolaghans_command_in_hand(&mut state);
    cast_mode(
        &mut state,
        command,
        KC_AD,
        &[Target::Object(specter), Target::Object(foe)],
    );
    settle_first(&mut state);
    assert!(hand_contains(&state, P0, specter));
    assert_eq!(zone(&state, foe), Zone::Graveyard, "two damage to a 2/2");

    let mut state = plains();
    let specter = put(&mut state, P0, "Hypnotic Specter", Zone::Graveyard);
    let command = kolaghans_command_in_hand(&mut state);
    cast_mode(
        &mut state,
        command,
        KC_AD,
        &[Target::Object(specter), Target::Player(P1)],
    );
    settle_first(&mut state);
    assert!(hand_contains(&state, P0, specter));
    assert_eq!(life(&state, P1), 18);
}

#[test]
fn kolaghans_command_makes_a_player_discard_and_destroys_an_artifact() {
    let mut state = plains();
    let ring = put(&mut state, P1, "Sol Ring", Zone::Battlefield);
    put(&mut state, P1, "Mountain", Zone::Hand);
    put(&mut state, P1, "Island", Zone::Hand);
    let command = kolaghans_command_in_hand(&mut state);
    cast_mode(
        &mut state,
        command,
        KC_BC,
        &[Target::Player(P1), Target::Object(ring)],
    );
    settle_first(&mut state);
    assert_eq!(zone(&state, ring), Zone::Graveyard);
    assert_eq!(hand_len(&state, P1), 1);
}

#[test]
fn kolaghans_command_may_discard_and_damage_the_same_player() {
    let mut state = plains();
    put(&mut state, P1, "Mountain", Zone::Hand);
    let command = kolaghans_command_in_hand(&mut state);
    cast_mode(
        &mut state,
        command,
        KC_BD,
        &[Target::Player(P1), Target::Player(P1)],
    );
    settle_first(&mut state);
    assert_eq!(hand_len(&state, P1), 0);
    assert_eq!(life(&state, P1), 18);

    // Targeting yourself for the discard is allowed too: the caster chooses
    // nothing, the target player picks their own card.
    let mut state = plains();
    put(&mut state, P0, "Mountain", Zone::Hand);
    let command = kolaghans_command_in_hand(&mut state);
    cast_mode(
        &mut state,
        command,
        KC_BD,
        &[Target::Player(P0), Target::Player(P1)],
    );
    settle_first(&mut state);
    assert_eq!(hand_len(&state, P0), 0);
    assert_eq!(life(&state, P1), 18);
}

#[test]
fn kolaghans_command_resolves_its_modes_in_printed_order() {
    // The discard is printed before "destroy target artifact" and before the
    // damage: when the target player chooses their card, the later mode has
    // not happened yet.
    let mut state = plains();
    let ring = put(&mut state, P1, "Sol Ring", Zone::Battlefield);
    let mountain = put(&mut state, P1, "Mountain", Zone::Hand);
    let island = put(&mut state, P1, "Island", Zone::Hand);
    let command = kolaghans_command_in_hand(&mut state);
    cast_mode(
        &mut state,
        command,
        KC_BC,
        &[Target::Player(P1), Target::Object(ring)],
    );
    let choice = settle(&mut state).expect("the target player chooses a card");
    assert!(
        matches!(&choice, Decision::ChooseEffectTargets {
            player, legal_targets, .. }
            if *player == P1 && legal_targets.len() == 2
                && legal_targets.contains(&Target::Object(mountain))
                && legal_targets.contains(&Target::Object(island))),
        "{choice:?}"
    );
    assert_eq!(zone(&state, ring), Zone::Battlefield, "not destroyed yet");
    act(
        &mut state,
        Action::ChooseEffectTarget(Target::Object(island)),
    );
    settle_first(&mut state);
    assert_eq!(zone(&state, island), Zone::Graveyard);
    assert_eq!(zone(&state, mountain), Zone::Hand);
    assert_eq!(zone(&state, ring), Zone::Graveyard);

    let mut state = plains();
    put(&mut state, P1, "Mountain", Zone::Hand);
    put(&mut state, P1, "Island", Zone::Hand);
    let command = kolaghans_command_in_hand(&mut state);
    cast_mode(
        &mut state,
        command,
        KC_BD,
        &[Target::Player(P1), Target::Player(P1)],
    );
    let choice = settle(&mut state).expect("the target player chooses a card");
    assert!(matches!(&choice, Decision::ChooseEffectTargets { player, .. } if *player == P1));
    assert_eq!(life(&state, P1), 20, "not damaged yet");
    settle_first(&mut state);
    assert_eq!(hand_len(&state, P1), 1);
    assert_eq!(life(&state, P1), 18);

    // A creature card returned first is in hand when the same player
    // discards.
    let mut state = plains();
    let specter = put(&mut state, P0, "Hypnotic Specter", Zone::Graveyard);
    let command = kolaghans_command_in_hand(&mut state);
    cast_mode(
        &mut state,
        command,
        KC_AB,
        &[Target::Object(specter), Target::Player(P0)],
    );
    settle_first(&mut state);
    assert_eq!(
        zone(&state, specter),
        Zone::Graveyard,
        "returned, then discarded as the only card in hand"
    );
    assert_eq!(hand_len(&state, P0), 0);
}

#[test]
fn kolaghans_command_destroys_an_artifact_creature_and_hits_it_for_two() {
    let mut state = plains();
    let wurm = put(&mut state, P1, "Wurmcoil Engine", Zone::Battlefield);
    let ring = put(&mut state, P1, "Sol Ring", Zone::Battlefield);
    let command = kolaghans_command_in_hand(&mut state);
    cast_mode(
        &mut state,
        command,
        KC_CD,
        &[Target::Object(ring), Target::Object(wurm)],
    );
    settle_first(&mut state);
    assert_eq!(zone(&state, ring), Zone::Graveyard);
    assert_eq!(state.objects.get(wurm).damage, 2);

    // Each slot may name the same artifact creature.
    let mut state = plains();
    let wurm = put(&mut state, P1, "Wurmcoil Engine", Zone::Battlefield);
    let command = kolaghans_command_in_hand(&mut state);
    cast_mode(
        &mut state,
        command,
        KC_CD,
        &[Target::Object(wurm), Target::Object(wurm)],
    );
    settle_first(&mut state);
    assert_eq!(zone(&state, wurm), Zone::Graveyard);
}

#[test]
fn kolaghans_command_offers_only_the_pairs_it_can_target() {
    let mut state = plains();
    let command = kolaghans_command_in_hand(&mut state);
    // No creature card in your graveyard, no artifact: only discard and
    // damage, which need only players.
    assert_eq!(offered_modes(&state, command), vec![KC_BD]);

    put(&mut state, P1, "Sol Ring", Zone::Battlefield);
    let mut modes = offered_modes(&state, command);
    modes.sort_unstable();
    assert_eq!(modes, vec![KC_BC, KC_BD, KC_CD]);

    put(&mut state, P0, "Hypnotic Specter", Zone::Graveyard);
    let mut modes = offered_modes(&state, command);
    modes.sort_unstable();
    assert_eq!(modes, vec![KC_AB, KC_AC, KC_AD, KC_BC, KC_BD, KC_CD]);

    // Instant speed.
    state.step = Step::Upkeep;
    assert!(castable(&mut state, command));
}

#[test]
fn kolaghans_command_still_does_its_other_mode_when_one_target_is_gone() {
    // The artifact is destroyed in response: the discard still happens (each
    // chosen mode checks its own target on resolution).
    let mut state = plains();
    let ring = put(&mut state, P1, "Sol Ring", Zone::Battlefield);
    put(&mut state, P1, "Mountain", Zone::Hand);
    put(&mut state, P1, "Island", Zone::Hand);
    let command = kolaghans_command_in_hand(&mut state);
    cast_mode(
        &mut state,
        command,
        KC_BC,
        &[Target::Player(P1), Target::Object(ring)],
    );
    pass_priority(&mut state);
    let grudge = put(&mut state, P1, "Ancient Grudge", Zone::Hand);
    pool(&mut state, P1, &[ManaColor::R], 1);
    cast(&mut state, grudge, &[Target::Object(ring)]);
    settle_first(&mut state);
    assert_eq!(zone(&state, ring), Zone::Graveyard);
    assert_eq!(hand_len(&state, P1), 1, "the discard still happened");
}

#[test]
fn kolaghans_command_does_nothing_when_both_targets_are_gone() {
    let mut state = plains();
    let ring = put(&mut state, P1, "Sol Ring", Zone::Battlefield);
    let foe = put(&mut state, P1, "Hypnotic Specter", Zone::Battlefield);
    let command = kolaghans_command_in_hand(&mut state);
    cast_mode(
        &mut state,
        command,
        KC_CD,
        &[Target::Object(ring), Target::Object(foe)],
    );
    pass_priority(&mut state);
    let grudge = put(&mut state, P1, "Ancient Grudge", Zone::Hand);
    let bolt = put(&mut state, P1, "Lightning Bolt", Zone::Hand);
    pool(&mut state, P1, &[ManaColor::R, ManaColor::R], 1);
    cast(&mut state, grudge, &[Target::Object(ring)]);
    cast(&mut state, bolt, &[Target::Object(foe)]);
    settle_first(&mut state);
    assert_eq!(zone(&state, ring), Zone::Graveyard);
    assert_eq!(zone(&state, foe), Zone::Graveyard);
    assert_eq!(zone(&state, command), Zone::Graveyard);
}

// ---- Helpers of the second half --------------------------------------------------

const R: ManaColor = ManaColor::R;
const G: ManaColor = ManaColor::G;
const B: ManaColor = ManaColor::B;
const U: ManaColor = ManaColor::U;

/// Casts `spell`, choosing `targets` and then finishing an "up to" or "any
/// number of" target selection.
fn cast_picking(state: &mut GameState, spell: ObjectId, targets: &[Target]) {
    assert!(
        castable(state, spell),
        "{} not castable",
        state.objects.get(spell).name
    );
    act(state, Action::CastSpell(spell));
    for target in targets {
        choose_target(state, *target);
    }
    if let Decision::ChooseTargets {
        can_finish: true, ..
    } = next(state)
    {
        act(state, Action::FinishEffectSelection);
    }
    cast_finished(state);
}

/// Lets a cast whose last choice was made finish (costs paid, spell put on
/// the stack): its caster then holds priority.
fn cast_finished(state: &mut GameState) {
    assert!(
        matches!(next(state), Decision::CastSpellOrPass { .. }),
        "the cast completes"
    );
}

/// The lands `P0`'s priority window offers to play.
fn land_drops(state: &mut GameState) -> Vec<ObjectId> {
    match next(state) {
        Decision::CastSpellOrPass { land_drops, .. } => land_drops,
        other => panic!("expected priority, got {other:?}"),
    }
}

/// How many play permissions from exile `object` has.
fn permissions(state: &GameState, object: ObjectId) -> usize {
    state
        .engine
        .exile_play_permissions
        .iter()
        .filter(|permission| permission.object == object)
        .count()
}

/// Settles, answering each card selection with the next of `picks`.
fn settle_picking_cards(state: &mut GameState, picks: &[ObjectId]) {
    let mut picks = picks.to_vec();
    settle_with(state, |_, decision| match decision {
        Decision::ChooseEffectTargets {
            legal_targets,
            selected_count: 0,
            ..
        } if !picks.is_empty() => {
            let pick = picks.remove(0);
            assert!(
                legal_targets.contains(&Target::Object(pick)),
                "{pick:?} not in {legal_targets:?}"
            );
            Action::ChooseEffectTarget(Target::Object(pick))
        }
        Decision::ChooseEffectTargets {
            selected_count: 1, ..
        } => Action::FinishEffectSelection,
        other => first_answer(other),
    });
    assert!(picks.is_empty(), "unused picks {picks:?}");
}

/// Deals `amount` damage from `source` to `object`.
fn damage(state: &mut GameState, source: ObjectId, object: ObjectId, amount: i32) {
    event::propose_and_commit(
        state,
        ProposedEvent::damage(source, Target::Object(object), amount),
    );
}

/// Removes `object` from the game's zones it is in, to exile.
fn exile(state: &mut GameState, object: ObjectId) {
    event::propose_and_commit(state, ProposedEvent::zone_change(object, Zone::Exile));
}

/// Plays on to P0's next turn (through P1's whole turn), stopping in its
/// first main phase.
fn to_next_turn_of_p0(state: &mut GameState) {
    pass_until(state, |state| state.active_player == P1);
    pass_until(state, |state| {
        state.active_player == P0 && state.step == Step::Main1
    });
}

// ---- Dead // Gone ------------------------------------------------------------------

const DEAD: u8 = 0;
const GONE: u8 = 1;

#[test]
fn dead_deals_two_damage_to_a_creature_at_instant_speed() {
    let mut state = plains();
    let specter = put(&mut state, P1, "Hypnotic Specter", Zone::Battlefield);
    let wall = put(&mut state, P1, "Wall of Roots", Zone::Battlefield);
    let card = put(&mut state, P0, "Dead // Gone", Zone::Hand);
    pool(&mut state, P0, &[R], 0);

    // Only Dead is affordable, so its half is chosen without asking, and a
    // creature is its only kind of target.
    let legal = cast_targets(&state, card);
    assert!(legal.contains(&Target::Object(specter)));
    assert!(legal.contains(&Target::Object(wall)));
    assert!(!legal
        .iter()
        .any(|target| matches!(target, Target::Player(_))));
    state.step = Step::Upkeep;
    assert!(castable(&mut state, card), "an instant");
    state.step = Step::Main1;

    cast(&mut state, card, &[Target::Object(specter)]);
    settled(&mut state);
    assert_eq!(zone(&state, specter), Zone::Graveyard);
    assert_eq!(
        zone(&state, card),
        Zone::Graveyard,
        "a split card is not exiled"
    );
    assert_eq!((life(&state, P0), life(&state, P1)), (20, 20));

    // Two damage does not kill a 0/5.
    let card = put(&mut state, P0, "Dead // Gone", Zone::Hand);
    pool(&mut state, P0, &[R], 0);
    cast_mode(&mut state, card, DEAD, &[Target::Object(wall)]);
    settled(&mut state);
    assert_eq!(zone(&state, wall), Zone::Battlefield);
    assert_eq!(state.objects.get(wall).damage, 2);
}

#[test]
fn dead_does_nothing_when_its_creature_is_gone() {
    let mut state = plains();
    let specter = put(&mut state, P1, "Hypnotic Specter", Zone::Battlefield);
    let card = put(&mut state, P0, "Dead // Gone", Zone::Hand);
    pool(&mut state, P0, &[R], 0);
    cast(&mut state, card, &[Target::Object(specter)]);
    cast_finished(&mut state);
    exile(&mut state, specter);
    settled(&mut state);
    assert_eq!(zone(&state, card), Zone::Graveyard);
    assert_eq!((life(&state, P0), life(&state, P1)), (20, 20));
}

#[test]
fn gone_returns_a_creature_you_dont_control_to_its_owners_hand() {
    let mut state = plains();
    let mine = put(&mut state, P0, "Wall of Roots", Zone::Battlefield);
    let foe = put(&mut state, P1, "Hypnotic Specter", Zone::Battlefield);
    let card = put(&mut state, P0, "Dead // Gone", Zone::Hand);
    pool(&mut state, P0, &[R], 2);
    assert!(castable(&mut state, card));
    act(&mut state, Action::CastSpell(card));
    match next(&mut state) {
        Decision::ChooseSpellMode { legal_modes, .. } => {
            assert!(legal_modes.contains(&DEAD) && legal_modes.contains(&GONE));
        }
        other => panic!("expected the half to cast, got {other:?}"),
    }
    act(&mut state, Action::ChooseSpellMode(GONE));
    match next(&mut state) {
        Decision::ChooseTargets { legal_targets, .. } => {
            assert!(legal_targets.contains(&Target::Object(foe)));
            assert!(
                !legal_targets.contains(&Target::Object(mine)),
                "a creature you control is not a target"
            );
            assert!(!legal_targets
                .iter()
                .any(|target| matches!(target, Target::Player(_))));
        }
        other => panic!("expected targets, got {other:?}"),
    }
    act(&mut state, Action::ChooseTarget(Target::Object(foe)));
    settled(&mut state);
    assert_eq!(zone(&state, foe), Zone::Hand);
    assert!(hand_contains(&state, P1, foe), "its owner's hand");
    assert_eq!(zone(&state, mine), Zone::Battlefield);
    assert_eq!(
        zone(&state, card),
        Zone::Graveyard,
        "a split card is not exiled"
    );
    assert_eq!(state.players[0].mana_pool, [0; 6], "{{2}}{{R}} paid");
}

#[test]
fn gone_does_nothing_when_its_creature_is_gone_and_needs_all_three_mana() {
    // {R}{1} pays for Dead only: no half is asked for, and it is Dead's.
    let mut state = plains();
    put(&mut state, P1, "Hypnotic Specter", Zone::Battlefield);
    let card = put(&mut state, P0, "Dead // Gone", Zone::Hand);
    pool(&mut state, P0, &[R], 1);
    act(&mut state, Action::CastSpell(card));
    assert!(
        matches!(next(&mut state), Decision::ChooseTargets { .. }),
        "only Dead is affordable"
    );

    let mut state = plains();
    let foe = put(&mut state, P1, "Hypnotic Specter", Zone::Battlefield);
    let card = put(&mut state, P0, "Dead // Gone", Zone::Hand);
    pool(&mut state, P0, &[R], 2);
    cast_mode(&mut state, card, GONE, &[Target::Object(foe)]);
    cast_finished(&mut state);
    exile(&mut state, foe);
    settled(&mut state);
    assert_eq!(zone(&state, card), Zone::Graveyard);
    assert_eq!(zone(&state, foe), Zone::Exile);
}

// ---- Delayed Blast Fireball --------------------------------------------------------

#[test]
fn delayed_blast_fireball_deals_two_to_each_opponent_and_each_creature_they_control() {
    let mut state = plains();
    let mine = put(&mut state, P0, "Wall of Roots", Zone::Battlefield);
    let specter = put(&mut state, P1, "Hypnotic Specter", Zone::Battlefield);
    let wall = put(&mut state, P1, "Wall of Roots", Zone::Battlefield);
    let fireball = put(&mut state, P0, "Delayed Blast Fireball", Zone::Hand);
    pool(&mut state, P0, &[R, R], 1);
    cast(&mut state, fireball, &[]);
    settled(&mut state);
    assert_eq!((life(&state, P0), life(&state, P1)), (20, 18));
    assert_eq!(zone(&state, specter), Zone::Graveyard);
    assert_eq!(zone(&state, wall), Zone::Battlefield);
    assert_eq!(state.objects.get(wall).damage, 2);
    assert_eq!(
        state.objects.get(mine).damage,
        0,
        "its own creatures are safe"
    );
    assert_eq!(zone(&state, fireball), Zone::Graveyard);
}

#[test]
fn delayed_blast_fireball_foretold_and_cast_from_exile_deals_five() {
    let mut state = plains();
    let mine = put(&mut state, P0, "Hypnotic Specter", Zone::Battlefield);
    let specter = put(&mut state, P1, "Hypnotic Specter", Zone::Battlefield);
    let wall = put(&mut state, P1, "Wall of Roots", Zone::Battlefield);
    let fireball = put(&mut state, P0, "Delayed Blast Fireball", Zone::Hand);
    pool(&mut state, P0, &[], 1);
    assert!(
        !activatable(&mut state, fireball, 0),
        "foretelling costs {{2}}"
    );
    pool(&mut state, P0, &[], 1);
    act(&mut state, Action::ActivateAbility(fireball, 0));
    assert!(state.stack.is_empty(), "a special action");
    assert_eq!(zone(&state, fireball), Zone::Exile);
    assert_eq!(
        state
            .objects
            .get(fireball)
            .v4
            .face_down_v1
            .map(|f| f.lookers),
        Some(1)
    );
    pool(&mut state, P0, &[R, R], 4);
    assert!(
        !castable(&mut state, fireball),
        "not the turn it was foretold"
    );

    // P0's next turn: castable for {4}{R}{R}, never for its mana cost.
    to_next_turn_of_p0(&mut state);
    pool(&mut state, P0, &[R, R], 1);
    assert!(
        !castable(&mut state, fireball),
        "{{4}}{{R}}{{R}} is not yet paid"
    );
    pool(&mut state, P0, &[], 3);
    cast(&mut state, fireball, &[]);
    settled(&mut state);
    assert_eq!((life(&state, P0), life(&state, P1)), (20, 15));
    assert_eq!(zone(&state, specter), Zone::Graveyard);
    assert_eq!(
        zone(&state, wall),
        Zone::Graveyard,
        "five damage kills a 0/5"
    );
    assert_eq!(state.objects.get(mine).damage, 0);
    assert_eq!(zone(&state, fireball), Zone::Graveyard);
}

#[test]
fn delayed_blast_fireball_is_foretold_only_during_its_owners_turn() {
    let mut state = plains();
    let fireball = put(&mut state, P1, "Delayed Blast Fireball", Zone::Hand);
    pool(&mut state, P1, &[], 2);
    pass_until(&mut state, |state| state.priority_player == P1);
    let (_, abilities) = priority(&mut state);
    assert!(!abilities.contains(&(fireball, 0)));
}

// ---- Flashback -----------------------------------------------------------------------

#[test]
fn flashback_lets_an_instant_or_sorcery_be_cast_from_the_graveyard_for_its_mana_cost() {
    let mut state = plains();
    let bolt = put(&mut state, P0, "Lightning Bolt", Zone::Graveyard);
    put(&mut state, P0, "Hypnotic Specter", Zone::Graveyard);
    put(&mut state, P1, "Lightning Bolt", Zone::Graveyard);
    let flashback = put(&mut state, P0, "Flashback", Zone::Hand);
    pool(&mut state, P0, &[R], 0);

    // Only an instant or sorcery card in your own graveyard.
    assert_eq!(cast_targets(&state, flashback), vec![Target::Object(bolt)]);
    assert!(!castable(&mut state, bolt), "no flashback yet");
    cast(&mut state, flashback, &[Target::Object(bolt)]);
    settled(&mut state);
    assert_eq!(zone(&state, flashback), Zone::Graveyard);
    assert!(!castable(&mut state, bolt), "{{R}} is not in the pool");

    // The flashback cost is its mana cost, {R}; then it is exiled.
    pool(&mut state, P0, &[R], 0);
    cast(&mut state, bolt, &[Target::Player(P1)]);
    settled(&mut state);
    assert_eq!(life(&state, P1), 17);
    assert_eq!(zone(&state, bolt), Zone::Exile, "flashback exiles it");
}

#[test]
fn flashback_costs_a_larger_mana_cost_in_full_and_lasts_only_this_turn() {
    let mut state = plains();
    let wheel = put(&mut state, P0, "Wheel of Fortune", Zone::Graveyard);
    let bolt = put(&mut state, P0, "Lightning Bolt", Zone::Graveyard);
    let flashback = put(&mut state, P0, "Flashback", Zone::Hand);
    pool(&mut state, P0, &[R], 0);
    cast(&mut state, flashback, &[Target::Object(wheel)]);
    settled(&mut state);
    pool(&mut state, P0, &[R], 0);
    assert!(
        !castable(&mut state, wheel),
        "{{2}}{{R}} is its flashback cost"
    );
    pool(&mut state, P0, &[], 2);
    assert!(castable(&mut state, wheel));
    assert!(
        !castable(&mut state, bolt),
        "only the targeted card gains flashback"
    );

    // Next turn the grant is gone.
    state.players[0].mana_pool = [0; 6];
    to_next_turn_of_p0(&mut state);
    pool(&mut state, P0, &[R], 2);
    assert!(!castable(&mut state, wheel), "until end of turn only");
    assert_eq!(zone(&state, wheel), Zone::Graveyard);
}

#[test]
fn flashback_does_nothing_when_its_card_is_gone() {
    let mut state = plains();
    let bolt = put(&mut state, P0, "Lightning Bolt", Zone::Graveyard);
    let flashback = put(&mut state, P0, "Flashback", Zone::Hand);
    pool(&mut state, P0, &[R], 0);
    cast(&mut state, flashback, &[Target::Object(bolt)]);
    cast_finished(&mut state);
    exile(&mut state, bolt);
    settled(&mut state);
    pool(&mut state, P0, &[R], 0);
    assert_eq!(zone(&state, flashback), Zone::Graveyard);
    assert!(!castable(&mut state, bolt), "it is in exile, not castable");
}

// ---- Impractical Joke ----------------------------------------------------------------

#[test]
fn impractical_joke_deals_three_damage_to_a_creature_or_planeswalker() {
    let mut state = plains();
    let specter = put(&mut state, P1, "Hypnotic Specter", Zone::Battlefield);
    let wall = put(&mut state, P1, "Wall of Roots", Zone::Battlefield);
    let karn = put(&mut state, P0, "Karn, the Great Creator", Zone::Hand);
    pool(&mut state, P0, &[], 4);
    cast(&mut state, karn, &[]);
    settled(&mut state);
    assert_eq!(loyalty(&state, karn), Some(5));

    let joke = put(&mut state, P0, "Impractical Joke", Zone::Hand);
    pool(&mut state, P0, &[R], 0);
    let legal = cast_targets(&state, joke);
    for target in [specter, wall, karn] {
        assert!(legal.contains(&Target::Object(target)), "{target:?}");
    }
    assert!(!legal
        .iter()
        .any(|target| matches!(target, Target::Player(_))));
    cast_picking(&mut state, joke, &[Target::Object(specter)]);
    settled(&mut state);
    assert_eq!(zone(&state, specter), Zone::Graveyard);
    assert_eq!(zone(&state, joke), Zone::Graveyard);

    let joke = put(&mut state, P0, "Impractical Joke", Zone::Hand);
    pool(&mut state, P0, &[R], 0);
    cast_picking(&mut state, joke, &[Target::Object(karn)]);
    settled(&mut state);
    assert_eq!(loyalty(&state, karn), Some(2));

    // Three damage does not kill a 0/5; a sorcery.
    let joke = put(&mut state, P0, "Impractical Joke", Zone::Hand);
    pool(&mut state, P0, &[R], 0);
    cast_picking(&mut state, joke, &[Target::Object(wall)]);
    settled(&mut state);
    assert_eq!(zone(&state, wall), Zone::Battlefield);
    assert_eq!(state.objects.get(wall).damage, 3);
    let joke = put(&mut state, P0, "Impractical Joke", Zone::Hand);
    pool(&mut state, P0, &[R], 0);
    state.step = Step::Upkeep;
    assert!(!castable(&mut state, joke));
}

#[test]
fn impractical_joke_may_have_no_target_and_still_stops_prevention() {
    let mut state = plains();
    let mother = put(&mut state, P0, "Mother of Runes", Zone::Battlefield);
    let elves = put(&mut state, P0, "Llanowar Elves", Zone::Battlefield);
    let pup = put(&mut state, P1, "Jackal Pup", Zone::Battlefield);
    activate(&mut state, mother, 0, &[Target::Object(elves)]);
    settle_option(&mut state, 3);
    damage(&mut state, pup, elves, 1);
    assert_eq!(
        state.objects.get(elves).damage,
        0,
        "protection from red prevents the damage"
    );

    // No target: "up to one". Damage can't be prevented this turn.
    let joke = put(&mut state, P0, "Impractical Joke", Zone::Hand);
    pool(&mut state, P0, &[R], 0);
    // A creature with protection from red is not a legal target either.
    assert!(!cast_targets(&state, joke).contains(&Target::Object(elves)));
    cast_picking(&mut state, joke, &[]);
    settled(&mut state);
    assert_eq!(zone(&state, joke), Zone::Graveyard);
    damage(&mut state, pup, elves, 1);
    assert_eq!(
        state.objects.get(elves).damage,
        1,
        "protection no longer prevents it this turn"
    );
}

#[test]
fn impractical_joke_with_its_target_gone_does_not_stop_prevention() {
    let mut state = plains();
    let mother = put(&mut state, P0, "Mother of Runes", Zone::Battlefield);
    let elves = put(&mut state, P0, "Llanowar Elves", Zone::Battlefield);
    let pup = put(&mut state, P1, "Jackal Pup", Zone::Battlefield);
    let other = put(&mut state, P1, "Jackal Pup", Zone::Battlefield);
    activate(&mut state, mother, 0, &[Target::Object(elves)]);
    settle_option(&mut state, 3);
    let joke = put(&mut state, P0, "Impractical Joke", Zone::Hand);
    pool(&mut state, P0, &[R], 0);
    cast_picking(&mut state, joke, &[Target::Object(pup)]);
    exile(&mut state, pup);
    settled(&mut state);
    assert_eq!(zone(&state, joke), Zone::Graveyard);
    damage(&mut state, other, elves, 1);
    assert_eq!(
        state.objects.get(elves).damage,
        0,
        "a Joke with no legal target never resolves"
    );
}

#[test]
fn impractical_joke_stops_a_fog_from_preventing_combat_damage_this_turn() {
    for joke_first in [false, true] {
        let mut state = plains();
        let pup = put(&mut state, P0, "Jackal Pup", Zone::Battlefield);
        let fog = put(&mut state, P1, "Fog", Zone::Hand);
        if joke_first {
            let joke = put(&mut state, P0, "Impractical Joke", Zone::Hand);
            pool(&mut state, P0, &[R], 0);
            cast_picking(&mut state, joke, &[]);
            settled(&mut state);
        }
        // Mana for the Fog comes from a land: a mana pool empties between
        // steps.
        put(&mut state, P1, "Forest", Zone::Battlefield);
        let mut fogged = false;
        attack_with(&mut state, vec![pup], |_, decision| match decision {
            Decision::CastSpellOrPass {
                player: P1,
                castable_spells,
                ..
            } if !fogged && castable_spells.contains(&fog) => {
                fogged = true;
                Some(Action::CastSpell(fog))
            }
            _ => None,
        });
        assert!(fogged, "Fog was cast");
        assert_eq!(
            life(&state, P1),
            if joke_first { 18 } else { 20 },
            "Joke first: {joke_first}"
        );
    }
}

// ---- Escape to the Wilds -------------------------------------------------------------

fn escape_library() -> GameState {
    let mut library = vec![
        "Mountain",
        "Forest",
        "Lightning Bolt",
        "Wall of Roots",
        "Plains",
    ];
    library.extend(["Island"; 15]);
    game(&library)
}

#[test]
fn escape_to_the_wilds_exiles_five_and_allows_an_additional_land_this_turn() {
    let mut state = escape_library();
    let top = state.players[0].library[..5].to_vec();
    let (mountain, forest, bolt, wall, plains_card) = (top[0], top[1], top[2], top[3], top[4]);
    let hand_land = put(&mut state, P0, "Swamp", Zone::Hand);
    let escape = put(&mut state, P0, "Escape to the Wilds", Zone::Hand);
    pool(&mut state, P0, &[R, G], 3);
    cast(&mut state, escape, &[]);
    settled(&mut state);
    for card in &top {
        assert_eq!(zone(&state, *card), Zone::Exile);
    }
    assert_eq!(library_len(&state, P0), 15);
    assert_eq!(zone(&state, escape), Zone::Graveyard);

    // One land from the hand, one exiled land: two this turn, never three.
    let drops = land_drops(&mut state);
    assert!(drops.contains(&hand_land) && drops.contains(&mountain));
    assert!(drops.contains(&forest) && drops.contains(&plains_card));
    act(&mut state, Action::PlayLand(hand_land));
    settled(&mut state);
    let drops = land_drops(&mut state);
    assert!(drops.contains(&mountain), "an additional land play");
    act(&mut state, Action::PlayLand(mountain));
    settled(&mut state);
    assert!(
        land_drops(&mut state).is_empty(),
        "only one additional land"
    );
    assert_eq!(zone(&state, mountain), Zone::Battlefield);

    // The exiled spells are cast this turn for their costs.
    pool(&mut state, P0, &[R], 0);
    cast(&mut state, bolt, &[Target::Player(P1)]);
    settled(&mut state);
    assert_eq!(life(&state, P1), 17);
    assert_eq!(zone(&state, bolt), Zone::Graveyard);

    // Next turn: only the ordinary land play, still the exiled cards.
    to_next_turn_of_p0(&mut state);
    assert_eq!(permissions(&state, wall), 1);
    let drops = land_drops(&mut state);
    assert!(drops.contains(&forest) && drops.contains(&plains_card));
    act(&mut state, Action::PlayLand(forest));
    settled(&mut state);
    assert!(
        land_drops(&mut state).is_empty(),
        "the additional land play was for one turn"
    );
    pool(&mut state, P0, &[G], 1);
    cast(&mut state, wall, &[]);
    settled(&mut state);
    assert_eq!(zone(&state, wall), Zone::Battlefield);
}

#[test]
fn escape_to_the_wilds_cards_may_be_played_until_the_end_of_your_next_turn() {
    let mut state = escape_library();
    let top = state.players[0].library[..5].to_vec();
    let bolt = top[2];
    let escape = put(&mut state, P0, "Escape to the Wilds", Zone::Hand);
    pool(&mut state, P0, &[R, G], 3);
    cast(&mut state, escape, &[]);
    settled(&mut state);
    assert_eq!(permissions(&state, bolt), 1);

    pass_until(&mut state, |state| state.active_player == P1);
    assert_eq!(permissions(&state, bolt), 1, "through the opponent's turn");
    pass_until(&mut state, |state| {
        state.active_player == P0 && state.step == Step::Main1
    });
    assert_eq!(permissions(&state, bolt), 1, "through your next turn");
    pass_until(&mut state, |state| state.active_player == P1);
    assert_eq!(permissions(&state, bolt), 0, "gone after your next turn");
    assert_eq!(zone(&state, bolt), Zone::Exile);
}

#[test]
fn escape_to_the_wilds_exiles_fewer_cards_from_a_short_library() {
    let mut state = game(&["Mountain", "Forest"]);
    let escape = put(&mut state, P0, "Escape to the Wilds", Zone::Hand);
    pool(&mut state, P0, &[R, G], 3);
    cast(&mut state, escape, &[]);
    settled(&mut state);
    assert_eq!(library_len(&state, P0), 0);
    assert_eq!(life(&state, P0), 20);
}

// ---- Expressive Iteration ------------------------------------------------------------

#[test]
fn expressive_iteration_puts_one_in_hand_one_on_the_bottom_and_exiles_one_playable_this_turn() {
    let mut state = game(&[
        "Mountain",
        "Lightning Bolt",
        "Island",
        "Plains",
        "Plains",
        "Plains",
    ]);
    let top = state.players[0].library[..3].to_vec();
    let (mountain, bolt, island) = (top[0], top[1], top[2]);
    let spell = put(&mut state, P0, "Expressive Iteration", Zone::Hand);
    pool(&mut state, P0, &[U, R], 0);
    cast(&mut state, spell, &[]);
    settle_picking_cards(&mut state, &[bolt, island]);
    assert!(hand_contains(&state, P0, bolt));
    assert_eq!(zone(&state, island), Zone::Library);
    assert_eq!(
        state.players[0].library.last(),
        Some(&island),
        "on the bottom"
    );
    assert_eq!(library_len(&state, P0), 4);
    assert_eq!(zone(&state, mountain), Zone::Exile);
    assert_eq!(zone(&state, spell), Zone::Graveyard);

    // The exiled land may be played this turn.
    assert!(land_drops(&mut state).contains(&mountain));
    act(&mut state, Action::PlayLand(mountain));
    settled(&mut state);
    assert_eq!(zone(&state, mountain), Zone::Battlefield);
}

#[test]
fn expressive_iteration_exiled_spell_is_cast_this_turn_only() {
    let mut state = game(&[
        "Mountain",
        "Lightning Bolt",
        "Wall of Roots",
        "Plains",
        "Plains",
        "Plains",
    ]);
    let top = state.players[0].library[..3].to_vec();
    let (mountain, bolt, wall) = (top[0], top[1], top[2]);
    let spell = put(&mut state, P0, "Expressive Iteration", Zone::Hand);
    pool(&mut state, P0, &[U, R], 0);
    cast(&mut state, spell, &[]);
    settle_picking_cards(&mut state, &[mountain, bolt]);
    assert!(hand_contains(&state, P0, mountain));
    assert_eq!(state.players[0].library.last(), Some(&bolt));
    assert_eq!(zone(&state, wall), Zone::Exile);

    // Cast from exile for its mana cost, {1}{G}.
    assert!(!castable(&mut state, wall), "no mana");
    pool(&mut state, P0, &[G], 1);
    cast(&mut state, wall, &[]);
    settled(&mut state);
    assert_eq!(zone(&state, wall), Zone::Battlefield);

    // An exiled card not played is lost with the turn.
    let mut state = game(&[
        "Mountain",
        "Lightning Bolt",
        "Wall of Roots",
        "Plains",
        "Plains",
        "Plains",
    ]);
    let top = state.players[0].library[..3].to_vec();
    let spell = put(&mut state, P0, "Expressive Iteration", Zone::Hand);
    pool(&mut state, P0, &[U, R], 0);
    cast(&mut state, spell, &[]);
    settle_picking_cards(&mut state, &[top[0], top[1]]);
    assert_eq!(permissions(&state, top[2]), 1);
    to_next_turn_of_p0(&mut state);
    assert_eq!(permissions(&state, top[2]), 0);
    assert_eq!(zone(&state, top[2]), Zone::Exile);
}

#[test]
fn expressive_iteration_with_fewer_than_three_cards() {
    // Two cards: one to the hand, the other to the bottom, none exiled.
    let mut state = game(&["Mountain", "Island"]);
    let top = state.players[0].library.clone();
    let spell = put(&mut state, P0, "Expressive Iteration", Zone::Hand);
    pool(&mut state, P0, &[U, R], 0);
    cast(&mut state, spell, &[]);
    settle_picking_cards(&mut state, &[top[1]]);
    assert!(hand_contains(&state, P0, top[1]));
    assert_eq!(state.players[0].library, vec![top[0]]);
    assert!(state.exile.is_empty());

    // One card: it goes to the hand.
    let mut state = game(&["Mountain"]);
    let top = state.players[0].library.clone();
    let spell = put(&mut state, P0, "Expressive Iteration", Zone::Hand);
    pool(&mut state, P0, &[U, R], 0);
    cast(&mut state, spell, &[]);
    settle_first(&mut state);
    assert!(hand_contains(&state, P0, top[0]));
    assert_eq!(library_len(&state, P0), 0);
}

// ---- Fire Covenant -------------------------------------------------------------------

#[test]
fn fire_covenant_pays_life_and_divides_that_much_damage_among_creatures() {
    let mut state = plains();
    let specter = put(&mut state, P1, "Hypnotic Specter", Zone::Battlefield);
    let elves = put(&mut state, P1, "Llanowar Elves", Zone::Battlefield);
    let wall = put(&mut state, P1, "Wall of Roots", Zone::Battlefield);
    let mine = put(&mut state, P0, "Jackal Pup", Zone::Battlefield);
    let covenant = put(&mut state, P0, "Fire Covenant", Zone::Hand);
    pool(&mut state, P0, &[B, R], 1);

    // Any creature, either side, never a player.
    let legal = cast_targets(&state, covenant);
    for creature in [specter, elves, wall, mine] {
        assert!(legal.contains(&Target::Object(creature)));
    }
    assert!(!legal
        .iter()
        .any(|target| matches!(target, Target::Player(_))));

    // X is the number of damage assigned: 2 + 2 + 1.
    let picks = [specter, specter, elves, elves, wall].map(Target::Object);
    cast_picking(&mut state, covenant, &picks);
    assert_eq!(life(&state, P0), 15, "pay X life as the spell is cast");
    assert_eq!(state.stack.len(), 1);
    settled(&mut state);
    assert_eq!(zone(&state, specter), Zone::Graveyard);
    assert_eq!(zone(&state, elves), Zone::Graveyard);
    assert_eq!(zone(&state, wall), Zone::Battlefield);
    assert_eq!(state.objects.get(wall).damage, 1);
    assert_eq!(state.objects.get(mine).damage, 0);
    assert_eq!(life(&state, P1), 20);
    assert_eq!(zone(&state, covenant), Zone::Graveyard);
}

#[test]
fn fire_covenant_may_hit_one_creature_with_all_of_it_or_none() {
    let mut state = plains();
    let wall = put(&mut state, P1, "Wall of Roots", Zone::Battlefield);
    let covenant = put(&mut state, P0, "Fire Covenant", Zone::Hand);
    pool(&mut state, P0, &[B, R], 1);
    let picks = [wall; 5].map(Target::Object);
    cast_picking(&mut state, covenant, &picks);
    assert_eq!(life(&state, P0), 15);
    settled(&mut state);
    assert_eq!(zone(&state, wall), Zone::Graveyard, "5 damage kills a 0/5");

    // Any number includes none: X is zero and no life is paid.
    let survivor = put(&mut state, P1, "Hypnotic Specter", Zone::Battlefield);
    let covenant = put(&mut state, P0, "Fire Covenant", Zone::Hand);
    pool(&mut state, P0, &[B, R], 1);
    cast_picking(&mut state, covenant, &[]);
    assert_eq!(life(&state, P0), 15);
    settled(&mut state);
    assert_eq!(zone(&state, covenant), Zone::Graveyard);
    assert_eq!(state.objects.get(survivor).damage, 0);
}

#[test]
fn fire_covenant_cannot_pay_more_life_than_the_caster_has() {
    let mut state = plains();
    let wall = put(&mut state, P1, "Wall of Roots", Zone::Battlefield);
    state.players[0].life = 3;
    let covenant = put(&mut state, P0, "Fire Covenant", Zone::Hand);
    pool(&mut state, P0, &[B, R], 1);
    act(&mut state, Action::CastSpell(covenant));
    for _ in 0..3 {
        match next(&mut state) {
            Decision::ChooseTargets { legal_targets, .. } => {
                assert!(legal_targets.contains(&Target::Object(wall)));
            }
            other => panic!("expected another pick, got {other:?}"),
        }
        act(&mut state, Action::ChooseTarget(Target::Object(wall)));
    }
    // Three life, three picks: no fourth.
    if let Decision::ChooseTargets {
        legal_targets,
        can_finish,
        ..
    } = next(&mut state)
    {
        assert!(legal_targets.is_empty(), "{legal_targets:?}");
        assert!(can_finish);
    }
}

#[test]
fn fire_covenant_deals_the_rest_when_one_target_is_gone() {
    let mut state = plains();
    let specter = put(&mut state, P1, "Hypnotic Specter", Zone::Battlefield);
    let elves = put(&mut state, P1, "Llanowar Elves", Zone::Battlefield);
    let covenant = put(&mut state, P0, "Fire Covenant", Zone::Hand);
    pool(&mut state, P0, &[B, R], 1);
    cast_picking(
        &mut state,
        covenant,
        &[Target::Object(specter), Target::Object(elves)],
    );
    exile(&mut state, elves);
    settled(&mut state);
    assert_eq!(life(&state, P0), 18, "the life was paid anyway");
    assert_eq!(state.objects.get(specter).damage, 1);

    // Every target gone: nothing happens.
    let covenant = put(&mut state, P0, "Fire Covenant", Zone::Hand);
    pool(&mut state, P0, &[B, R], 1);
    cast_picking(&mut state, covenant, &[Target::Object(specter)]);
    exile(&mut state, specter);
    settled(&mut state);
    assert_eq!(life(&state, P0), 17);
    assert_eq!(zone(&state, covenant), Zone::Graveyard);
}

// ---- Pillage the Bog -----------------------------------------------------------------

fn pillage_library() -> GameState {
    let mut library = vec![
        "Mountain",
        "Island",
        "Swamp",
        "Forest",
        "Lightning Bolt",
        "Plains",
    ];
    library.extend(["Plains"; 14]);
    game(&library)
}

#[test]
fn pillage_the_bog_looks_at_twice_your_lands_takes_one_and_buries_the_rest() {
    let mut state = pillage_library();
    put(&mut state, P0, "Plains", Zone::Battlefield);
    put(&mut state, P0, "Plains", Zone::Battlefield);
    put(&mut state, P1, "Plains", Zone::Battlefield);
    let top = state.players[0].library[..6].to_vec();
    let pillage = put(&mut state, P0, "Pillage the Bog", Zone::Hand);
    pool(&mut state, P0, &[B, G], 0);
    cast(&mut state, pillage, &[]);
    // X is 4: the top four, of which the third goes to the hand.
    settle_picking_cards(&mut state, &[top[2]]);
    assert!(hand_contains(&state, P0, top[2]));
    assert_eq!(library_len(&state, P0), 19);
    assert_eq!(
        state.players[0].library[0], top[4],
        "the fifth card is on top"
    );
    let mut bottom = state.players[0]
        .library
        .iter()
        .rev()
        .take(3)
        .copied()
        .collect::<Vec<_>>();
    bottom.sort();
    let mut expected = vec![top[0], top[1], top[3]];
    expected.sort();
    assert_eq!(bottom, expected, "the rest on the bottom, in some order");
    assert_eq!(zone(&state, pillage), Zone::Graveyard);
}

#[test]
fn pillage_the_bog_with_no_lands_looks_at_nothing() {
    let mut state = pillage_library();
    let top = state.players[0].library[..2].to_vec();
    let pillage = put(&mut state, P0, "Pillage the Bog", Zone::Hand);
    pool(&mut state, P0, &[B, G], 0);
    cast(&mut state, pillage, &[]);
    settled(&mut state);
    assert_eq!(hand_len(&state, P0), 0);
    assert_eq!(library_len(&state, P0), 20);
    assert_eq!(state.players[0].library[..2], top[..]);
}

#[test]
fn pillage_the_bog_in_a_short_library_looks_at_every_card() {
    let mut state = game(&["Mountain", "Island", "Swamp"]);
    put(&mut state, P0, "Plains", Zone::Battlefield);
    put(&mut state, P0, "Plains", Zone::Battlefield);
    put(&mut state, P0, "Plains", Zone::Battlefield);
    let top = state.players[0].library.clone();
    let pillage = put(&mut state, P0, "Pillage the Bog", Zone::Hand);
    pool(&mut state, P0, &[B, G], 0);
    cast(&mut state, pillage, &[]);
    settle_picking_cards(&mut state, &[top[1]]);
    assert!(hand_contains(&state, P0, top[1]));
    assert_eq!(library_len(&state, P0), 2);
}

#[test]
fn pillage_the_bog_can_be_plotted_and_cast_for_free_on_a_later_turn() {
    let mut state = pillage_library();
    put(&mut state, P0, "Plains", Zone::Battlefield);
    let pillage = put(&mut state, P0, "Pillage the Bog", Zone::Hand);
    pool(&mut state, P0, &[B, G], 1);
    match next(&mut state) {
        Decision::CastSpellOrPass { plot_actions, .. } => {
            assert!(plot_actions.contains(&pillage), "Plot {{1}}{{B}}{{G}}");
        }
        other => panic!("expected priority, got {other:?}"),
    }
    act(&mut state, Action::PlotSpell(pillage));
    assert_eq!(zone(&state, pillage), Zone::Exile);
    assert_eq!(state.players[0].mana_pool, [0; 6], "{{1}}{{B}}{{G}} paid");
    assert!(
        !castable(&mut state, pillage),
        "not the turn it was plotted"
    );

    to_next_turn_of_p0(&mut state);
    assert_eq!(state.players[0].mana_pool, [0; 6]);
    assert!(castable(&mut state, pillage), "free on a later turn");
    let looked = state.players[0].library[..2].to_vec();
    cast(&mut state, pillage, &[]);
    settle_picking_cards(&mut state, &[looked[1]]);
    assert!(hand_contains(&state, P0, looked[1]));
    assert_eq!(zone(&state, pillage), Zone::Graveyard);
}

// ---- Vicious Rivalry -------------------------------------------------------------------

#[test]
fn vicious_rivalry_pays_x_life_and_destroys_artifacts_and_creatures_with_that_mana_value_or_less() {
    let mut state = plains();
    let my_ring = put(&mut state, P0, "Sol Ring", Zone::Battlefield);
    let my_wall = put(&mut state, P0, "Wall of Roots", Zone::Battlefield);
    let pup = put(&mut state, P1, "Jackal Pup", Zone::Battlefield);
    let elves = put(&mut state, P1, "Llanowar Elves", Zone::Battlefield);
    let specter = put(&mut state, P1, "Hypnotic Specter", Zone::Battlefield);
    let land = put(&mut state, P1, "Plains", Zone::Battlefield);
    let rivalry = put(&mut state, P0, "Vicious Rivalry", Zone::Hand);
    pool(&mut state, P0, &[B, G], 2);
    cast_x(&mut state, rivalry, 2, &[]);
    assert_eq!(life(&state, P0), 18, "pay X life as the spell is cast");
    settled(&mut state);
    for destroyed in [my_ring, my_wall, pup, elves] {
        assert_eq!(zone(&state, destroyed), Zone::Graveyard, "{destroyed:?}");
    }
    assert_eq!(zone(&state, specter), Zone::Battlefield, "mana value 3");
    assert_eq!(
        zone(&state, land),
        Zone::Battlefield,
        "not an artifact or creature"
    );
    assert_eq!(zone(&state, rivalry), Zone::Graveyard);
}

#[test]
fn vicious_rivalry_with_x_zero_destroys_only_mana_value_zero_permanents() {
    let mut state = plains();
    let spirit = token(&mut state, P1, "White Flying Spirit Token");
    let marit_lage = token(&mut state, P1, "Marit Lage Token");
    let pup = put(&mut state, P1, "Jackal Pup", Zone::Battlefield);
    let rivalry = put(&mut state, P0, "Vicious Rivalry", Zone::Hand);
    pool(&mut state, P0, &[B, G], 2);
    cast_x(&mut state, rivalry, 0, &[]);
    assert_eq!(life(&state, P0), 20, "no life for X = 0");
    settled(&mut state);
    assert_eq!(zone(&state, spirit), Zone::Graveyard);
    assert_eq!(
        zone(&state, marit_lage),
        Zone::Battlefield,
        "indestructible"
    );
    assert_eq!(zone(&state, pup), Zone::Battlefield, "mana value 1");
}

#[test]
fn vicious_rivalry_cannot_announce_more_x_than_its_casters_life() {
    let mut state = plains();
    state.players[0].life = 3;
    let rivalry = put(&mut state, P0, "Vicious Rivalry", Zone::Hand);
    pool(&mut state, P0, &[B, G], 9);
    assert!(castable(&mut state, rivalry));
    act(&mut state, Action::CastSpell(rivalry));
    match next(&mut state) {
        Decision::ChooseEffectOption { option_count, .. } => {
            assert_eq!(option_count, 4, "X from 0 to 3");
        }
        other => panic!("expected the X announcement, got {other:?}"),
    }
    act(&mut state, Action::ChooseEffectOption(2));
    cast_finished(&mut state);
    assert_eq!(life(&state, P0), 1, "X = 2 of 3 life");
    settled(&mut state);
}

#[test]
fn vicious_rivalry_is_a_sorcery() {
    let mut state = plains();
    let rivalry = put(&mut state, P0, "Vicious Rivalry", Zone::Hand);
    pool(&mut state, P0, &[B, G], 2);
    assert!(castable(&mut state, rivalry));
    state.step = Step::Upkeep;
    assert!(!castable(&mut state, rivalry));
}

// ---- Public-session consumer games --------------------------------------------------

/// The casts of this wave's cards seen in the observed actions.
#[derive(Default)]
struct C1cEvents {
    casts: std::collections::BTreeMap<&'static str, usize>,
}

impl C1cEvents {
    fn observe(&mut self, _decision: &Value, action: &Value) {
        let semantic = &action["semantic"];
        let Some(card_id) = semantic["source"]["card_db_id"].as_u64() else {
            return;
        };
        let name = CARD_DEFS[card_id as usize].name;
        if semantic["action_kind"].as_str() != Some("cast_spell") {
            return;
        }
        if let Some(card) = C1C_CARDS.iter().find(|card| **card == name) {
            *self.casts.entry(*card).or_default() += 1;
        }
    }
}

#[test]
fn c1c_decks_finish_and_replay_through_public_sessions_both_seats() {
    let burn_and_souls = deck(&[
        ("Plateau", 4),
        ("Badlands", 3),
        ("Scrubland", 3),
        ("Mountain", 5),
        ("Plains", 3),
        ("Swamp", 2),
        ("Flame Slash", 3),
        ("Sear", 3),
        ("Tarfire", 3),
        ("Wheel of Fortune", 3),
        ("Lingering Souls", 4),
        ("Mine Collapse", 3),
        ("Kolaghan's Command", 4),
        ("Sol Ring", 3),
        ("Jackal Pup", 6),
        ("Hypnotic Specter", 4),
        ("Mother of Runes", 3),
    ]);
    let izzet_control = deck(&[
        ("Volcanic Island", 4),
        ("Tundra", 3),
        ("Island", 5),
        ("Mountain", 5),
        ("Plains", 3),
        ("No More Lies", 4),
        ("Traumatic Critique", 4),
        ("Lightning Bolt", 4),
        ("Mana Leak", 3),
        ("Jackal Pup", 6),
        ("Mother of Runes", 5),
    ]);

    let jund_rivalry = deck(&[
        ("Badlands", 4),
        ("Bayou", 4),
        ("Taiga", 4),
        ("Swamp", 1),
        ("Forest", 1),
        ("Mountain", 2),
        ("Pillage the Bog", 4),
        ("Vicious Rivalry", 4),
        ("Fire Covenant", 4),
        ("Escape to the Wilds", 4),
        ("Impractical Joke", 4),
        ("Dead // Gone", 4),
        ("Delayed Blast Fireball", 4),
        ("Jackal Pup", 4),
        ("Goblin Piledriver", 4),
        ("Hypnotic Specter", 2),
        ("Sol Ring", 2),
    ]);
    let izzet_iteration = deck(&[
        ("Volcanic Island", 4),
        ("Island", 4),
        ("Mountain", 6),
        ("Expressive Iteration", 4),
        ("Flashback", 4),
        ("Lightning Bolt", 4),
        ("Tarfire", 3),
        ("Mana Leak", 3),
        ("Jackal Pup", 4),
        ("Goblin Piledriver", 4),
        ("Sol Ring", 3),
    ]);

    let mut totals = C1cEvents::default();
    let mut games = Vec::new();
    for (pair, first_seed) in [
        (
            [burn_and_souls.clone(), izzet_control.clone()],
            0x4331_4300_u64,
        ),
        ([izzet_control, burn_and_souls], 0x4331_4310),
        ([jund_rivalry.clone(), izzet_iteration.clone()], 0x4331_4320),
        ([izzet_iteration, jund_rivalry], 0x4331_4330),
    ] {
        for seed in first_seed..first_seed + 3 {
            for policy in [Policy::Ranked, Policy::Random(seed + 0x100)] {
                games.push((pair.clone(), seed, policy));
            }
        }
    }
    // The games run on worker threads (`in_parallel`); the totals add their
    // casts in this loop's order.
    let casts = in_parallel(&games, |(pair, seed, policy)| {
        let mut events = C1cEvents::default();
        let game = play_observed(
            pair.clone(),
            None,
            *seed,
            *policy,
            &mut |decision, action| events.observe(decision, action),
        );
        let replay = play_observed(pair.clone(), None, *seed, *policy, &mut |_, _| {});
        assert_eq!(
            game.transcript_sha256, replay.transcript_sha256,
            "seed={seed} policy={policy:?}"
        );
        events.casts
    });
    for game_casts in casts {
        for (card, count) in game_casts {
            *totals.casts.entry(card).or_default() += count;
        }
    }

    for card in C1C_CARDS {
        assert!(
            totals.casts.get(card).copied().unwrap_or(0) > 0,
            "{card} never cast"
        );
    }
}

mod cast_x_routes {
    use super::*;
    use mtg_kernel::engine::{
        FreeCastV1, PlayOrCast, PlayPermission, PlayPermissionExpiry, UnsupportedMechanic,
    };

    fn free_exile(state: &mut GameState, name: &str) -> ObjectId {
        let object = put(state, P0, name, Zone::Exile);
        state.engine.exile_play_permissions.push(PlayPermission {
            object,
            holder: P0,
            zone_change_generation: state.objects.get(object).zone_change_count,
            play_or_cast: PlayOrCast::Cast,
            expiry: PlayPermissionExpiry::EndOfTurn,
            without_mana_cost: FreeCastV1(true),
            any_mana_type: Default::default(),
        });
        object
    }

    fn restore(state: &GameState) -> GameState {
        serde_json::from_slice(&serde_json::to_vec(state).unwrap()).unwrap()
    }

    fn assert_refused(state: &GameState, spell: ObjectId) {
        let mut state = restore(state);
        for _ in 0..3 {
            match engine::advance_until_decision(&mut state) {
                Decision::Halted {
                    mechanic: UnsupportedMechanic::InvalidEffectContinuation,
                    source,
                } => {
                    assert_eq!(source, spell);
                    return;
                }
                Decision::CastSpellOrPass { .. } => act(&mut state, Action::Pass),
                other => panic!("forged X produced {other:?}"),
            }
        }
        panic!("forged spell resolved");
    }

    fn forge_final_x(state: &GameState, spell: ObjectId, x: u16) {
        let mut forged = restore(state);
        let item = &mut forged.stack.last_mut().unwrap().v4;
        item.x_value = x;
        item.source_contract
            .as_mut()
            .unwrap()
            .finalized_cast_binding
            .as_mut()
            .unwrap()
            .x_value = x;
        forged
            .objects
            .get_mut(spell)
            .v4
            .finalized_cast_binding
            .as_mut()
            .unwrap()
            .x_value = x;
        assert_refused(&forged, spell);
    }

    #[test]
    fn fixed_two_mana_route_rejects_a_restored_positive_mana_x() {
        let mut state = plains();
        let spell = put(&mut state, P0, "Walking Ballista", Zone::Battlefield);
        state.objects.get_mut(spell).counters.plus1_plus1 = 1;
        let aang = put(&mut state, P0, "Aang, Swift Savior", Zone::Hand);
        pool(&mut state, P0, &[ManaColor::W, ManaColor::U], 1);
        cast(&mut state, aang, &[]);
        settle_choosing(&mut state, spell);
        assert_eq!(zone(&state, spell), Zone::Exile);
        pool(&mut state, P0, &[], 6);
        cast(&mut state, spell, &[]);
        cast_finished(&mut state);
        assert_eq!(state.stack.last().unwrap().v4.x_value, 0);
        assert_eq!(mana(&state, P0, ManaColor::C), 4);
        forge_final_x(&state, spell, 2);
        settled(&mut state);
        assert_eq!(zone(&state, spell), Zone::Graveyard);
    }

    #[test]
    fn free_deluge_pays_three_and_rejects_a_different_paid_x() {
        let mut state = plains();
        let creature = put(&mut state, P0, "Annoyed Altisaur", Zone::Battlefield);
        let spell = free_exile(&mut state, "Toxic Deluge");
        assert!(castable(&mut state, spell));
        act(&mut state, Action::CastSpell(spell));
        assert!(matches!(
            next(&mut state),
            Decision::ChooseEffectOption {
                option_count: 21,
                ..
            }
        ));
        let mut state = restore(&state);
        act(&mut state, Action::ChooseEffectOption(3));
        cast_finished(&mut state);
        assert_eq!(life(&state, P0), 17);
        assert_eq!(state.stack.last().unwrap().v4.x_value, 3);
        forge_final_x(&state, spell, 4);
        let mut forged = restore(&state);
        let loss = forged
            .engine
            .event_history
            .iter_mut()
            .find_map(|event| match event {
                event::CommittedEvent::LifeLoss { player: P0, amount } => Some(amount),
                _ => None,
            })
            .unwrap();
        *loss = 2;
        assert_refused(&forged, spell);
        let mut state = restore(&state);
        settled(&mut state);
        assert_eq!(power_toughness(&state, creature), (3, 2));
    }

    #[test]
    fn citadel_reserves_life_for_both_costs() {
        let mut state = plains();
        state.players[0].life = 6;
        put(&mut state, P0, "Bolas's Citadel", Zone::Battlefield);
        let spell = put(&mut state, P0, "Toxic Deluge", Zone::Library);
        act(&mut state, Action::CastSpell(spell));
        assert!(matches!(
            next(&mut state),
            Decision::ChooseEffectOption {
                option_count: 4,
                ..
            }
        ));
        act(&mut state, Action::ChooseEffectOption(2));
        cast_finished(&mut state);
        assert_eq!(life(&state, P0), 1);
    }

    #[test]
    fn free_covenant_pays_for_the_division() {
        let mut state = plains();
        let specter = put(&mut state, P1, "Hypnotic Specter", Zone::Battlefield);
        let wall = put(&mut state, P1, "Wall of Roots", Zone::Battlefield);
        let spell = free_exile(&mut state, "Fire Covenant");
        cast_picking(
            &mut state,
            spell,
            &[specter, wall, specter].map(Target::Object),
        );
        assert_eq!(life(&state, P0), 17);
        assert_eq!(state.stack.last().unwrap().v4.x_value, 3);
        settled(&mut state);
        assert_eq!(zone(&state, specter), Zone::Graveyard);
        assert_eq!(state.objects.get(wall).damage, 1);
    }

    #[test]
    fn library_division_reserves_the_route_payment_before_each_target() {
        let mut state = plains();
        state.players[0].life = 4;
        put(&mut state, P0, "Bolas's Citadel", Zone::Battlefield);
        let wall = put(&mut state, P1, "Wall of Roots", Zone::Battlefield);
        let spell = put(&mut state, P0, "Fire Covenant", Zone::Library);
        act(&mut state, Action::CastSpell(spell));
        choose_target(&mut state, Target::Object(wall));
        assert!(
            matches!(next(&mut state), Decision::ChooseTargets { legal_targets, can_finish: true, .. } if legal_targets.is_empty())
        );
        act(&mut state, Action::FinishEffectSelection);
        // The route costs three life and the single assigned point costs one.
        let _ = engine::advance_until_decision(&mut state);
        assert_eq!(life(&state, P0), 0);
        assert_eq!(state.stack.last().unwrap().v4.x_value, 1);
    }

    #[test]
    fn mana_x_fixed_at_zero_before_targets_from_library_or_free_exile() {
        for citadel in [true, false] {
            let mut state = plains();
            let spell = if citadel {
                put(&mut state, P0, "Bolas's Citadel", Zone::Battlefield);
                put(&mut state, P0, "Mind Twist", Zone::Library)
            } else {
                free_exile(&mut state, "Mind Twist")
            };
            let hand = put(&mut state, P1, "Island", Zone::Hand);
            act(&mut state, Action::CastSpell(spell));
            let mut state = restore(&state);
            let mut forged = restore(&state);
            forged.engine.pending_cast.as_mut().unwrap().x_value = Some(1);
            assert_refused(&forged, spell);
            choose_target(&mut state, Target::Player(P1));
            cast_finished(&mut state);
            assert_eq!(state.stack.last().unwrap().v4.x_value, 0);
            assert_eq!(life(&state, P0), if citadel { 19 } else { 20 });
            forge_final_x(&state, spell, 1);
            settled(&mut state);
            assert_eq!(zone(&state, hand), Zone::Hand);
        }
    }

    #[test]
    fn citadel_pest_infestation_offers_zero_targets_and_charges_one_life() {
        let mut state = plains();
        put(&mut state, P0, "Bolas's Citadel", Zone::Battlefield);
        let ring = put(&mut state, P1, "Sol Ring", Zone::Battlefield);
        let spell = put(&mut state, P0, "Pest Infestation", Zone::Library);
        act(&mut state, Action::CastSpell(spell));
        if let Decision::ChooseTargets {
            legal_targets,
            can_finish,
            ..
        } = next(&mut state)
        {
            assert!(legal_targets.is_empty() && can_finish);
            act(&mut state, Action::FinishEffectSelection);
        }
        cast_finished(&mut state);
        assert!(state.stack.last().unwrap().targets.is_empty());
        assert_eq!(life(&state, P0), 19);
        settled(&mut state);
        assert_eq!(zone(&state, ring), Zone::Battlefield);
        assert_eq!(state.players[0].battlefield.len(), 1);
    }

    fn set_final_x(state: &mut GameState, spell: ObjectId, x: u16) {
        let item = &mut state.stack.last_mut().unwrap().v4;
        item.x_value = x;
        item.source_contract
            .as_mut()
            .unwrap()
            .finalized_cast_binding
            .as_mut()
            .unwrap()
            .x_value = x;
        state
            .objects
            .get_mut(spell)
            .v4
            .finalized_cast_binding
            .as_mut()
            .unwrap()
            .x_value = x;
    }

    #[test]
    fn forged_cast_life_x_rejects_earlier_or_mismatched_life_loss() {
        let mut state = plains();
        event::propose_and_commit(&mut state, ProposedEvent::life_loss(P0, 1));
        let earlier_loss = state
            .engine
            .event_history
            .iter()
            .position(|e| {
                matches!(
                    e,
                    event::CommittedEvent::LifeLoss {
                        player: P0,
                        amount: 1
                    }
                )
            })
            .unwrap() as u64;
        // Put an unrelated event between the earlier loss and this cast.
        let dummy = put(&mut state, P0, "Sol Ring", Zone::Battlefield);
        event::propose_and_commit(&mut state, ProposedEvent::tap(dummy));
        let spell = free_exile(&mut state, "Toxic Deluge");
        act(&mut state, Action::CastSpell(spell));
        act(&mut state, Action::ChooseEffectOption(0));
        cast_finished(&mut state);
        assert_eq!(life(&state, P0), 19);

        // Forgery A: cite earlier 1-life loss to claim X = 5.
        let mut forged = restore(&state);
        set_final_x(&mut forged, spell, 5);
        let receipt = forged
            .engine
            .event_history
            .iter_mut()
            .find_map(|e| match e {
                event::CommittedEvent::CastLifeXPaidV1 {
                    spell: s,
                    amount,
                    loss,
                    ..
                } if *s == spell => Some((amount, loss)),
                _ => None,
            })
            .unwrap();
        *receipt.0 = 5;
        *receipt.1 = Some((earlier_loss, 1));
        assert_refused(&forged, spell);

        // Forgery B: cite earlier 1-life loss even with matching amount X = 1.
        let mut forged = restore(&state);
        set_final_x(&mut forged, spell, 1);
        let receipt = forged
            .engine
            .event_history
            .iter_mut()
            .find_map(|e| match e {
                event::CommittedEvent::CastLifeXPaidV1 {
                    spell: s,
                    amount,
                    loss,
                    ..
                } if *s == spell => Some((amount, loss)),
                _ => None,
            })
            .unwrap();
        *receipt.0 = 1;
        *receipt.1 = Some((earlier_loss, 1));
        assert_refused(&forged, spell);

        // Forgery C: on a genuine X = 1 cast, inflate receipt amount to 5 while
        // keeping the adjacent 1-life loss event.
        let mut state_one = plains();
        let spell_one = free_exile(&mut state_one, "Toxic Deluge");
        act(&mut state_one, Action::CastSpell(spell_one));
        act(&mut state_one, Action::ChooseEffectOption(1));
        cast_finished(&mut state_one);
        let mut forged = restore(&state_one);
        set_final_x(&mut forged, spell_one, 5);
        let receipt_amount = forged
            .engine
            .event_history
            .iter_mut()
            .find_map(|e| match e {
                event::CommittedEvent::CastLifeXPaidV1 {
                    spell: s, amount, ..
                } if *s == spell_one => Some(amount),
                _ => None,
            })
            .unwrap();
        *receipt_amount = 5;
        assert_refused(&forged, spell_one);
    }

    #[test]
    fn forged_cast_life_x_rejects_citadel_life_payment_reuse() {
        let mut state = plains();
        put(&mut state, P0, "Bolas's Citadel", Zone::Battlefield);
        let spell = put(&mut state, P0, "Toxic Deluge", Zone::Library);
        act(&mut state, Action::CastSpell(spell));
        act(&mut state, Action::ChooseEffectOption(0));
        cast_finished(&mut state);
        assert_eq!(life(&state, P0), 17);
        assert_eq!(state.stack.last().unwrap().v4.x_value, 0);

        let receipt_at = state
            .engine
            .event_history
            .iter()
            .position(|e| {
                matches!(
                    e,
                    event::CommittedEvent::CastLifeXPaidV1 { spell: s, .. } if *s == spell
                )
            })
            .unwrap();
        let citadel_loss_at = state
            .engine
            .event_history
            .iter()
            .position(|e| {
                matches!(
                    e,
                    event::CommittedEvent::LifeLoss {
                        player: P0,
                        amount: 3
                    }
                )
            })
            .unwrap();
        // Forgery A: point CastLifeXPaidV1 directly at Citadel's LifeLoss.
        let mut forged = restore(&state);
        set_final_x(&mut forged, spell, 3);
        if let event::CommittedEvent::CastLifeXPaidV1 { amount, loss, .. } =
            &mut forged.engine.event_history[receipt_at]
        {
            *amount = 3;
            *loss = Some((citadel_loss_at as u64, 3));
        }
        assert_refused(&forged, spell);

        assert_eq!(citadel_loss_at, receipt_at + 1);

        // Forgery B: swap Citadel's LifeLoss ahead of CastLifeXPaidV1 so it sits
        // at `at - 1`, leaving no distinct Citadel LifeLoss after the receipt.
        let mut forged = restore(&state);
        set_final_x(&mut forged, spell, 3);
        let citadel_event = forged.engine.event_history[citadel_loss_at].clone();
        let mut receipt_event = forged.engine.event_history[receipt_at].clone();
        if let event::CommittedEvent::CastLifeXPaidV1 { amount, loss, .. } = &mut receipt_event {
            *amount = 3;
            *loss = Some((receipt_at as u64, 3));
        }
        forged.engine.event_history[receipt_at] = citadel_event;
        forged.engine.event_history[citadel_loss_at] = receipt_event;
        assert_refused(&forged, spell);
    }

    #[test]
    fn forged_cast_life_x_rejects_reusing_already_spent_life_loss() {
        let mut state = plains();
        let wall = put(&mut state, P1, "Wall of Roots", Zone::Battlefield);
        let deluge = free_exile(&mut state, "Toxic Deluge");
        let covenant = free_exile(&mut state, "Fire Covenant");
        act(&mut state, Action::CastSpell(deluge));
        act(&mut state, Action::ChooseEffectOption(3));
        cast_finished(&mut state);
        let spent_loss = state
            .engine
            .event_history
            .iter()
            .position(|e| {
                matches!(
                    e,
                    event::CommittedEvent::LifeLoss {
                        player: P0,
                        amount: 3
                    }
                )
            })
            .unwrap() as u64;

        // Cast Fire Covenant in response with X = 0 (0 targets, 0 life).
        act(&mut state, Action::CastSpell(covenant));
        act(&mut state, Action::FinishEffectSelection);
        cast_finished(&mut state);
        assert_eq!(life(&state, P0), 17);

        let mut forged = restore(&state);
        set_final_x(&mut forged, covenant, 3);
        let contract =
            mtg_kernel::state::StackTargetContractV4::try_capture(&forged, Target::Object(wall))
                .unwrap();
        let top = forged.stack.last_mut().unwrap();
        top.targets = vec![Target::Object(wall); 3];
        top.v4.target_contracts = vec![contract; 3];
        let receipt = forged
            .engine
            .event_history
            .iter_mut()
            .find_map(|e| match e {
                event::CommittedEvent::CastLifeXPaidV1 {
                    spell: s,
                    amount,
                    loss,
                    ..
                } if *s == covenant => Some((amount, loss)),
                _ => None,
            })
            .unwrap();
        *receipt.0 = 3;
        *receipt.1 = Some((spent_loss, 3));
        assert_refused(&forged, covenant);
    }

    #[test]
    fn forged_finalized_fire_covenant_rejects_targets_disagreeing_with_x() {
        let mut state = plains();
        let wall = put(&mut state, P1, "Wall of Roots", Zone::Battlefield);
        let spell = free_exile(&mut state, "Fire Covenant");
        act(&mut state, Action::CastSpell(spell));
        act(&mut state, Action::FinishEffectSelection);
        cast_finished(&mut state);
        assert_eq!(state.stack.last().unwrap().v4.x_value, 0);
        assert!(state.stack.last().unwrap().targets.is_empty());

        // Append targets to a finalized X = 0 Fire Covenant without changing X.
        let mut forged = restore(&state);
        let contract =
            mtg_kernel::state::StackTargetContractV4::try_capture(&forged, Target::Object(wall))
                .unwrap();
        let top = forged.stack.last_mut().unwrap();
        top.targets = vec![Target::Object(wall); 3];
        top.v4.target_contracts = vec![contract; 3];
        assert_refused(&forged, spell);

        // Also reject appending an extra target to a genuine X = 1 Fire Covenant.
        let mut state_one = plains();
        let wall_one = put(&mut state_one, P1, "Wall of Roots", Zone::Battlefield);
        let spell_one = free_exile(&mut state_one, "Fire Covenant");
        cast_picking(&mut state_one, spell_one, &[Target::Object(wall_one)]);
        assert_eq!(state_one.stack.last().unwrap().v4.x_value, 1);
        let mut forged = restore(&state_one);
        let contract = mtg_kernel::state::StackTargetContractV4::try_capture(
            &forged,
            Target::Object(wall_one),
        )
        .unwrap();
        let top = forged.stack.last_mut().unwrap();
        top.targets.push(Target::Object(wall_one));
        top.v4.target_contracts.push(contract);
        assert_refused(&forged, spell_one);
    }

    #[test]
    fn kozileks_command_under_citadel_and_free_exile_enforces_zero_x_targets() {
        for citadel in [true, false] {
            // Part A: Only an MV > 0 creature and a graveyard card exist.
            let mut state = plains();
            let fleshraker = put(&mut state, P1, "Glaring Fleshraker", Zone::Battlefield);
            let bolt = put(&mut state, P1, "Lightning Bolt", Zone::Graveyard);
            let spell = if citadel {
                put(&mut state, P0, "Bolas's Citadel", Zone::Battlefield);
                put(&mut state, P0, "Kozilek's Command", Zone::Library)
            } else {
                free_exile(&mut state, "Kozilek's Command")
            };
            act(&mut state, Action::CastSpell(spell));
            match next(&mut state) {
                Decision::ChooseSpellMode { legal_modes, .. } => {
                    // Modes 1, 3, and 5 require a creature with MV <= 0.
                    assert_eq!(legal_modes, vec![0, 2, 4]);
                }
                other => panic!("expected mode choice, got {other:?}"),
            }

            // Forged PendingCast forcing Mode 1 targeting the MV 3 creature at X = 0.
            let mut forged = restore(&state);
            let p0_contract =
                mtg_kernel::state::StackTargetContractV4::try_capture(&forged, Target::Player(P0))
                    .unwrap();
            let creature_contract = mtg_kernel::state::StackTargetContractV4::try_capture(
                &forged,
                Target::Object(fleshraker),
            )
            .unwrap();
            let pending = forged.engine.pending_cast.as_mut().unwrap();
            pending.mode_chosen = Some(1);
            pending.targets_chosen = vec![Target::Player(P0), Target::Object(fleshraker)];
            pending.target_contracts = vec![p0_contract, creature_contract];
            assert_refused(&forged, spell);

            // Live unforged Mode 2 ("exile up to X graveyard cards"): after
            // picking the player, no graveyard card may be offered at X = 0.
            act(&mut state, Action::ChooseSpellMode(2));
            choose_target(&mut state, Target::Player(P0));
            match next(&mut state) {
                Decision::ChooseTargets {
                    legal_targets,
                    can_finish,
                    ..
                } => {
                    assert!(
                        legal_targets.is_empty() && can_finish,
                        "expected no graveyard target at forced X = 0, got {legal_targets:?}"
                    );
                    act(&mut state, Action::FinishEffectSelection);
                }
                other => panic!("expected empty optional graveyard target menu, got {other:?}"),
            }
            cast_finished(&mut state);
            assert_eq!(state.stack.last().unwrap().v4.x_value, 0);
            assert_eq!(
                state.stack.last().unwrap().targets,
                vec![Target::Player(P0)]
            );
            settled(&mut state);
            assert_eq!(zone(&state, bolt), Zone::Graveyard);

            // Part B: With an MV 0 creature alongside the MV 3 creature, creature
            // modes are legal and offer ONLY the MV 0 creature.
            let mut state = plains();
            let fleshraker = put(&mut state, P1, "Glaring Fleshraker", Zone::Battlefield);
            let ballista = put(&mut state, P1, "Walking Ballista", Zone::Battlefield);
            state.objects.get_mut(ballista).counters.plus1_plus1 = 1;
            let spell = if citadel {
                put(&mut state, P0, "Bolas's Citadel", Zone::Battlefield);
                put(&mut state, P0, "Kozilek's Command", Zone::Library)
            } else {
                free_exile(&mut state, "Kozilek's Command")
            };
            act(&mut state, Action::CastSpell(spell));
            match next(&mut state) {
                Decision::ChooseSpellMode { legal_modes, .. } => {
                    assert_eq!(legal_modes, vec![0, 1, 2, 3, 4, 5]);
                    act(&mut state, Action::ChooseSpellMode(1));
                }
                other => panic!("expected all six modes, got {other:?}"),
            }
            choose_target(&mut state, Target::Player(P0));
            match next(&mut state) {
                Decision::ChooseTargets { legal_targets, .. } => {
                    assert_eq!(legal_targets, vec![Target::Object(ballista)]);
                    assert!(!legal_targets.contains(&Target::Object(fleshraker)));
                    act(&mut state, Action::ChooseTarget(Target::Object(ballista)));
                }
                other => panic!("expected creature target choice, got {other:?}"),
            }
            cast_finished(&mut state);
            settled(&mut state);
            assert_eq!(zone(&state, ballista), Zone::Exile);
            assert_eq!(zone(&state, fleshraker), Zone::Battlefield);
        }
    }

    #[test]
    fn forged_zero_x_targets_rejected_for_pest_infestation_and_dominate() {
        // Pest Infestation under Bolas's Citadel: reject forged PendingCast AND
        // forged finalized StackItem targeting Sol Ring at X = 0.
        let mut state = plains();
        put(&mut state, P0, "Bolas's Citadel", Zone::Battlefield);
        let ring = put(&mut state, P1, "Sol Ring", Zone::Battlefield);
        let pest = put(&mut state, P0, "Pest Infestation", Zone::Library);
        act(&mut state, Action::CastSpell(pest));
        let _ = next(&mut state);

        let mut forged_pending = restore(&state);
        let ring_contract = mtg_kernel::state::StackTargetContractV4::try_capture(
            &forged_pending,
            Target::Object(ring),
        )
        .unwrap();
        let pending = forged_pending.engine.pending_cast.as_mut().unwrap();
        pending.targets_chosen = vec![Target::Object(ring)];
        pending.target_contracts = vec![ring_contract];
        pending.target_selection_finished = true;
        assert_refused(&forged_pending, pest);

        // Finish legitimate X = 0 cast, then forge targets onto the stack item.
        act(&mut state, Action::FinishEffectSelection);
        cast_finished(&mut state);
        let mut forged_stack = restore(&state);
        let ring_contract = mtg_kernel::state::StackTargetContractV4::try_capture(
            &forged_stack,
            Target::Object(ring),
        )
        .unwrap();
        let top = forged_stack.stack.last_mut().unwrap();
        top.targets = vec![Target::Object(ring)];
        top.v4.target_contracts = vec![ring_contract];
        assert_refused(&forged_stack, pest);

        // Dominate (same X-bounded creature target path as Blue Sun's Twilight)
        // under free exile: only MV 0 creatures are offered, and forging an
        // MV > 0 target at X = 0 is rejected.
        let mut state = plains();
        let fleshraker = put(&mut state, P1, "Glaring Fleshraker", Zone::Battlefield);
        let ballista = put(&mut state, P1, "Walking Ballista", Zone::Battlefield);
        state.objects.get_mut(ballista).counters.plus1_plus1 = 1;
        let dominate = free_exile(&mut state, "Dominate");
        act(&mut state, Action::CastSpell(dominate));
        match next(&mut state) {
            Decision::ChooseTargets { legal_targets, .. } => {
                assert_eq!(legal_targets, vec![Target::Object(ballista)]);
            }
            other => panic!("expected Dominate target choice, got {other:?}"),
        }
        let mut forged = restore(&state);
        let fleshraker_contract = mtg_kernel::state::StackTargetContractV4::try_capture(
            &forged,
            Target::Object(fleshraker),
        )
        .unwrap();
        let pending = forged.engine.pending_cast.as_mut().unwrap();
        pending.targets_chosen = vec![Target::Object(fleshraker)];
        pending.target_contracts = vec![fleshraker_contract];
        assert_refused(&forged, dominate);

        // Finalized Dominate on the stack at X = 0: forging target to MV 3
        // Glaring Fleshraker must be rejected.
        act(&mut state, Action::ChooseTarget(Target::Object(ballista)));
        cast_finished(&mut state);
        let mut forged_stack = restore(&state);
        let fleshraker_contract = mtg_kernel::state::StackTargetContractV4::try_capture(
            &forged_stack,
            Target::Object(fleshraker),
        )
        .unwrap();
        let top = forged_stack.stack.last_mut().unwrap();
        top.targets = vec![Target::Object(fleshraker)];
        top.v4.target_contracts = vec![fleshraker_contract];
        assert_refused(&forged_stack, dominate);

        // Finalized Blue Sun's Twilight on the stack at X = 0: forging target
        // to MV 3 Glaring Fleshraker must be rejected.
        let mut state = plains();
        let fleshraker = put(&mut state, P1, "Glaring Fleshraker", Zone::Battlefield);
        let ballista = put(&mut state, P1, "Walking Ballista", Zone::Battlefield);
        state.objects.get_mut(ballista).counters.plus1_plus1 = 1;
        let blue_sun = free_exile(&mut state, "Blue Sun's Twilight");
        act(&mut state, Action::CastSpell(blue_sun));
        act(&mut state, Action::ChooseTarget(Target::Object(ballista)));
        cast_finished(&mut state);
        let mut forged_blue = restore(&state);
        let fleshraker_contract = mtg_kernel::state::StackTargetContractV4::try_capture(
            &forged_blue,
            Target::Object(fleshraker),
        )
        .unwrap();
        let top = forged_blue.stack.last_mut().unwrap();
        top.targets = vec![Target::Object(fleshraker)];
        top.v4.target_contracts = vec![fleshraker_contract];
        assert_refused(&forged_blue, blue_sun);

        // Finalized Kozilek's Command Modes 1 and 3 (PlayerThenCreatureV1) and
        // Mode 5 (CreatureThenGraveyardCardsV1) at X = 0: forging the creature
        // target to MV 3 Glaring Fleshraker must be rejected.
        for (mode_idx, needs_finish) in [(1_u8, false), (3_u8, false), (5_u8, true)] {
            let mut state = plains();
            let fleshraker = put(&mut state, P1, "Glaring Fleshraker", Zone::Battlefield);
            let ballista = put(&mut state, P1, "Walking Ballista", Zone::Battlefield);
            state.objects.get_mut(ballista).counters.plus1_plus1 = 1;
            let cmd = free_exile(&mut state, "Kozilek's Command");
            act(&mut state, Action::CastSpell(cmd));
            let _ = next(&mut state);
            act(&mut state, Action::ChooseSpellMode(mode_idx));
            if mode_idx == 1 || mode_idx == 3 {
                let _ = next(&mut state);
                act(&mut state, Action::ChooseTarget(Target::Player(P0)));
            }
            let _ = next(&mut state);
            act(&mut state, Action::ChooseTarget(Target::Object(ballista)));
            if needs_finish {
                let _ = next(&mut state);
                act(&mut state, Action::FinishEffectSelection);
            }
            cast_finished(&mut state);
            let mut forged_cmd = restore(&state);
            let fleshraker_contract = mtg_kernel::state::StackTargetContractV4::try_capture(
                &forged_cmd,
                Target::Object(fleshraker),
            )
            .unwrap();
            let creature_pos = usize::from(mode_idx == 1 || mode_idx == 3);
            let top = forged_cmd.stack.last_mut().unwrap();
            top.targets[creature_pos] = Target::Object(fleshraker);
            top.v4.target_contracts[creature_pos] = fleshraker_contract;
            assert_refused(&forged_cmd, cmd);
        }

        // Forged stale target on finalized Dominate at X = 0: exiling unrelated
        // MV 3 Glaring Fleshraker above Dominate and substituting Fleshraker
        // with its pre-exile battlefield contract must be refused.
        let mut state = plains();
        let fleshraker = put(&mut state, P1, "Glaring Fleshraker", Zone::Battlefield);
        let fleshraker_contract = mtg_kernel::state::StackTargetContractV4::try_capture(
            &state,
            Target::Object(fleshraker),
        )
        .unwrap();
        let ballista = put(&mut state, P1, "Walking Ballista", Zone::Battlefield);
        state.objects.get_mut(ballista).counters.plus1_plus1 = 1;
        let swords = put(&mut state, P0, "Swords to Plowshares", Zone::Hand);
        let dominate = free_exile(&mut state, "Dominate");
        act(&mut state, Action::CastSpell(dominate));
        act(&mut state, Action::ChooseTarget(Target::Object(ballista)));
        cast_finished(&mut state);
        pool(&mut state, P0, &[ManaColor::W], 0);
        cast(&mut state, swords, &[Target::Object(fleshraker)]);
        cast_finished(&mut state);
        while state.stack.len() > 1 {
            let _ = next(&mut state);
            act(&mut state, Action::Pass);
        }
        let _ = next(&mut state);
        assert_eq!(zone(&state, fleshraker), Zone::Exile);
        let mut forged_stale = restore(&state);
        let top = forged_stale.stack.last_mut().unwrap();
        top.targets = vec![Target::Object(fleshraker)];
        top.v4.target_contracts = vec![fleshraker_contract];
        assert_refused(&forged_stale, dominate);

        // Genuine Dominate at X = 0 targeting a manifested (MV 0) Llanowar Elves
        // that turns face up (MV 1) in response: must NOT halt at restore or
        // resolution; must fizzle cleanly under CR 601.2c / 608.2b / 701.40b.
        let mut state = plains();
        put(&mut state, P1, "Abhorrent Oculus", Zone::Battlefield);
        for _ in 0..2 {
            put(&mut state, P1, "Llanowar Elves", Zone::Library);
        }
        // Advance through P1's turn to P0's Main1 so P1's Abhorrent Oculus
        // manifests a genuine face-down Llanowar Elves on P0's upkeep.
        pass_until(&mut state, |s| {
            s.active_player == P1 && s.step == Step::Main1
        });
        pass_until(&mut state, |s| {
            s.active_player == P0 && s.step == Step::Main1
        });
        let elves = state.players[1]
            .battlefield
            .iter()
            .copied()
            .find(|&o| state.objects.get(o).v4.face_down_v1.is_some())
            .expect("Abhorrent Oculus manifested Llanowar Elves");
        let dominate = free_exile(&mut state, "Dominate");
        act(&mut state, Action::CastSpell(dominate));
        act(&mut state, Action::ChooseTarget(Target::Object(elves)));
        cast_finished(&mut state);
        // Pass P0 priority to P1; P1 turns manifested Llanowar Elves face up for {G}.
        let _ = next(&mut state);
        act(&mut state, Action::Pass);
        let _ = next(&mut state);
        pool(&mut state, P1, &[ManaColor::G], 0);
        act(&mut state, Action::ActivateAbility(elves, 255));
        assert!(state.objects.get(elves).v4.face_down_v1.is_none());
        let mut restored_turned = restore(&state);
        settled(&mut restored_turned);
        assert!(restored_turned.engine.halted.is_none());
        assert_eq!(
            restored_turned.objects.get(elves).controller,
            P1,
            "Dominate X = 0 must fizzle when face-down target turns face up to MV 1"
        );

        // Retargeting a kept creature slot whose MV rose after original
        // targeting (Commandeer on Kozilek's Command X = 0 mode 1 after P1
        // turns manifested Llanowar Elves face up): must NOT halt; creature
        // half fizzles under CR 608.2b while player half resolves.
        let mut state = plains();
        put(&mut state, P1, "Abhorrent Oculus", Zone::Battlefield);
        for _ in 0..2 {
            put(&mut state, P1, "Llanowar Elves", Zone::Library);
        }
        pass_until(&mut state, |s| {
            s.active_player == P1 && s.step == Step::Main1
        });
        pass_until(&mut state, |s| {
            s.active_player == P0 && s.step == Step::Main1
        });
        let elves = state.players[1]
            .battlefield
            .iter()
            .copied()
            .find(|&o| state.objects.get(o).v4.face_down_v1.is_some())
            .expect("Abhorrent Oculus manifested Llanowar Elves");
        let cmd = free_exile(&mut state, "Kozilek's Command");
        let commandeer = put(&mut state, P1, "Commandeer", Zone::Hand);
        act(&mut state, Action::CastSpell(cmd));
        let _ = next(&mut state);
        act(&mut state, Action::ChooseSpellMode(1));
        let _ = next(&mut state);
        act(&mut state, Action::ChooseTarget(Target::Player(P0)));
        let _ = next(&mut state);
        act(&mut state, Action::ChooseTarget(Target::Object(elves)));
        cast_finished(&mut state);
        // Pass P0 priority to P1; P1 turns Elves face up (MV 1) then Commandeers.
        let _ = next(&mut state);
        act(&mut state, Action::Pass);
        let _ = next(&mut state);
        pool(&mut state, P1, &[ManaColor::G], 0);
        act(&mut state, Action::ActivateAbility(elves, 255));
        assert!(state.objects.get(elves).v4.face_down_v1.is_none());
        pool(&mut state, P1, &[ManaColor::U, ManaColor::U], 5);
        act(&mut state, Action::CastSpell(commandeer));
        settle_with(&mut state, |_, decision| match decision {
            Decision::ChooseCastMode { .. } => {
                Action::ChooseCastMode(mtg_kernel::engine::CastMode::Normal)
            }
            Decision::ChooseTargets { .. } => Action::ChooseTarget(Target::Object(cmd)),
            Decision::ChooseEffectTargets { legal_targets, .. } => {
                if legal_targets.contains(&Target::Player(P1)) {
                    Action::ChooseEffectTarget(Target::Player(P1))
                } else {
                    Action::ChooseEffectTarget(legal_targets[0])
                }
            }
            other => first_answer(other),
        });
        assert!(state.engine.halted.is_none());
        assert_eq!(
            zone(&state, elves),
            Zone::Battlefield,
            "Kozilek's Command creature half must fizzle after retargeting"
        );

        // Shared PlayerThenCreatureV1 regression: Flame of Anor's draw-two +
        // deal-five mode has no X and must accept positive-MV creatures.
        let mut state = plains();
        put(&mut state, P0, "Snapcaster Mage", Zone::Battlefield);
        let fleshraker = put(&mut state, P1, "Glaring Fleshraker", Zone::Battlefield);
        let flame = put(&mut state, P0, "Flame of Anor", Zone::Hand);
        pool(&mut state, P0, &[ManaColor::U, ManaColor::R], 1);
        act(&mut state, Action::CastSpell(flame));
        match next(&mut state) {
            Decision::ChooseSpellMode { legal_modes, .. } => {
                // Mode 4 is the combined draw-two (target player) + deal-five (target creature) mode.
                assert!(legal_modes.contains(&4), "modes: {legal_modes:?}");
                act(&mut state, Action::ChooseSpellMode(4));
            }
            other => panic!("expected Flame of Anor mode choice, got {other:?}"),
        }
        choose_target(&mut state, Target::Player(P0));
        choose_target(&mut state, Target::Object(fleshraker));
        cast_finished(&mut state);
        let mut restored_flame = restore(&state);
        settled(&mut restored_flame);
        assert!(restored_flame.engine.halted.is_none());
        assert_eq!(zone(&restored_flame, fleshraker), Zone::Graveyard);

        // Copy retargeting (Chandra, Hope's Beacon copying Blue Sun's Twilight
        // at X = 2) must filter out MV > 2 creatures so legal games never halt.
        let mut state = plains();
        put(&mut state, P0, "Chandra, Hope's Beacon", Zone::Battlefield);
        let wall = put(&mut state, P1, "Wall of Roots", Zone::Battlefield);
        let big = put(&mut state, P1, "Bloodletter of Aclazotz", Zone::Battlefield);
        let bst = put(&mut state, P0, "Blue Sun's Twilight", Zone::Hand);
        pool(&mut state, P0, &[ManaColor::U, ManaColor::U], 2);
        cast(&mut state, bst, &[Target::Object(wall)]);
        let mut saw_copy_choice = false;
        settle_with(&mut state, |_, decision| match decision {
            Decision::ChooseEffectTargets { legal_targets, .. } => {
                saw_copy_choice = true;
                assert!(
                    !legal_targets.contains(&Target::Object(big)),
                    "MV 4 Bloodletter must not be offered for X = 2 copy retarget: {legal_targets:?}"
                );
                Action::ChooseEffectTarget(legal_targets[0])
            }
            other => first_answer(other),
        });
        assert!(saw_copy_choice, "Chandra copy target choice must run");
        assert!(state.engine.halted.is_none());
        assert_eq!(state.objects.get(big).controller, P1);

        // Single-target retargeting (Misdirection on Dominate at X = 1) must
        // filter out MV > 1 creatures rather than offering them and halting.
        let mut state = plains();
        let elves = put(&mut state, P1, "Llanowar Elves", Zone::Battlefield);
        let ballista = put(&mut state, P1, "Walking Ballista", Zone::Battlefield);
        state.objects.get_mut(ballista).counters.plus1_plus1 = 1;
        let big = put(&mut state, P1, "Glaring Fleshraker", Zone::Battlefield);
        let dominate = put(&mut state, P0, "Dominate", Zone::Hand);
        let misdir = put(&mut state, P1, "Misdirection", Zone::Hand);
        pool(&mut state, P0, &[ManaColor::U, ManaColor::U], 2);
        cast(&mut state, dominate, &[Target::Object(elves)]);
        cast_finished(&mut state);
        let _ = next(&mut state);
        act(&mut state, Action::Pass);
        let _ = next(&mut state);
        pool(&mut state, P1, &[ManaColor::U, ManaColor::U], 3);
        act(&mut state, Action::CastSpell(misdir));
        let mut saw_misdir_choice = false;
        settle_with(&mut state, |_, decision| match decision {
            Decision::ChooseCastMode { .. } => {
                Action::ChooseCastMode(mtg_kernel::engine::CastMode::Normal)
            }
            Decision::ChooseTargets { .. } => Action::ChooseTarget(Target::Object(dominate)),
            Decision::ChooseEffectTargets { legal_targets, .. } => {
                saw_misdir_choice = true;
                assert_eq!(
                    legal_targets,
                    vec![Target::Object(ballista)],
                    "only MV <= 1 alternative Ballista may be offered for Dominate X = 1 retarget"
                );
                assert!(
                    !legal_targets.contains(&Target::Object(big)),
                    "MV 3 Fleshraker must not be offered for Dominate X = 1 retarget: {legal_targets:?}"
                );
                Action::ChooseEffectTarget(legal_targets[0])
            }
            other => first_answer(other),
        });
        assert!(saw_misdir_choice, "Misdirection retarget choice must run");
        assert!(state.engine.halted.is_none());
        assert_eq!(state.objects.get(ballista).controller, P0);
        assert_eq!(state.objects.get(big).controller, P1);
    }

    #[test]
    fn cast_life_x_authenticates_exact_bloodletter_doubling() {
        // 1. One Bloodletter of Aclazotz controlled by active player P1:
        //    P0 casts free-exile Fire Covenant with X = 3 on P1's turn, losing 6 life.
        //    Genuine snapshot is accepted; forging X = 3 -> X = 6 while keeping
        //    the same 6-life LifeLoss must be refused; exiling Bloodletter in
        //    response while Fire Covenant waits on the stack must still remain valid.
        let mut state = plains();
        state.active_player = P1;
        state.priority_player = P0;
        let bloodletter = put(&mut state, P1, "Bloodletter of Aclazotz", Zone::Battlefield);
        let target_creature = put(&mut state, P1, "Wall of Roots", Zone::Battlefield);
        let swords = put(&mut state, P0, "Swords to Plowshares", Zone::Hand);
        let covenant = free_exile(&mut state, "Fire Covenant");
        act(&mut state, Action::CastSpell(covenant));
        for _ in 0..3 {
            let _ = next(&mut state);
            act(
                &mut state,
                Action::ChooseTarget(Target::Object(target_creature)),
            );
        }
        let _ = next(&mut state);
        act(&mut state, Action::FinishEffectSelection);
        cast_finished(&mut state);
        assert_eq!(
            life(&state, P0),
            14,
            "1 Bloodletter doubles 3 life loss to 6"
        );
        assert_eq!(state.stack.last().unwrap().v4.x_value, 3);
        let mut restored_valid = restore(&state);
        settled(&mut restored_valid);
        assert!(restored_valid.engine.halted.is_none());

        // Forge X = 3 -> X = 6 (including finalized bindings, 6 targets,
        // CastLifeXPaidV1.amount, and PublishedCastIdentityV1.life_x_paid_v1)
        // while keeping the genuine LifeLoss { player: P0, amount: 6 }.
        let mut forged_six = restore(&state);
        set_final_x(&mut forged_six, covenant, 6);
        let wall_contract = mtg_kernel::state::StackTargetContractV4::try_capture(
            &forged_six,
            Target::Object(target_creature),
        )
        .unwrap();
        let top = forged_six.stack.last_mut().unwrap();
        top.targets = vec![Target::Object(target_creature); 6];
        top.v4.target_contracts = vec![wall_contract; 6];
        for event in forged_six.engine.event_history.iter_mut() {
            match event {
                event::CommittedEvent::CastLifeXPaidV1 { amount, .. } => *amount = 6,
                event::CommittedEvent::PublishedCastIdentityV1 { receipt }
                    if receipt.spell == covenant =>
                {
                    receipt.life_x_paid_v1 = Some(6);
                }
                _ => {}
            }
        }
        assert_refused(&forged_six, covenant);

        // If Bloodletter is exiled in response while Fire Covenant is still on
        // the stack, genuine restore still accepts X = 3 / lost = 6, while
        // forging X = 3 -> X = 6 and stripping the departed Bloodletter link
        // is refused.
        let mut after_removal = restore(&state);
        pool(&mut after_removal, P0, &[ManaColor::W], 0);
        cast(&mut after_removal, swords, &[Target::Object(bloodletter)]);
        cast_finished(&mut after_removal);
        // Resolve Swords to Plowshares so Bloodletter is in Exile while Fire Covenant remains on the stack.
        while after_removal.stack.len() > 1 {
            let _ = next(&mut after_removal);
            act(&mut after_removal, Action::Pass);
        }
        let _ = next(&mut after_removal);
        assert_eq!(zone(&after_removal, bloodletter), Zone::Exile);
        assert_eq!(after_removal.stack.len(), 1);
        let mut forged_after_removal = restore(&after_removal);
        set_final_x(&mut forged_after_removal, covenant, 6);
        let wall_contract = mtg_kernel::state::StackTargetContractV4::try_capture(
            &forged_after_removal,
            Target::Object(target_creature),
        )
        .unwrap();
        let top = forged_after_removal.stack.last_mut().unwrap();
        top.targets = vec![Target::Object(target_creature); 6];
        top.v4.target_contracts = vec![wall_contract; 6];
        for event in forged_after_removal.engine.event_history.iter_mut() {
            match event {
                event::CommittedEvent::CastLifeXPaidV1 {
                    amount,
                    bloodletters,
                    ..
                } => {
                    *amount = 6;
                    bloodletters.clear();
                }
                event::CommittedEvent::PublishedCastIdentityV1 { receipt }
                    if receipt.spell == covenant =>
                {
                    receipt.life_x_paid_v1 = Some(6);
                }
                _ => {}
            }
        }
        assert_refused(&forged_after_removal, covenant);
        let mut after_removal = restore(&after_removal);
        settled(&mut after_removal);
        assert!(after_removal.engine.halted.is_none());
        assert_eq!(zone(&after_removal, bloodletter), Zone::Exile);

        // If Dress Down resolves in response (removing Bloodletter's abilities
        // without a ZoneChange on Bloodletter), the genuine cast still settles
        // cleanly and a forged X = 3 -> X = 6 edit at that point is still refused.
        let mut after_dress_down = restore(&state);
        let dress_down = put(&mut after_dress_down, P0, "Dress Down", Zone::Hand);
        pool(&mut after_dress_down, P0, &[ManaColor::U], 1);
        cast(&mut after_dress_down, dress_down, &[]);
        cast_finished(&mut after_dress_down);
        while after_dress_down.stack.len() > 1 {
            let _ = next(&mut after_dress_down);
            act(&mut after_dress_down, Action::Pass);
        }
        let _ = next(&mut after_dress_down);
        assert_eq!(zone(&after_dress_down, dress_down), Zone::Battlefield);
        let mut forged_after_dd = restore(&after_dress_down);
        set_final_x(&mut forged_after_dd, covenant, 6);
        let wall_contract = mtg_kernel::state::StackTargetContractV4::try_capture(
            &forged_after_dd,
            Target::Object(target_creature),
        )
        .unwrap();
        let top = forged_after_dd.stack.last_mut().unwrap();
        top.targets = vec![Target::Object(target_creature); 6];
        top.v4.target_contracts = vec![wall_contract; 6];
        for event in forged_after_dd.engine.event_history.iter_mut() {
            match event {
                event::CommittedEvent::CastLifeXPaidV1 {
                    amount,
                    bloodletters,
                    ..
                } => {
                    *amount = 6;
                    bloodletters.clear();
                }
                event::CommittedEvent::PublishedCastIdentityV1 { receipt }
                    if receipt.spell == covenant =>
                {
                    receipt.life_x_paid_v1 = Some(6);
                }
                _ => {}
            }
        }
        assert_refused(&forged_after_dd, covenant);
        let mut genuine_after_dd = restore(&after_dress_down);
        settled(&mut genuine_after_dd);
        assert!(genuine_after_dd.engine.halted.is_none());

        // 2. Two Bloodletters double 3 -> 12; forging X = 6 with lost = 12 (with
        //    complete finalized bindings) is refused.
        let mut state = plains();
        state.active_player = P1;
        state.priority_player = P0;
        put(&mut state, P1, "Bloodletter of Aclazotz", Zone::Battlefield);
        put(&mut state, P1, "Bloodletter of Aclazotz", Zone::Battlefield);
        let target_creature = put(&mut state, P1, "Wall of Roots", Zone::Battlefield);
        let covenant = free_exile(&mut state, "Fire Covenant");
        act(&mut state, Action::CastSpell(covenant));
        for _ in 0..3 {
            let _ = next(&mut state);
            act(
                &mut state,
                Action::ChooseTarget(Target::Object(target_creature)),
            );
        }
        let _ = next(&mut state);
        act(&mut state, Action::FinishEffectSelection);
        cast_finished(&mut state);
        assert_eq!(
            life(&state, P0),
            8,
            "2 Bloodletters quadruple 3 life loss to 12"
        );
        let mut forged_six = restore(&state);
        set_final_x(&mut forged_six, covenant, 6);
        let wall_contract = mtg_kernel::state::StackTargetContractV4::try_capture(
            &forged_six,
            Target::Object(target_creature),
        )
        .unwrap();
        let top = forged_six.stack.last_mut().unwrap();
        top.targets = vec![Target::Object(target_creature); 6];
        top.v4.target_contracts = vec![wall_contract; 6];
        for event in forged_six.engine.event_history.iter_mut() {
            match event {
                event::CommittedEvent::CastLifeXPaidV1 { amount, .. } => *amount = 6,
                event::CommittedEvent::PublishedCastIdentityV1 { receipt }
                    if receipt.spell == covenant =>
                {
                    receipt.life_x_paid_v1 = Some(6);
                }
                _ => {}
            }
        }
        assert_refused(&forged_six, covenant);

        // 2b. Stealing P1's Bloodletter in response via Dominate while Fire
        //     Covenant waits on the stack: genuine restore settles cleanly and
        //     forging X = 3 -> X = 6 is still refused.
        let mut state = plains();
        state.active_player = P1;
        state.priority_player = P0;
        let bloodletter = put(&mut state, P1, "Bloodletter of Aclazotz", Zone::Battlefield);
        let target_creature = put(&mut state, P1, "Wall of Roots", Zone::Battlefield);
        let dominate = put(&mut state, P0, "Dominate", Zone::Hand);
        let covenant = free_exile(&mut state, "Fire Covenant");
        act(&mut state, Action::CastSpell(covenant));
        for _ in 0..3 {
            let _ = next(&mut state);
            act(
                &mut state,
                Action::ChooseTarget(Target::Object(target_creature)),
            );
        }
        let _ = next(&mut state);
        act(&mut state, Action::FinishEffectSelection);
        cast_finished(&mut state);
        assert_eq!(life(&state, P0), 14);
        pool(&mut state, P0, &[ManaColor::U, ManaColor::U], 5);
        act(&mut state, Action::CastSpell(dominate));
        act(
            &mut state,
            Action::ChooseTarget(Target::Object(bloodletter)),
        );
        cast_finished(&mut state);
        while state.stack.len() > 1 {
            let _ = next(&mut state);
            act(&mut state, Action::Pass);
        }
        let _ = next(&mut state);
        assert_eq!(state.objects.get(bloodletter).controller, P0);
        let mut genuine_stolen = restore(&state);
        settled(&mut genuine_stolen);
        assert!(genuine_stolen.engine.halted.is_none());
        let mut forged_stolen = restore(&state);
        set_final_x(&mut forged_stolen, covenant, 6);
        let wall_contract = mtg_kernel::state::StackTargetContractV4::try_capture(
            &forged_stolen,
            Target::Object(target_creature),
        )
        .unwrap();
        let top = forged_stolen.stack.last_mut().unwrap();
        top.targets = vec![Target::Object(target_creature); 6];
        top.v4.target_contracts = vec![wall_contract; 6];
        for event in forged_stolen.engine.event_history.iter_mut() {
            match event {
                event::CommittedEvent::CastLifeXPaidV1 {
                    amount,
                    bloodletters,
                    ..
                } => {
                    *amount = 6;
                    bloodletters.clear();
                }
                event::CommittedEvent::PublishedCastIdentityV1 { receipt }
                    if receipt.spell == covenant =>
                {
                    receipt.life_x_paid_v1 = Some(6);
                }
                _ => {}
            }
        }
        assert_refused(&forged_stolen, covenant);

        // 3. Manifested face-down Bloodletter turned face up in response after
        //    an undoubled X = 3 cast: genuine restore settles cleanly.
        let mut state = plains();
        put(&mut state, P1, "Abhorrent Oculus", Zone::Battlefield);
        for _ in 0..2 {
            put(&mut state, P1, "Bloodletter of Aclazotz", Zone::Library);
        }
        pass_until(&mut state, |s| {
            s.active_player == P1 && s.step == Step::Main1
        });
        pass_until(&mut state, |s| {
            s.active_player == P0 && s.step == Step::Main1
        });
        pass_until(&mut state, |s| {
            s.active_player == P1 && s.step == Step::Main1
        });
        let hidden_bl = state.players[1]
            .battlefield
            .iter()
            .copied()
            .find(|&o| state.objects.get(o).v4.face_down_v1.is_some())
            .expect("Abhorrent Oculus manifested Bloodletter of Aclazotz");
        let target_creature = put(&mut state, P1, "Wall of Roots", Zone::Battlefield);
        let covenant = free_exile(&mut state, "Fire Covenant");
        // P1 passes priority to P0 on P1's Main1.
        let _ = next(&mut state);
        act(&mut state, Action::Pass);
        let _ = next(&mut state);
        act(&mut state, Action::CastSpell(covenant));
        for _ in 0..3 {
            let _ = next(&mut state);
            act(
                &mut state,
                Action::ChooseTarget(Target::Object(target_creature)),
            );
        }
        let _ = next(&mut state);
        act(&mut state, Action::FinishEffectSelection);
        cast_finished(&mut state);
        assert_eq!(
            life(&state, P0),
            17,
            "face-down Bloodletter does not double"
        );
        let _ = next(&mut state);
        act(&mut state, Action::Pass);
        let _ = next(&mut state);
        pool(
            &mut state,
            P1,
            &[ManaColor::B, ManaColor::B, ManaColor::B],
            1,
        );
        act(&mut state, Action::ActivateAbility(hidden_bl, 255));
        assert!(state.objects.get(hidden_bl).v4.face_down_v1.is_none());
        let mut restored_faceup = restore(&state);
        settled(&mut restored_faceup);
        assert!(restored_faceup.engine.halted.is_none());

        // 3b. A Phyrexian Metamorph copying Bloodletter of Aclazotz is exiled
        //     in response (reverting its card_def to Phyrexian Metamorph) while
        //     Fire Covenant waits on the stack: genuine restore settles cleanly.
        let mut state = plains();
        let orig_bl = put(&mut state, P1, "Bloodletter of Aclazotz", Zone::Battlefield);
        let metamorph = put(&mut state, P1, "Phyrexian Metamorph", Zone::Hand);
        let target_creature = put(&mut state, P1, "Wall of Roots", Zone::Battlefield);
        pass_until(&mut state, |s| {
            s.active_player == P1 && s.step == Step::Main1
        });
        pool(&mut state, P1, &[ManaColor::U], 3);
        act(&mut state, Action::CastSpell(metamorph));
        settle_with(&mut state, |_, decision| match decision {
            Decision::ChooseEffectTargets { .. } => {
                Action::ChooseEffectTarget(Target::Object(orig_bl))
            }
            other => first_answer(other),
        });
        assert_eq!(zone(&state, metamorph), Zone::Battlefield);
        let swords = put(&mut state, P0, "Swords to Plowshares", Zone::Hand);
        let covenant = free_exile(&mut state, "Fire Covenant");
        let _ = next(&mut state);
        act(&mut state, Action::Pass);
        let _ = next(&mut state);
        act(&mut state, Action::CastSpell(covenant));
        for _ in 0..3 {
            let _ = next(&mut state);
            act(
                &mut state,
                Action::ChooseTarget(Target::Object(target_creature)),
            );
        }
        let _ = next(&mut state);
        act(&mut state, Action::FinishEffectSelection);
        cast_finished(&mut state);
        assert_eq!(life(&state, P0), 8, "original + Metamorph Bloodletter = 12");
        pool(&mut state, P0, &[ManaColor::W], 0);
        cast(&mut state, swords, &[Target::Object(metamorph)]);
        cast_finished(&mut state);
        while state.stack.len() > 1 {
            let _ = next(&mut state);
            act(&mut state, Action::Pass);
        }
        let _ = next(&mut state);
        assert_eq!(zone(&state, metamorph), Zone::Exile);
        let mut restored_copy_exiled = restore(&state);
        settled(&mut restored_copy_exiled);
        assert!(restored_copy_exiled.engine.halted.is_none());

        // 4. Zero Bloodletters on P1's turn: genuine X = 3 loses 3; forging
        //    LifeLoss { amount: 6 } + receipt loss = 6 must be refused.
        let mut state = plains();
        state.active_player = P1;
        state.priority_player = P0;
        let target_creature = put(&mut state, P1, "Wall of Roots", Zone::Battlefield);
        let covenant = free_exile(&mut state, "Fire Covenant");
        act(&mut state, Action::CastSpell(covenant));
        for _ in 0..3 {
            let _ = next(&mut state);
            act(
                &mut state,
                Action::ChooseTarget(Target::Object(target_creature)),
            );
        }
        let _ = next(&mut state);
        act(&mut state, Action::FinishEffectSelection);
        cast_finished(&mut state);
        assert_eq!(life(&state, P0), 17);
        let mut forged_double = restore(&state);
        for event in forged_double.engine.event_history.iter_mut() {
            match event {
                event::CommittedEvent::LifeLoss { amount, .. } => *amount = 6,
                event::CommittedEvent::CastLifeXPaidV1 {
                    loss: Some((_, lost)),
                    ..
                } => *lost = 6,
                _ => {}
            }
        }
        assert_refused(&forged_double, covenant);

        // 5. PublishedCastIdentityV1 independently binds nominal X: mutating
        //    stack X, finalized bindings, LifeLoss, and CastLifeXPaidV1 without
        //    updating PublishedCastIdentityV1.life_x_paid_v1 is refused.
        let mut forged_pub = restore(&state);
        set_final_x(&mut forged_pub, covenant, 2);
        let top = forged_pub.stack.last_mut().unwrap();
        top.targets.truncate(2);
        top.v4.target_contracts.truncate(2);
        for event in forged_pub.engine.event_history.iter_mut() {
            match event {
                event::CommittedEvent::LifeLoss { amount, .. } => *amount = 2,
                event::CommittedEvent::CastLifeXPaidV1 {
                    amount,
                    loss: Some((_, lost)),
                    ..
                } => {
                    *amount = 2;
                    *lost = 2;
                }
                _ => {}
            }
        }
        assert_refused(&forged_pub, covenant);
    }

    #[test]
    fn citadel_life_x_rejects_when_life_is_below_route_cost() {
        // Toxic Deluge (MV 3) under Bolas's Citadel: if life drops below 3,
        // life_x_cap returns None rather than clamping to 0.
        let mut state = plains();
        state.players[0].life = 4;
        put(&mut state, P0, "Bolas's Citadel", Zone::Battlefield);
        let deluge = put(&mut state, P0, "Toxic Deluge", Zone::Library);
        act(&mut state, Action::CastSpell(deluge));
        assert!(matches!(
            next(&mut state),
            Decision::ChooseEffectOption {
                option_count: 2,
                ..
            }
        ));
        // Forged PendingCast with X = 0 when life < route_cost (3) must be refused.
        let mut forged = restore(&state);
        forged.players[0].life = 2;
        forged.engine.pending_cast.as_mut().unwrap().x_value = Some(0);
        assert_refused(&forged, deluge);

        // Unselected X with life < route_cost aborts the cast cleanly instead of
        // paying life below 0.
        let mut starved = restore(&state);
        starved.players[0].life = 2;
        let _ = engine::advance_until_decision(&mut starved);
        assert!(starved.stack.is_empty());
        assert_eq!(life(&starved, P0), 2);
        assert_eq!(zone(&starved, deluge), Zone::Library);

        // Fire Covenant (MV 3) under Bolas's Citadel: when life drops below 3,
        // pending_division_life must NOT treat None as unlimited picks, and
        // finishing with 0 picks must abort rather than drop life below 0.
        let mut state = plains();
        state.players[0].life = 4;
        put(&mut state, P0, "Bolas's Citadel", Zone::Battlefield);
        put(&mut state, P1, "Wall of Roots", Zone::Battlefield);
        let covenant = put(&mut state, P0, "Fire Covenant", Zone::Library);
        act(&mut state, Action::CastSpell(covenant));
        let _ = next(&mut state);
        let mut starved = restore(&state);
        starved.players[0].life = 2;
        if let Decision::ChooseTargets {
            legal_targets,
            can_finish: true,
            ..
        } = engine::advance_until_decision(&mut starved)
        {
            assert!(
                legal_targets.is_empty(),
                "starved Citadel Fire Covenant must not offer damage picks: {legal_targets:?}"
            );
            act(&mut starved, Action::FinishEffectSelection);
            let _ = engine::advance_until_decision(&mut starved);
        }
        assert!(starved.stack.is_empty());
        assert_eq!(life(&starved, P0), 2);
        assert_eq!(zone(&starved, covenant), Zone::Library);
    }

    #[test]
    fn vicious_rivalry_free_exile_pays_life_x_and_destroys_up_to_x() {
        let mut state = plains();
        let ring = put(&mut state, P1, "Sol Ring", Zone::Battlefield);
        let fleshraker = put(&mut state, P1, "Glaring Fleshraker", Zone::Battlefield);
        let spell = free_exile(&mut state, "Vicious Rivalry");
        assert!(castable(&mut state, spell));
        act(&mut state, Action::CastSpell(spell));
        assert!(matches!(
            next(&mut state),
            Decision::ChooseEffectOption {
                option_count: 21,
                ..
            }
        ));
        act(&mut state, Action::ChooseEffectOption(2));
        cast_finished(&mut state);
        assert_eq!(life(&state, P0), 18);
        assert_eq!(state.stack.last().unwrap().v4.x_value, 2);
        settled(&mut state);
        assert_eq!(zone(&state, ring), Zone::Graveyard);
        assert_eq!(zone(&state, fleshraker), Zone::Battlefield);
    }
}
