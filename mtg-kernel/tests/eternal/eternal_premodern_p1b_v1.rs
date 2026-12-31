//! Premodern wave P1b: native rules tests for the cards that complete
//! Enchantress, Replenish, Oath of Druids, Landstill, Psychatog and Grow.
#![cfg(feature = "eternal-fixtures")]

#[path = "eternal_premodern_p1b_v1/untap_choice.rs"]
mod untap_choice;

use mtg_kernel::card_def::{
    card_id_by_name, CardCapability, CardDef, CardType, Keywords, Subtype, TargetSpec, CARD_DEFS,
};
use mtg_kernel::engine::{self, Action, Decision, OptionalCostChoice};
use mtg_kernel::eternal_premodern_p1b_v1::statics as p1b;
use mtg_kernel::event::{self, CommittedEvent, ProposedEvent};
use mtg_kernel::ids::{ObjectId, PlayerId};
use mtg_kernel::mana::ManaColor;
use mtg_kernel::state::{
    AbilitySourceContractV4, GameObject, GameState, ObjectStateV4, StackItemKind, Step, Target,
    Zone,
};

const P0: PlayerId = PlayerId::P0;
const P1: PlayerId = PlayerId::P1;

const P1B_CARDS: [&str; 35] = [
    "Accumulated Knowledge",
    "Argothian Enchantress",
    "Attunement",
    "Aura of Silence",
    "City of Brass",
    "Coastal Tower",
    "Decree of Justice",
    "Decree of Silence",
    "Dust Bowl",
    "Enchantress's Presence",
    "Fact or Fiction",
    "Frantic Search",
    "Intuition",
    "Legacy's Allure",
    "Mana Leak",
    "Mirri's Guile",
    "Mishra's Factory",
    "Opalescence",
    "Parallax Wave",
    "Phyrexian Furnace",
    "Psychatog",
    "Quirion Dryad",
    "Replenish",
    "Rewind",
    "Seal of Cleansing",
    "Serra's Sanctum",
    "Sickening Dreams",
    "Skycloud Expanse",
    "Solitary Confinement",
    "Standstill",
    "Sterling Grove",
    "Treetop Village",
    "Tsabo's Web",
    "Winter's Grasp",
    "Wrath of God",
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
        0x5031_4200_0001,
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

fn mana(state: &GameState, player: PlayerId, color: ManaColor) -> u8 {
    state.players[player.index()].mana_pool[color.pool_index()]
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

fn is_creature(state: &GameState, object: ObjectId) -> bool {
    engine::object_has_type(state, object, CardType::Creature)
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

/// Answers the X announcement of a pending cast with `x`.
fn announce_x(state: &mut GameState, x: u16) {
    match next(state) {
        Decision::ChooseEffectOption { option_count, .. } => {
            assert!(x < option_count, "X {x} of {option_count}");
            act(state, Action::ChooseEffectOption(x));
        }
        other => panic!("expected the X announcement, got {other:?}"),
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

/// Plays to P0's next turn's first main phase, answering upkeep choices with
/// `answer`.
fn to_next_turn(
    state: &mut GameState,
    answer: impl FnMut(&GameState, &Decision) -> Option<Action>,
) {
    let turn = state.turn;
    run_until(
        state,
        |state| state.turn > turn && state.active_player == P0 && state.step == Step::Main1,
        answer,
    );
}

/// Moves `object` to its owner's graveyard, as if destroyed.
fn to_graveyard(state: &mut GameState, object: ObjectId) {
    event::propose_and_commit(state, ProposedEvent::zone_change(object, Zone::Graveyard));
}

/// Puts `object` onto the battlefield under its owner's control, as if an
/// effect did.
fn enter(state: &mut GameState, object: ObjectId) {
    event::propose_and_commit(state, ProposedEvent::zone_change(object, Zone::Battlefield));
}

/// Plays to P0's next upkeep triggers, answering each upkeep option by its
/// source: `pick(source)`.
fn upkeep_options(state: &mut GameState, pick: impl Fn(ObjectId) -> u16) {
    to_next_turn(state, |_, decision| match decision {
        Decision::ChooseEffectOption { source, .. } => {
            Some(Action::ChooseEffectOption(pick(*source)))
        }
        _ => None,
    });
}

/// Deals `amount` damage from `source` to `target`.
fn damage(state: &mut GameState, source: ObjectId, target: Target, amount: i32) {
    event::propose_and_commit(state, ProposedEvent::damage(source, target, amount));
}

// ---- Characteristics -----------------------------------------------------------

#[test]
fn p1b_cards_are_full_with_their_printed_characteristics() {
    for name in P1B_CARDS {
        assert_eq!(def(name).capability, CardCapability::Full, "{name}");
        assert!(!def(name).is_token, "{name}");
    }
    let angel = def("Angel Token");
    assert!(angel.is_token && angel.capability == CardCapability::Full);
    assert!(angel.keywords.has(Keywords::FLYING));
    assert_eq!((angel.power, angel.toughness), (Some(4), Some(4)));
    assert_eq!(angel.subtypes, &[Subtype::Angel]);
    assert!(def("Argothian Enchantress").keywords.has(Keywords::SHROUD));
    assert_eq!(def("Psychatog").subtypes, &[Subtype::Atog]);
    assert!(Subtype::Atog.is_creature_type());
    assert!(def("Coastal Tower").enters_battlefield_tapped);
    assert!(def("Treetop Village").enters_battlefield_tapped);
    assert_eq!(def("Decree of Justice").cost.x_count, 2);
    for name in ["Decree of Justice", "Decree of Silence"] {
        assert_eq!(def(name).activated_abilities.len(), 1, "{name} cycles");
    }
}

// ---- Lands ---------------------------------------------------------------------

#[test]
fn coastal_tower_enters_tapped_and_taps_for_white_or_blue() {
    let mut state = islands();
    let tower = put(&mut state, P0, "Coastal Tower", Zone::Hand);
    next(&mut state);
    act(&mut state, Action::PlayLand(tower));
    assert!(state.objects.get(tower).tapped);
    for color in [ManaColor::W, ManaColor::U] {
        let mut state = islands();
        let tower = put(&mut state, P0, "Coastal Tower", Zone::Battlefield);
        next(&mut state);
        act(&mut state, Action::ActivateManaAbilityChoice(tower, color));
        assert_eq!(mana(&state, P0, color), 1);
    }
}

#[test]
fn city_of_brass_deals_one_damage_whenever_it_becomes_tapped() {
    let mut state = islands();
    let city = put(&mut state, P0, "City of Brass", Zone::Battlefield);
    next(&mut state);
    act(
        &mut state,
        Action::ActivateManaAbilityChoice(city, ManaColor::B),
    );
    assert_eq!(mana(&state, P0, ManaColor::B), 1);
    settled(&mut state);
    assert_eq!(state.players[0].life, 19);
    // Tapped by anything, not only for mana.
    let mut state = islands();
    let city = put(&mut state, P0, "City of Brass", Zone::Battlefield);
    event::propose_and_commit(&mut state, ProposedEvent::tap(city));
    settled(&mut state);
    assert_eq!(state.players[0].life, 19);
}

#[test]
fn city_of_brass_still_deals_damage_after_leaving_before_its_trigger_is_collected() {
    // Tapped and then sacrificed before triggers are collected, as a cost
    // that taps it for mana and sacrifices it does: it still triggers.
    let mut state = islands();
    let city = put(&mut state, P0, "City of Brass", Zone::Battlefield);
    event::propose_and_commit(&mut state, ProposedEvent::tap(city));
    to_graveyard(&mut state, city);
    settled(&mut state);
    assert_eq!(zone(&state, city), Zone::Graveyard);
    assert_eq!(state.players[0].life, 19);
}

/// An effect that taps City of Brass (issue 1479).
#[derive(Clone, Copy, Debug, PartialEq)]
enum TapEffect {
    ManaShort,
    Gigadrowse,
    RishadanPort,
}

/// `defender`'s first main phase, with an untapped City of Brass and Forest.
/// The opponent has `source` and the Islands that pay for it.
struct TapScene {
    state: GameState,
    effect: TapEffect,
    defender: PlayerId,
    city: ObjectId,
    forest: ObjectId,
    source: ObjectId,
    islands: Vec<ObjectId>,
}

/// Takes `action` in the game and in a JSON reload of it. Both must offer the
/// same decisions and reach the same state.
fn act_and_reload(state: &mut GameState, action: Action) -> Decision {
    let before = next(state);
    let mut reloaded: GameState =
        serde_json::from_slice(&serde_json::to_vec(state).unwrap()).unwrap();
    assert_eq!(next(&mut reloaded), before);
    act(state, action.clone());
    act(&mut reloaded, action);
    let after = next(state);
    assert_eq!(next(&mut reloaded), after);
    assert_eq!(*state, reloaded);
    after
}

impl TapScene {
    fn new(effect: TapEffect, defender: PlayerId) -> Self {
        let mut state = islands();
        state.active_player = defender;
        state.priority_player = defender;
        let city = put(&mut state, defender, "City of Brass", Zone::Battlefield);
        let forest = put(&mut state, defender, "Forest", Zone::Battlefield);
        // Gigadrowse could be replicated once, so not replicating is a choice.
        let (name, from, lands) = match effect {
            TapEffect::ManaShort => ("Mana Short", Zone::Hand, 3),
            TapEffect::Gigadrowse => ("Gigadrowse", Zone::Hand, 2),
            TapEffect::RishadanPort => ("Rishadan Port", Zone::Battlefield, 1),
        };
        let caster = defender.opponent();
        let source = put(&mut state, caster, name, from);
        let islands = (0..lands)
            .map(|_| put(&mut state, caster, "Island", Zone::Battlefield))
            .collect();
        TapScene {
            state,
            effect,
            defender,
            city,
            forest,
            source,
            islands,
        }
    }

    /// The defender, who has priority, taps the City for black mana.
    fn tap_city_for_mana(&mut self) {
        act_and_reload(
            &mut self.state,
            Action::ActivateManaAbilityChoice(self.city, ManaColor::B),
        );
        assert!(self.state.objects.get(self.city).tapped);
        assert_eq!(mana(&self.state, self.defender, ManaColor::B), 1);
    }

    /// The defender passes, then the opponent pays for the effect.
    fn use_effect(&mut self) {
        let caster = self.defender.opponent();
        act_and_reload(&mut self.state, Action::Pass);
        assert_eq!(self.state.priority_player, caster);
        let (action, kind) = if self.effect == TapEffect::RishadanPort {
            assert!(activatable(&mut self.state, self.source, 0));
            (
                Action::ActivateAbility(self.source, 0),
                StackItemKind::ActivatedAbility,
            )
        } else {
            assert!(castable(&mut self.state, self.source));
            (Action::CastSpell(self.source), StackItemKind::Spell)
        };
        let target = if self.effect == TapEffect::ManaShort {
            Target::Player(self.defender)
        } else {
            Target::Object(self.city)
        };
        let mut decision = act_and_reload(&mut self.state, action);
        loop {
            let answer = match decision {
                Decision::ChooseTargets { legal_targets, .. } => {
                    assert!(legal_targets.contains(&target), "{legal_targets:?}");
                    Action::ChooseTarget(target)
                }
                Decision::ChooseEffectOption { option_count, .. } => {
                    assert_eq!(self.effect, TapEffect::Gigadrowse);
                    assert_eq!(option_count, 2, "replicate it zero times or once");
                    Action::ChooseEffectOption(0)
                }
                Decision::CastSpellOrPass { player, .. } => {
                    assert_eq!(player, caster);
                    break;
                }
                other => panic!("unexpected choice: {other:?}"),
            };
            decision = act_and_reload(&mut self.state, answer);
        }

        assert_eq!(self.state.stack.len(), 1);
        let item = self.state.stack.last().unwrap();
        assert_eq!((item.source, item.kind), (self.source, kind));
        assert_eq!(item.controller, caster);
        assert_eq!(item.targets, [target]);
        let paid = self
            .islands
            .iter()
            .filter(|&&land| self.state.objects.get(land).tapped)
            .count();
        let cost = if self.effect == TapEffect::ManaShort {
            3
        } else {
            1
        };
        assert_eq!(paid, cost);
        assert_eq!(self.state.players[caster.index()].mana_pool, [0; 6]);
        // The Port's own cost is the only tap of the source.
        let is_port = self.effect == TapEffect::RishadanPort;
        assert_eq!(self.state.objects.get(self.source).tapped, is_port);
        assert_eq!(self.taps_of_source(), usize::from(is_port));
    }

    fn taps_of_source(&self) -> usize {
        let tap = CommittedEvent::Tap {
            object: self.source,
        };
        let history = &self.state.engine.event_history;
        history.iter().filter(|event| **event == tap).count()
    }

    /// Both players pass until the stack is empty. Returns how many of the
    /// City's triggers were on the stack.
    fn resolve(&mut self) -> usize {
        let city = AbilitySourceContractV4::capture(&self.state, self.city);
        let mut triggers = Vec::new();
        for _ in 0..16 {
            let decision = next(&mut self.state);
            assert!(
                matches!(decision, Decision::CastSpellOrPass { .. }),
                "{decision:?}"
            );
            for item in &self.state.stack {
                if item.kind != StackItemKind::TriggeredAbility {
                    continue;
                }
                assert_eq!(item.source, self.city);
                assert_eq!(item.controller, self.defender);
                assert_eq!(item.v4.ability_source_contract, Some(city));
                if !triggers.contains(&item.v4.stack_item_id) {
                    triggers.push(item.v4.stack_item_id);
                }
            }
            if self.state.stack.is_empty() {
                assert!(self.state.engine.pending_triggers.is_empty());
                return triggers.len();
            }
            act_and_reload(&mut self.state, Action::Pass);
        }
        panic!("the stack never emptied");
    }

    fn city_tap(&self) -> CommittedEvent {
        CommittedEvent::Tap { object: self.city }
    }

    fn city_damage(&self) -> CommittedEvent {
        CommittedEvent::Damage {
            source: self.city,
            target: Target::Player(self.defender),
            amount: 1,
        }
    }

    /// The Forest's tap, which only Mana Short causes.
    fn forest_tap(&self) -> Option<CommittedEvent> {
        (self.effect == TapEffect::ManaShort).then_some(CommittedEvent::Tap {
            object: self.forest,
        })
    }

    /// Checks every tap of the defender's lands and all damage this game, in
    /// order, then the defender's life, lands and black mana.
    fn check(&self, expected: Vec<CommittedEvent>, life: i32, black: u8) {
        let events: Vec<CommittedEvent> = self
            .state
            .engine
            .event_history
            .iter()
            .filter(|event| match event {
                CommittedEvent::Tap { object } => *object == self.city || *object == self.forest,
                CommittedEvent::Damage { .. } => true,
                _ => false,
            })
            .cloned()
            .collect();
        assert_eq!(events, expected);
        assert_eq!(
            self.taps_of_source(),
            usize::from(self.effect == TapEffect::RishadanPort)
        );
        let seat = &self.state.players[self.defender.index()];
        assert_eq!(seat.life, life);
        let mut pool = [0; 6];
        pool[ManaColor::B.pool_index()] = black;
        assert_eq!(seat.mana_pool, pool);
        let caster = self.defender.opponent();
        assert_eq!(self.state.players[caster.index()].life, 20);
        assert!(self.state.objects.get(self.city).tapped);
        assert_eq!(zone(&self.state, self.city), Zone::Battlefield);
        assert_eq!(
            self.state.objects.get(self.forest).tapped,
            self.effect == TapEffect::ManaShort
        );
    }

    /// The City's floating mana, which only Mana Short empties.
    fn floating(&self) -> u8 {
        u8::from(self.effect != TapEffect::ManaShort)
    }
}

/// The City was tapped for mana and its trigger resolved before the effect.
fn check_already_tapped_city(effect: TapEffect) {
    for defender in [P0, P1] {
        let mut scene = TapScene::new(effect, defender);
        scene.tap_city_for_mana();
        assert_eq!(scene.resolve(), 1);
        assert_eq!(scene.state.players[defender.index()].life, 19);
        scene.use_effect();
        assert_eq!(scene.resolve(), 0, "the City did not become tapped again");
        let mut events = vec![scene.city_tap(), scene.city_damage()];
        events.extend(scene.forest_tap());
        scene.check(events, 19, scene.floating());
    }
}

/// The City is tapped for mana while the effect waits on the stack.
fn check_city_tapped_in_response(effect: TapEffect) {
    for defender in [P0, P1] {
        let mut scene = TapScene::new(effect, defender);
        scene.use_effect();
        assert!(!scene.state.objects.get(scene.city).tapped);
        act_and_reload(&mut scene.state, Action::Pass);
        assert_eq!(scene.state.priority_player, defender);
        scene.tap_city_for_mana();
        assert_eq!(scene.state.stack.len(), 2);
        assert_eq!(scene.resolve(), 1, "only the mana ability tapped the City");
        let mut events = vec![scene.city_tap(), scene.city_damage()];
        events.extend(scene.forest_tap());
        scene.check(events, 19, scene.floating());
    }
}

/// Control: the effect taps an untapped City.
fn check_untapped_city(effect: TapEffect) {
    for defender in [P0, P1] {
        let mut scene = TapScene::new(effect, defender);
        scene.use_effect();
        assert_eq!(scene.resolve(), 1);
        let mut events = vec![scene.city_tap()];
        events.extend(scene.forest_tap());
        events.push(scene.city_damage());
        scene.check(events, 19, 0);
    }
}

/// Control: the effect taps a City that untapped after making mana.
fn check_city_after_untapping(effect: TapEffect) {
    for defender in [P0, P1] {
        let mut scene = TapScene::new(effect, defender);
        scene.tap_city_for_mana();
        assert_eq!(scene.resolve(), 1);
        let turn = scene.state.turn;
        run_until(
            &mut scene.state,
            |state| {
                state.turn > turn && state.active_player == defender && state.step == Step::Main1
            },
            |_, _| None,
        );
        assert!(!scene.state.objects.get(scene.city).tapped);
        assert_eq!(scene.state.players[defender.index()].life, 19);
        scene.use_effect();
        assert_eq!(scene.resolve(), 1);
        let mut events = vec![scene.city_tap(), scene.city_damage(), scene.city_tap()];
        events.extend(scene.forest_tap());
        events.push(scene.city_damage());
        scene.check(events, 18, 0);
    }
}

#[test]
fn issue1479_mana_short_does_not_tap_a_tapped_city_again() {
    check_already_tapped_city(TapEffect::ManaShort);
}

#[test]
fn issue1479_gigadrowse_does_not_tap_a_tapped_city_again() {
    check_already_tapped_city(TapEffect::Gigadrowse);
}

#[test]
fn issue1479_rishadan_port_does_not_tap_a_tapped_city_again() {
    check_already_tapped_city(TapEffect::RishadanPort);
}

#[test]
fn issue1479_mana_short_finds_the_city_tapped_in_response() {
    check_city_tapped_in_response(TapEffect::ManaShort);
}

#[test]
fn issue1479_gigadrowse_finds_the_city_tapped_in_response() {
    check_city_tapped_in_response(TapEffect::Gigadrowse);
}

#[test]
fn issue1479_rishadan_port_finds_the_city_tapped_in_response() {
    check_city_tapped_in_response(TapEffect::RishadanPort);
}

#[test]
fn issue1479_mana_short_taps_an_untapped_city_once() {
    check_untapped_city(TapEffect::ManaShort);
}

#[test]
fn issue1479_gigadrowse_taps_an_untapped_city_once() {
    check_untapped_city(TapEffect::Gigadrowse);
}

#[test]
fn issue1479_rishadan_port_taps_an_untapped_city_once() {
    check_untapped_city(TapEffect::RishadanPort);
}

#[test]
fn issue1479_mana_short_taps_the_city_again_after_it_untaps() {
    check_city_after_untapping(TapEffect::ManaShort);
}

#[test]
fn issue1479_gigadrowse_taps_the_city_again_after_it_untaps() {
    check_city_after_untapping(TapEffect::Gigadrowse);
}

#[test]
fn issue1479_rishadan_port_taps_the_city_again_after_it_untaps() {
    check_city_after_untapping(TapEffect::RishadanPort);
}

/// Gigadrowse is replicated once and the copy keeps the City as its target.
/// The copy taps the City, so the original finds it tapped.
#[test]
fn issue1479_gigadrowse_copy_and_original_tap_the_same_city_once() {
    for defender in [P0, P1] {
        let caster = defender.opponent();
        let mut scene = TapScene::new(TapEffect::Gigadrowse, defender);
        let target = Target::Object(scene.city);
        act_and_reload(&mut scene.state, Action::Pass);
        assert!(castable(&mut scene.state, scene.source));
        let mut decision = act_and_reload(&mut scene.state, Action::CastSpell(scene.source));
        let mut copies = Vec::new();
        let mut kept = 0;
        // Each City trigger, with whether the original spell was still
        // waiting to resolve when the trigger went on the stack.
        let mut triggers = Vec::new();
        let mut waiting = Vec::new();
        for _ in 0..32 {
            let original = scene
                .state
                .stack
                .iter()
                .find(|item| item.source == scene.source && item.kind == StackItemKind::Spell);
            let original_waits = original.is_some();
            for item in &scene.state.stack {
                let id = item.v4.stack_item_id;
                if item.is_copy && !copies.contains(&id) {
                    assert_eq!(item.controller, caster);
                    assert_eq!(item.targets, [target]);
                    assert!(original_waits, "the copy resolves first");
                    copies.push(id);
                }
                if item.source == scene.city && !triggers.contains(&id) {
                    assert_eq!(item.kind, StackItemKind::TriggeredAbility);
                    assert_eq!(item.controller, defender);
                    if triggers.is_empty() {
                        let original = original.expect("the original waits below the trigger");
                        assert_eq!(original.targets, [target], "it still targets the City");
                    }
                    triggers.push(id);
                    waiting.push(original_waits);
                }
            }
            let answer = match decision {
                Decision::ChooseTargets { legal_targets, .. } => {
                    assert!(legal_targets.contains(&target), "{legal_targets:?}");
                    Action::ChooseTarget(target)
                }
                Decision::ChooseEffectOption { option_count, .. } => {
                    assert_eq!(option_count, 2, "replicate it zero times or once");
                    Action::ChooseEffectOption(1)
                }
                Decision::ChooseEffectTargets {
                    player, can_finish, ..
                } => {
                    assert_eq!(player, caster);
                    assert!(can_finish, "the copy may keep its target");
                    kept += 1;
                    Action::FinishEffectSelection
                }
                Decision::CastSpellOrPass { .. } if scene.state.stack.is_empty() => break,
                Decision::CastSpellOrPass { .. } => Action::Pass,
                other => panic!("unexpected choice: {other:?}"),
            };
            decision = act_and_reload(&mut scene.state, answer);
        }
        assert!(scene.state.stack.is_empty());
        assert!(scene.state.engine.pending_triggers.is_empty());
        assert_eq!((copies.len(), kept), (1, 1));
        assert_eq!(waiting, [true], "only the copy tapped the City");
        for &island in &scene.islands {
            assert!(scene.state.objects.get(island).tapped, "both {{U}} paid");
        }
        assert_eq!(scene.state.players[caster.index()].mana_pool, [0; 6]);
        assert_eq!(zone(&scene.state, scene.source), Zone::Graveyard);
        scene.check(vec![scene.city_tap(), scene.city_damage()], 19, 0);
    }
}

#[test]
fn issue1479_harrier_strix_does_not_tap_a_tapped_city_again() {
    for player in [P0, P1] {
        let mut state = islands();
        state.active_player = player;
        state.priority_player = player;
        let city = put(&mut state, player, "City of Brass", Zone::Battlefield);
        let strix = put(&mut state, player, "Harrier Strix", Zone::Hand);
        act_and_reload(
            &mut state,
            Action::ActivateManaAbilityChoice(city, ManaColor::U),
        );
        settled(&mut state);
        assert_eq!(state.players[player.index()].life, 19);
        assert!(castable(&mut state, strix));
        act_and_reload(&mut state, Action::CastSpell(strix));
        assert_eq!(state.players[player.index()].mana_pool, [0; 6]);
        match settle(&mut state) {
            Some(Decision::ChooseTargets { legal_targets, .. }) => {
                assert!(legal_targets.contains(&Target::Object(city)));
            }
            other => panic!("expected the enters trigger's target, got {other:?}"),
        }
        act_and_reload(&mut state, Action::ChooseTarget(Target::Object(city)));
        settled(&mut state);
        let events: Vec<CommittedEvent> = state
            .engine
            .event_history
            .iter()
            .filter(|event| {
                matches!(
                    event,
                    CommittedEvent::Tap { .. } | CommittedEvent::Damage { .. }
                )
            })
            .cloned()
            .collect();
        assert_eq!(
            events,
            [
                CommittedEvent::Tap { object: city },
                CommittedEvent::Damage {
                    source: city,
                    target: Target::Player(player),
                    amount: 1,
                },
            ]
        );
        assert_eq!(state.players[player.index()].life, 19);
        assert!(state.objects.get(city).tapped);
        assert_eq!(zone(&state, strix), Zone::Battlefield);
    }
}

#[test]
fn serras_sanctum_adds_white_for_each_enchantment() {
    let mut state = islands();
    let sanctum = put(&mut state, P0, "Serra's Sanctum", Zone::Battlefield);
    put(&mut state, P0, "Mirri's Guile", Zone::Battlefield);
    put(&mut state, P0, "Seal of Cleansing", Zone::Battlefield);
    put(&mut state, P1, "Standstill", Zone::Battlefield);
    next(&mut state);
    act(&mut state, Action::ActivateManaAbility(sanctum));
    assert_eq!(mana(&state, P0, ManaColor::W), 2);
    assert!(def("Serra's Sanctum")
        .supertypes
        .contains(&mtg_kernel::card_def::Supertype::Legendary));
}

#[test]
fn skycloud_expanse_filters_one_mana_into_white_and_blue() {
    let mut state = islands();
    let expanse = put(&mut state, P0, "Skycloud Expanse", Zone::Battlefield);
    next(&mut state);
    assert!(
        engine::step(&mut state.clone(), Action::ActivateManaAbility(expanse)).is_err(),
        "no free mana ability"
    );
    pool(&mut state, P0, &[], 1);
    next(&mut state);
    act(&mut state, Action::ActivateManaAbility(expanse));
    assert!(state.objects.get(expanse).tapped);
    assert_eq!(mana(&state, P0, ManaColor::W), 1);
    assert_eq!(mana(&state, P0, ManaColor::U), 1);
    assert_eq!(mana(&state, P0, ManaColor::C), 0);
}

#[test]
fn mishras_factory_animates_and_pumps_assembly_workers() {
    let mut state = islands();
    let factory = put(&mut state, P0, "Mishra's Factory", Zone::Battlefield);
    let other = put(&mut state, P0, "Mishra's Factory", Zone::Battlefield);
    assert!(!is_creature(&state, factory));
    pool(&mut state, P0, &[], 2);
    activate(&mut state, factory, 0, &[]);
    settled(&mut state);
    assert!(is_creature(&state, factory));
    assert!(engine::object_has_type(&state, factory, CardType::Artifact));
    assert!(engine::object_has_type(&state, factory, CardType::Land));
    assert!(engine::has_effective_subtype(
        &state,
        factory,
        Subtype::AssemblyWorker
    ));
    assert_eq!(power_toughness(&state, factory), (2, 2));
    // The other Factory taps to pump it; an unanimated Factory isn't a
    // legal target.
    act(&mut state, Action::ActivateAbility(other, 1));
    match next(&mut state) {
        Decision::ChooseTargets { legal_targets, .. } => {
            assert_eq!(legal_targets, vec![Target::Object(factory)]);
            act(&mut state, Action::ChooseTarget(Target::Object(factory)));
        }
        other => panic!("expected targets, got {other:?}"),
    }
    settled(&mut state);
    assert_eq!(power_toughness(&state, factory), (3, 3));
    assert!(state.objects.get(other).tapped);
}

#[test]
fn treetop_village_enters_tapped_and_becomes_a_trampling_ape() {
    let mut state = islands();
    let village = put(&mut state, P0, "Treetop Village", Zone::Hand);
    next(&mut state);
    act(&mut state, Action::PlayLand(village));
    assert!(state.objects.get(village).tapped);

    let mut state = islands();
    let village = put(&mut state, P0, "Treetop Village", Zone::Battlefield);
    pool(&mut state, P0, &[ManaColor::G], 1);
    activate(&mut state, village, 0, &[]);
    settled(&mut state);
    assert!(is_creature(&state, village));
    assert_eq!(power_toughness(&state, village), (3, 3));
    assert!(keyword(&state, village, Keywords::TRAMPLE));
    assert!(engine::has_effective_subtype(&state, village, Subtype::Ape));
    assert_eq!(
        engine::object_color_mask(&state, village),
        mtg_kernel::card_def::mana_color_mask(ManaColor::G)
    );
}

#[test]
fn dust_bowl_sacrifices_a_land_to_destroy_a_nonbasic_land() {
    let mut state = islands();
    let bowl = put(&mut state, P0, "Dust Bowl", Zone::Battlefield);
    let fodder = put(&mut state, P0, "Island", Zone::Battlefield);
    let tower = put(&mut state, P1, "Coastal Tower", Zone::Battlefield);
    let basic = put(&mut state, P1, "Island", Zone::Battlefield);
    pool(&mut state, P0, &[], 3);
    assert!(activatable(&mut state, bowl, 0));
    act(&mut state, Action::ActivateAbility(bowl, 0));
    match next(&mut state) {
        Decision::ChooseTargets { legal_targets, .. } => {
            assert!(legal_targets.contains(&Target::Object(tower)));
            assert!(!legal_targets.contains(&Target::Object(basic)));
            act(&mut state, Action::ChooseTarget(Target::Object(tower)));
        }
        other => panic!("expected targets, got {other:?}"),
    }
    settle_with(&mut state, |_, decision| match decision {
        Decision::ChooseCostTargets { candidates, .. } => {
            assert!(candidates.contains(&fodder));
            Action::ChooseCostTarget(fodder)
        }
        other => first_answer(other),
    });
    assert_eq!(zone(&state, fodder), Zone::Graveyard);
    assert_eq!(zone(&state, tower), Zone::Graveyard);
    assert!(state.objects.get(bowl).tapped);
}

// ---- Spells --------------------------------------------------------------------

#[test]
fn accumulated_knowledge_counts_its_name_in_all_graveyards() {
    let mut state = islands();
    put(&mut state, P1, "Accumulated Knowledge", Zone::Graveyard);
    put(&mut state, P0, "Accumulated Knowledge", Zone::Graveyard);
    let knowledge = put(&mut state, P0, "Accumulated Knowledge", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::U], 1);
    cast(&mut state, knowledge, &[]);
    let mut replay: GameState =
        serde_json::from_slice(&serde_json::to_vec(&state).unwrap()).unwrap();
    for branch in [&mut state, &mut replay] {
        settled(branch);
        // One, then one for each of the two in graveyards. The resolving
        // physical Knowledge does not join its graveyard until both finish.
        assert_eq!(branch.players[0].hand.len(), 3);
        assert_eq!(zone(branch, knowledge), Zone::Graveyard);
    }
    assert_eq!(state.state_hash(), replay.state_hash());
}

#[test]
fn accumulated_knowledge_restores_under_the_commandeering_controller_both_seats() {
    for caster in [P0, P1] {
        let new_controller = caster.opponent();
        let mut state = islands();
        state.active_player = caster;
        state.priority_player = caster;
        for player in [P0, P1] {
            put(&mut state, player, "Accumulated Knowledge", Zone::Graveyard);
        }

        let knowledge = put(&mut state, caster, "Accumulated Knowledge", Zone::Hand);
        pool(&mut state, caster, &[ManaColor::U], 1);
        cast(&mut state, knowledge, &[]);
        assert!(
            matches!(next(&mut state), Decision::CastSpellOrPass { player, .. } if player == caster)
        );
        let original = state
            .stack
            .last()
            .expect("Knowledge was paid and put on the stack");
        assert_eq!(original.source, knowledge);
        assert_eq!(original.controller, caster);
        assert!(original.targets.is_empty());
        let item_id = original.v4.stack_item_id;

        act(&mut state, Action::Pass);
        let commandeer = put(&mut state, new_controller, "Commandeer", Zone::Hand);
        pool(&mut state, new_controller, &[ManaColor::U; 2], 5);
        cast(&mut state, commandeer, &[Target::Object(knowledge)]);
        run_until(
            &mut state,
            |state| {
                state.stack.iter().any(|item| {
                    item.v4.stack_item_id == item_id && item.controller == new_controller
                })
            },
            |_, _| None,
        );
        assert_eq!(zone(&state, commandeer), Zone::Graveyard);
        let stolen = state
            .stack
            .last()
            .expect("the transferred Knowledge still awaits resolution");
        assert_eq!(stolen.source, knowledge);
        assert_eq!(stolen.v4.stack_item_id, item_id);
        assert_eq!(stolen.controller, new_controller);
        assert!(stolen.targets.is_empty());
        assert_eq!(state.objects.get(knowledge).owner, caster);
        assert_eq!(state.objects.get(knowledge).controller, new_controller);
        let caster_library = state.players[caster.index()].library.len();
        let new_controller_library = state.players[new_controller.index()].library.len();

        let mut restored: GameState =
            serde_json::from_value(serde_json::to_value(&state).unwrap()).unwrap();
        assert_eq!(restored.state_hash(), state.state_hash());
        for branch in [&mut state, &mut restored] {
            settled(branch);
            let original_player = &branch.players[caster.index()];
            let drawing_player = &branch.players[new_controller.index()];
            assert!(original_player.hand.is_empty());
            assert_eq!(original_player.library.len(), caster_library);
            assert!(original_player.graveyard.contains(&knowledge));
            assert!(!drawing_player.graveyard.contains(&knowledge));
            assert_eq!(drawing_player.hand.len(), 3);
            assert_eq!(drawing_player.library.len(), new_controller_library - 3);
            assert_eq!(zone(branch, knowledge), Zone::Graveyard);
        }
        assert_eq!(state.state_hash(), restored.state_hash());
    }
}

#[test]
fn mana_leak_counters_unless_its_controller_pays_three() {
    let mut state = islands();
    let seal = put(&mut state, P1, "Seal of Cleansing", Zone::Hand);
    let leak = put(&mut state, P0, "Mana Leak", Zone::Hand);
    state.active_player = P1;
    state.priority_player = P1;
    pool(&mut state, P1, &[ManaColor::W], 1);
    cast(&mut state, seal, &[]);
    pool(&mut state, P0, &[ManaColor::U], 1);
    match next(&mut state) {
        Decision::CastSpellOrPass { .. } => act(&mut state, Action::Pass),
        other => panic!("{other:?}"),
    }
    cast(&mut state, leak, &[Target::Object(seal)]);
    settle_with(&mut state, |_, decision| first_answer(decision));
    assert_eq!(zone(&state, seal), Zone::Graveyard, "P1 could not pay");
}

#[test]
fn rewind_counters_and_untaps_up_to_four_lands() {
    let mut state = islands();
    let lands: Vec<ObjectId> = (0..4)
        .map(|_| put(&mut state, P0, "Island", Zone::Battlefield))
        .collect();
    let seal = put(&mut state, P1, "Seal of Cleansing", Zone::Hand);
    let rewind = put(&mut state, P0, "Rewind", Zone::Hand);
    state.active_player = P1;
    state.priority_player = P1;
    pool(&mut state, P1, &[ManaColor::W], 1);
    cast(&mut state, seal, &[]);
    match next(&mut state) {
        Decision::CastSpellOrPass { .. } => act(&mut state, Action::Pass),
        other => panic!("{other:?}"),
    }
    for &land in &lands {
        act(&mut state, Action::ActivateManaAbility(land));
    }
    assert!(lands.iter().all(|&land| state.objects.get(land).tapped));
    cast(&mut state, rewind, &[Target::Object(seal)]);
    let mut untapped = Vec::new();
    settle_with(&mut state, |_, decision| match decision {
        Decision::ChooseEffectTargets { legal_targets, .. }
            if untapped.len() < 4
                && legal_targets
                    .iter()
                    .any(|target| !untapped.contains(target)) =>
        {
            let target = *legal_targets
                .iter()
                .find(|target| !untapped.contains(*target))
                .unwrap();
            untapped.push(target);
            Action::ChooseEffectTarget(target)
        }
        other => first_answer(other),
    });
    assert_eq!(zone(&state, seal), Zone::Graveyard);
    assert!(lands.iter().all(|&land| !state.objects.get(land).tapped));
}

#[test]
fn frantic_search_draws_two_discards_two_and_untaps_three_lands() {
    let mut state = islands();
    let lands: Vec<ObjectId> = (0..3)
        .map(|_| put(&mut state, P0, "Island", Zone::Battlefield))
        .collect();
    let search = put(&mut state, P0, "Frantic Search", Zone::Hand);
    next(&mut state);
    for &land in &lands {
        act(&mut state, Action::ActivateManaAbility(land));
    }
    cast(&mut state, search, &[]);
    let mut untapped = Vec::new();
    settle_with(&mut state, |_, decision| match decision {
        Decision::ChooseEffectTargets { legal_targets, .. }
            if legal_targets
                .iter()
                .any(|target| !untapped.contains(target)) =>
        {
            let target = *legal_targets
                .iter()
                .find(|target| !untapped.contains(*target))
                .unwrap();
            untapped.push(target);
            Action::ChooseEffectTarget(target)
        }
        other => first_answer(other),
    });
    assert_eq!(state.players[0].hand.len(), 0, "drew two, discarded two");
    assert_eq!(state.players[0].graveyard.len(), 3);
    assert!(lands.iter().all(|&land| !state.objects.get(land).tapped));
}

#[test]
fn frantic_search_refuses_a_restored_discard_that_skips_its_draw_and_untap() {
    // A miracle first draw defers captures, so Frantic Search's last
    // instruction, its discard, waits inside the resolution once reached.
    // A restored snapshot that stages that discard at the reveal, before the
    // second draw and the untap, is refused.
    let mut state = islands();
    let lands: Vec<ObjectId> = (0..3)
        .map(|_| put(&mut state, P0, "Island", Zone::Battlefield))
        .collect();
    let terminus = put(&mut state, P0, "Terminus", Zone::Library);
    let search = put(&mut state, P0, "Frantic Search", Zone::Hand);
    // A third card in hand makes the discard of two a real choice, so it
    // waits for its Discard decision instead of taking the whole hand.
    put(&mut state, P0, "Island", Zone::Hand);
    next(&mut state);
    for &land in &lands {
        act(&mut state, Action::ActivateManaAbility(land));
    }
    cast(&mut state, search, &[]);
    let mut revealing = None;
    let mut discarding = None;
    let mut untapped = Vec::new();
    settle_with(&mut state, |state, decision| match decision {
        Decision::ChooseEffectOption { source, .. } if source == terminus => {
            revealing.get_or_insert_with(|| state.clone());
            Action::ChooseEffectOption(0)
        }
        Decision::ChooseEffectTargets { legal_targets, .. }
            if legal_targets
                .iter()
                .any(|target| !untapped.contains(target)) =>
        {
            let target = *legal_targets
                .iter()
                .find(|target| !untapped.contains(*target))
                .unwrap();
            untapped.push(target);
            Action::ChooseEffectTarget(target)
        }
        other => {
            if matches!(other, Decision::Discard { .. }) {
                discarding.get_or_insert_with(|| state.clone());
            }
            first_answer(other)
        }
    });
    assert_eq!(state.players[0].hand.len(), 1, "drew two, discarded two");
    let revealing = revealing.expect("the first draw is a miracle reveal");
    let discarding = discarding.expect("the discard waits inside the resolution");
    assert_eq!(
        revealing.players[0].hand.len(),
        2,
        "one card drawn at the reveal"
    );
    let reached = discarding.engine.pending_discard.clone().unwrap();
    let engine::DiscardResume::FinishEffectContinuation {
        stack_item_id,
        path,
        ..
    } = reached.resume.clone()
    else {
        panic!("the discard resumes its resolution");
    };
    let mut forged = revealing.clone();
    forged.engine.pending_effect.as_mut().unwrap().frames = discarding
        .engine
        .pending_effect
        .as_ref()
        .unwrap()
        .frames
        .clone();
    assert!(forged.eternal_v1.as_ref().unwrap().e7b.dredge_deferring);
    let original_hand = forged.players[0]
        .hand
        .iter()
        .map(|&object| mtg_kernel::effect::EffectObjectBinding {
            object,
            expected_zone: Zone::Hand,
            expected_zone_change_count: forged.objects.get(object).zone_change_count,
        })
        .collect();
    forged.engine.pending_discard = Some(engine::PendingDiscard {
        player: P0,
        count: reached.count,
        resume: engine::DiscardResume::FinishEffectContinuation {
            stack_item_id,
            path,
            original_hand,
        },
    });
    // The reveal is answered first; the restored discard is refused next.
    engine::step(&mut forged, Action::ChooseEffectOption(0)).unwrap();
    assert!(matches!(
        engine::advance_until_decision(&mut forged),
        Decision::Halted { .. }
    ));
}

#[test]
fn fact_or_fiction_lets_the_opponent_split_and_the_caster_choose() {
    let mut state = game(&["Island", "Forest", "Plains", "Swamp", "Mountain", "Island"]);
    let top: Vec<ObjectId> = state.players[0].library.iter().copied().take(5).collect();
    let fact = put(&mut state, P0, "Fact or Fiction", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::U], 3);
    cast(&mut state, fact, &[]);
    // The opponent puts the top card alone in a pile.
    match settle(&mut state) {
        Some(Decision::ChooseEffectTargets {
            player,
            legal_targets,
            ..
        }) => {
            assert_eq!(player, P1);
            assert_eq!(legal_targets.len(), 5);
            act(
                &mut state,
                Action::ChooseEffectTarget(Target::Object(top[0])),
            );
            act(&mut state, Action::FinishEffectSelection);
        }
        other => panic!("expected the split, got {other:?}"),
    }
    // The caster points at a card of the four-card pile.
    match next(&mut state) {
        Decision::ChooseEffectTargets { player, .. } => {
            assert_eq!(player, P0);
            act(
                &mut state,
                Action::ChooseEffectTarget(Target::Object(top[1])),
            );
        }
        other => panic!("expected the pile choice, got {other:?}"),
    }
    settle_with(&mut state, |_, decision| first_answer(decision));
    for &card in &top[1..] {
        assert_eq!(zone(&state, card), Zone::Hand);
    }
    assert_eq!(zone(&state, top[0]), Zone::Graveyard);
}

#[test]
fn intuition_lets_the_target_opponent_choose_the_card_to_hand() {
    let mut state = game(&["Island"; 10]);
    let wanted = put(&mut state, P0, "Opalescence", Zone::Library);
    let second = put(&mut state, P0, "Replenish", Zone::Library);
    let third = put(&mut state, P0, "Parallax Wave", Zone::Library);
    let intuition = put(&mut state, P0, "Intuition", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::U], 2);
    cast(&mut state, intuition, &[Target::Player(P1)]);
    let mut found = 0;
    settle_with(&mut state, |state, decision| match decision {
        Decision::ChooseEffectTargets {
            player,
            legal_targets,
            ..
        } if player == P0 => {
            let target = [third, second, wanted][found];
            found += 1;
            assert!(legal_targets.contains(&Target::Object(target)));
            Action::ChooseEffectTarget(Target::Object(target))
        }
        Decision::ChooseEffectTargets {
            player,
            legal_targets,
            ..
        } => {
            assert_eq!(player, P1);
            assert_eq!(legal_targets.len(), 3);
            for observer in [P0, P1] {
                let known: Vec<ObjectId> = state
                    .known_library_cards(observer, P0)
                    .iter()
                    .map(|entry| entry.object)
                    .collect();
                assert_eq!(known.len(), 3, "observer={observer:?}");
                for card in [wanted, second, third] {
                    assert!(known.contains(&card), "observer={observer:?}");
                }
            }
            Action::ChooseEffectTarget(Target::Object(second))
        }
        other => first_answer(other),
    });
    assert_eq!(zone(&state, second), Zone::Hand);
    assert_eq!(zone(&state, wanted), Zone::Graveyard);
    assert_eq!(zone(&state, third), Zone::Graveyard);
}

#[test]
fn sickening_dreams_discards_x_cards_for_x_damage_to_everything() {
    let mut state = islands();
    let elves = put(&mut state, P1, "Llanowar Elves", Zone::Battlefield);
    let tog = put(&mut state, P0, "Psychatog", Zone::Battlefield);
    // A 3/4, so it survives the damage.
    state.objects.get_mut(tog).counters.plus1_plus1 = 2;
    put(&mut state, P0, "Island", Zone::Hand);
    put(&mut state, P0, "Island", Zone::Hand);
    put(&mut state, P0, "Island", Zone::Hand);
    let dreams = put(&mut state, P0, "Sickening Dreams", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::B], 1);
    assert!(castable(&mut state, dreams));
    act(&mut state, Action::CastSpell(dreams));
    // X from 0 to the three cards in hand.
    match next(&mut state) {
        Decision::ChooseEffectOption { option_count, .. } => assert_eq!(option_count, 4),
        other => panic!("expected X, got {other:?}"),
    }
    act(&mut state, Action::ChooseEffectOption(2));
    settle_with(&mut state, |_, decision| first_answer(decision));
    assert_eq!(state.players[0].hand.len(), 1, "discarded two");
    assert_eq!(state.players[0].life, 18);
    assert_eq!(state.players[1].life, 18);
    assert_eq!(zone(&state, elves), Zone::Graveyard);
    assert_eq!(state.objects.get(tog).damage, 2);
}

#[test]
fn decree_of_justice_makes_angels_and_cycles_for_soldiers() {
    let mut state = islands();
    let decree = put(&mut state, P0, "Decree of Justice", Zone::Hand);
    // X = 1: {1}{1}{2}{W}{W}.
    pool(&mut state, P0, &[ManaColor::W, ManaColor::W], 4);
    act(&mut state, Action::CastSpell(decree));
    announce_x(&mut state, 1);
    settled(&mut state);
    let angels = controls(&state, P0, "Angel Token");
    assert_eq!(angels.len(), 1);
    assert_eq!(power_toughness(&state, angels[0]), (4, 4));
    assert!(keyword(&state, angels[0], Keywords::FLYING));

    // Cycling for {2}{W}, then paying {2} for two Soldiers.
    let mut state = islands();
    let decree = put(&mut state, P0, "Decree of Justice", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::W], 4);
    activate(&mut state, decree, 0, &[]);
    // Options: decline, X = 1, X = 2.
    settle_picking(&mut state, 2, None);
    assert_eq!(controls(&state, P0, "Soldier Token").len(), 2);
    assert_eq!(state.players[0].hand.len(), 1, "cycling drew a card");
    assert_eq!(zone(&state, decree), Zone::Graveyard);
}

#[test]
fn decree_of_justice_cycling_triggers_when_the_card_is_exiled_instead() {
    // An opponent's Dauthi Voidwalker exiles the cycled card; the cycling
    // still happened, so "When you cycle" still triggers (702.29c).
    let mut state = islands();
    put(&mut state, P1, "Dauthi Voidwalker", Zone::Battlefield);
    let decree = put(&mut state, P0, "Decree of Justice", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::W], 4);
    activate(&mut state, decree, 0, &[]);
    // Options: decline, X = 1, X = 2.
    settle_picking(&mut state, 2, None);
    assert_eq!(zone(&state, decree), Zone::Exile);
    assert_eq!(controls(&state, P0, "Soldier Token").len(), 2);
    assert_eq!(state.players[0].hand.len(), 1, "cycling drew a card");
}

#[test]
fn winters_grasp_destroys_a_land() {
    let mut state = islands();
    let tower = put(&mut state, P1, "Coastal Tower", Zone::Battlefield);
    let grasp = put(&mut state, P0, "Winter's Grasp", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::G, ManaColor::G], 1);
    cast(&mut state, grasp, &[Target::Object(tower)]);
    settled(&mut state);
    assert_eq!(zone(&state, tower), Zone::Graveyard);
}

#[test]
fn wrath_of_god_destroys_every_creature_without_regeneration() {
    let mut state = islands();
    let troll = put(&mut state, P0, "Golgari Grave-Troll", Zone::Battlefield);
    state.objects.get_mut(troll).counters.plus1_plus1 = 2;
    // A regeneration shield first.
    pool(&mut state, P0, &[], 1);
    activate(&mut state, troll, 0, &[]);
    settled(&mut state);
    let elves = put(&mut state, P0, "Llanowar Elves", Zone::Battlefield);
    let wrath = put(&mut state, P0, "Wrath of God", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::W, ManaColor::W], 2);
    cast(&mut state, wrath, &[]);
    settled(&mut state);
    assert_eq!(zone(&state, troll), Zone::Graveyard, "can't be regenerated");
    assert_eq!(zone(&state, elves), Zone::Graveyard);
}

// ---- Enchantments --------------------------------------------------------------

#[test]
fn enchantresses_draw_when_their_controller_casts_an_enchantment() {
    let mut state = islands();
    put(&mut state, P0, "Argothian Enchantress", Zone::Battlefield);
    put(&mut state, P0, "Enchantress's Presence", Zone::Battlefield);
    let guile = put(&mut state, P0, "Mirri's Guile", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::G], 0);
    cast(&mut state, guile, &[]);
    settled(&mut state);
    assert_eq!(zone(&state, guile), Zone::Battlefield);
    assert_eq!(state.players[0].hand.len(), 2);
    // A creature spell draws nothing.
    let elves = put(&mut state, P0, "Llanowar Elves", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::G], 0);
    cast(&mut state, elves, &[]);
    settled(&mut state);
    assert_eq!(state.players[0].hand.len(), 2);
}

#[test]
fn argothian_enchantress_has_shroud() {
    let mut state = islands();
    let enchantress = put(&mut state, P1, "Argothian Enchantress", Zone::Battlefield);
    let elves = put(&mut state, P1, "Llanowar Elves", Zone::Battlefield);
    let wave = put(&mut state, P0, "Parallax Wave", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::W, ManaColor::W], 2);
    cast(&mut state, wave, &[]);
    settled(&mut state);
    act(&mut state, Action::ActivateAbility(wave, 0));
    match next(&mut state) {
        Decision::ChooseTargets { legal_targets, .. } => {
            assert!(legal_targets.contains(&Target::Object(elves)));
            assert!(!legal_targets.contains(&Target::Object(enchantress)));
        }
        other => panic!("expected targets, got {other:?}"),
    }
}

#[test]
fn attunement_returns_itself_to_draw_three_and_discard_four() {
    let mut state = islands();
    let attunement = put(&mut state, P0, "Attunement", Zone::Battlefield);
    put(&mut state, P0, "Island", Zone::Hand);
    put(&mut state, P0, "Island", Zone::Hand);
    activate(&mut state, attunement, 0, &[]);
    next(&mut state);
    assert_eq!(zone(&state, attunement), Zone::Hand, "returned as its cost");
    settle_with(&mut state, |_, decision| first_answer(decision));
    // Two, the Attunement and three drawn, then four discarded.
    assert_eq!(state.players[0].hand.len(), 2);
    assert_eq!(state.players[0].graveyard.len(), 4);
}

#[test]
fn aura_of_silence_taxes_opponents_and_destroys_an_artifact_or_enchantment() {
    let mut state = islands();
    let aura = put(&mut state, P1, "Aura of Silence", Zone::Battlefield);
    let web = put(&mut state, P0, "Tsabo's Web", Zone::Hand);
    pool(&mut state, P0, &[], 3);
    assert!(!castable(&mut state, web), "costs {{4}} now");
    pool(&mut state, P0, &[], 1);
    assert!(castable(&mut state, web));
    // Its controller's own spells cost no more.
    let mut state = islands();
    put(&mut state, P0, "Aura of Silence", Zone::Battlefield);
    let web = put(&mut state, P0, "Tsabo's Web", Zone::Hand);
    pool(&mut state, P0, &[], 2);
    assert!(castable(&mut state, web));

    let _ = aura;
    let mut state = islands();
    let aura = put(&mut state, P0, "Aura of Silence", Zone::Battlefield);
    let furnace = put(&mut state, P1, "Phyrexian Furnace", Zone::Battlefield);
    activate(&mut state, aura, 0, &[Target::Object(furnace)]);
    settled(&mut state);
    assert_eq!(zone(&state, aura), Zone::Graveyard);
    assert_eq!(zone(&state, furnace), Zone::Graveyard);
}

#[test]
fn seal_of_cleansing_destroys_an_enchantment() {
    let mut state = islands();
    let seal = put(&mut state, P0, "Seal of Cleansing", Zone::Battlefield);
    let standstill = put(&mut state, P1, "Standstill", Zone::Battlefield);
    activate(&mut state, seal, 0, &[Target::Object(standstill)]);
    settled(&mut state);
    assert_eq!(zone(&state, seal), Zone::Graveyard);
    assert_eq!(zone(&state, standstill), Zone::Graveyard);
}

#[test]
fn decree_of_silence_counters_opponents_spells_until_depleted() {
    let mut state = islands();
    let decree = put(&mut state, P0, "Decree of Silence", Zone::Battlefield);
    state.active_player = P1;
    state.priority_player = P1;
    for round in 1..=3 {
        let seal = put(&mut state, P1, "Seal of Cleansing", Zone::Hand);
        pool(&mut state, P1, &[ManaColor::W], 1);
        cast(&mut state, seal, &[]);
        settled(&mut state);
        assert_eq!(zone(&state, seal), Zone::Graveyard, "round {round}");
        if round < 3 {
            assert_eq!(p1b::depletion_counters(&state, decree), round);
        }
    }
    assert_eq!(zone(&state, decree), Zone::Graveyard, "sacrificed at three");
    // Its controller's own spells are not countered.
    let mut state = islands();
    put(&mut state, P0, "Decree of Silence", Zone::Battlefield);
    let seal = put(&mut state, P0, "Seal of Cleansing", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::W], 1);
    cast(&mut state, seal, &[]);
    settled(&mut state);
    assert_eq!(zone(&state, seal), Zone::Battlefield);
}

#[test]
fn decree_of_silence_cycles_to_counter_target_spell() {
    let mut state = islands();
    let decree = put(&mut state, P0, "Decree of Silence", Zone::Hand);
    let seal = put(&mut state, P1, "Seal of Cleansing", Zone::Hand);
    state.active_player = P1;
    state.priority_player = P1;
    pool(&mut state, P1, &[ManaColor::W], 1);
    cast(&mut state, seal, &[]);
    match next(&mut state) {
        Decision::CastSpellOrPass { .. } => act(&mut state, Action::Pass),
        other => panic!("{other:?}"),
    }
    pool(&mut state, P0, &[ManaColor::U, ManaColor::U], 4);
    activate(&mut state, decree, 0, &[]);
    // The trigger targets the spell, then counters it.
    settle_with(&mut state, |_, decision| match decision {
        Decision::ChooseTargets { legal_targets, .. } => {
            assert!(legal_targets.contains(&Target::Object(seal)));
            Action::ChooseTarget(Target::Object(seal))
        }
        Decision::ChooseEffectOption { .. } => Action::ChooseEffectOption(1),
        other => first_answer(other),
    });
    assert_eq!(zone(&state, seal), Zone::Graveyard);
    assert_eq!(zone(&state, decree), Zone::Graveyard);
    assert_eq!(state.players[0].hand.len(), 1, "cycling drew a card");
}

#[test]
fn legacys_allure_steals_a_creature_no_stronger_than_its_counters() {
    let mut state = islands();
    let allure = put(&mut state, P0, "Legacy's Allure", Zone::Battlefield);
    let elves = put(&mut state, P1, "Llanowar Elves", Zone::Battlefield);
    let tog = put(&mut state, P1, "Psychatog", Zone::Battlefield);
    // Two upkeeps, each adding a treasure counter.
    for _ in 0..2 {
        to_next_turn(&mut state, |_, decision| match decision {
            Decision::ChooseEffectOption { .. } => Some(Action::ChooseEffectOption(1)),
            _ => None,
        });
    }
    assert_eq!(p1b::treasure_counters(&state, allure), 2);
    // Psychatog has power 1, so both are legal; take the Elves.
    act(&mut state, Action::ActivateAbility(allure, 0));
    match next(&mut state) {
        Decision::ChooseTargets { legal_targets, .. } => {
            assert!(legal_targets.contains(&Target::Object(elves)));
            assert!(legal_targets.contains(&Target::Object(tog)));
            act(&mut state, Action::ChooseTarget(Target::Object(elves)));
        }
        other => panic!("expected targets, got {other:?}"),
    }
    settled(&mut state);
    assert_eq!(zone(&state, allure), Zone::Graveyard);
    assert_eq!(state.objects.get(elves).controller, P0);

    // No counters: nothing with power 1 or more.
    let mut state = islands();
    let allure = put(&mut state, P0, "Legacy's Allure", Zone::Battlefield);
    put(&mut state, P1, "Llanowar Elves", Zone::Battlefield);
    assert!(!activatable(&mut state, allure, 0));
}

#[test]
fn legacys_allure_ability_keeps_its_counters_after_the_allure_returns() {
    let mut state = islands();
    let allure = put(&mut state, P0, "Legacy's Allure", Zone::Battlefield);
    let elves = put(&mut state, P1, "Llanowar Elves", Zone::Battlefield);
    for _ in 0..2 {
        to_next_turn(&mut state, |_, decision| match decision {
            Decision::ChooseEffectOption { .. } => Some(Action::ChooseEffectOption(1)),
            _ => None,
        });
    }
    assert_eq!(p1b::treasure_counters(&state, allure), 2);
    activate(&mut state, allure, 0, &[Target::Object(elves)]);
    assert!(matches!(next(&mut state), Decision::CastSpellOrPass { .. }));
    assert_eq!(zone(&state, allure), Zone::Graveyard);
    assert!(!state.stack.is_empty());
    // In response the Allure returns (as Replenish returns it) without
    // counters; its ability still uses the sacrificed incarnation's two.
    enter(&mut state, allure);
    assert_eq!(zone(&state, allure), Zone::Battlefield);
    assert_eq!(p1b::treasure_counters(&state, allure), 0);
    settled(&mut state);
    assert_eq!(state.objects.get(elves).controller, P0);
}

#[test]
fn mirris_guile_may_reorder_the_top_three_at_upkeep() {
    let mut state = game(&["Island"; 10]);
    put(&mut state, P0, "Mirri's Guile", Zone::Battlefield);
    let third = put(&mut state, P0, "Forest", Zone::Library);
    let second = put(&mut state, P0, "Plains", Zone::Library);
    let first = put(&mut state, P0, "Swamp", Zone::Library);
    let mut looked = false;
    to_next_turn(&mut state, |_, decision| match decision {
        Decision::ChooseEffectOption { .. } => Some(Action::ChooseEffectOption(1)),
        Decision::ChooseEffectTargets { legal_targets, .. } => {
            looked = true;
            // Each pick is the next deepest card: Swamp, then Plains.
            let pick = [first, second, third]
                .into_iter()
                .find(|card| legal_targets.contains(&Target::Object(*card)))
                .unwrap();
            Some(Action::ChooseEffectTarget(Target::Object(pick)))
        }
        _ => None,
    });
    assert!(looked);
    // The draw step drew the new top card: Forest.
    assert_eq!(zone(&state, third), Zone::Hand);
    assert_eq!(state.players[0].library[0], second);
}

#[test]
fn animated_journey_can_exile_itself_and_return_as_a_new_incarnation_both_seats() {
    for seat in [P0, P1] {
        let mut state = islands();
        state.active_player = seat;
        state.priority_player = seat;
        let opalescence = put(&mut state, seat, "Opalescence", Zone::Hand);
        pool(&mut state, seat, &[ManaColor::W, ManaColor::W], 2);
        cast(&mut state, opalescence, &[]);
        settled(&mut state);

        let creature = put(
            &mut state,
            seat.opponent(),
            "Llanowar Elves",
            Zone::Battlefield,
        );
        let journey = put(&mut state, seat, "Journey to Nowhere", Zone::Hand);
        pool(&mut state, seat, &[ManaColor::W], 1);
        cast(&mut state, journey, &[]);
        let mut generations = Vec::new();
        while let Some(decision) = settle(&mut state) {
            let Decision::ChooseTargets {
                spell,
                legal_targets,
                ..
            } = decision
            else {
                panic!("unexpected Journey decision {decision:?}")
            };
            assert_eq!(spell, journey);
            assert!(is_creature(&state, journey));
            assert!(legal_targets.contains(&Target::Object(journey)));
            assert!(legal_targets.contains(&Target::Object(creature)));
            generations.push(state.objects.get(journey).zone_change_count);
            let target = match generations.len() {
                1 => journey,
                2 => creature,
                _ => panic!("unexpected third Journey entry"),
            };
            assert_eq!(
                state.engine.pending_triggers[0].target_spec,
                TargetSpec::Creature
            );
            if seat == P1 {
                // Also resume a stored trigger encoded with the former target tag.
                state.engine.pending_triggers[0].target_spec = TargetSpec::CreatureOtherThanSource;
                state = serde_json::from_slice(&serde_json::to_vec(&state).unwrap()).unwrap();
            }
            choose_target(&mut state, Target::Object(target));
        }
        assert_eq!(generations.len(), 2);
        assert_eq!(generations[1], generations[0] + 2);
        assert_eq!(zone(&state, journey), Zone::Battlefield);
        assert_eq!(zone(&state, creature), Zone::Exile);
        let links = &state.engine.linked_exile_records;
        assert_eq!(links.len(), 1);
        assert_eq!(links[0].source.source, journey);
        assert_eq!(links[0].source.zone_change_count, generations[1]);
        assert_eq!(links[0].exiled, creature);
    }
}

#[test]
fn opalescence_animates_the_other_non_aura_enchantments() {
    let mut state = islands();
    let opalescence = put(&mut state, P0, "Opalescence", Zone::Hand);
    let seal = put(&mut state, P0, "Seal of Cleansing", Zone::Battlefield);
    // Its controller's own Decree of Silence doesn't counter Opalescence.
    let decree = put(&mut state, P0, "Decree of Silence", Zone::Battlefield);
    let land = put(&mut state, P0, "Island", Zone::Battlefield);
    let rancor = put(&mut state, P0, "Rancor", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::W, ManaColor::W], 2);
    cast(&mut state, opalescence, &[]);
    settled(&mut state);
    assert_eq!(zone(&state, opalescence), Zone::Battlefield);
    assert_eq!(
        mtg_kernel::eternal_premodern_p1b_v1::read_state(&state).map(|p1b| p1b.opalescences.len()),
        Some(1),
        "Opalescence's timestamp is recorded"
    );
    assert!(is_creature(&state, seal));
    assert_eq!(power_toughness(&state, seal), (2, 2));
    assert!(is_creature(&state, decree));
    assert_eq!(power_toughness(&state, decree), (8, 8));
    assert!(!is_creature(&state, opalescence), "only the others");
    assert!(!is_creature(&state, land));
    // An Aura stays an Aura.
    let elves = put(&mut state, P0, "Llanowar Elves", Zone::Battlefield);
    pool(&mut state, P0, &[ManaColor::G], 0);
    cast(&mut state, rancor, &[Target::Object(elves)]);
    settled(&mut state);
    assert_eq!(zone(&state, rancor), Zone::Battlefield);
    assert!(!is_creature(&state, rancor));
    to_graveyard(&mut state, opalescence);
    assert!(!is_creature(&state, seal), "ends as Opalescence leaves");
}

#[test]
fn dread_return_sacrificing_rest_in_peace_under_opalescence_exiles_all_three() {
    // Opalescence makes Rest in Peace a creature, so Dread Return's flashback
    // can sacrifice it with two other creatures. The three sacrifices are one
    // event (614.1, 614.6): Rest in Peace's replacement exists immediately
    // before it and exiles all three, itself included, whichever is chosen
    // first.
    for seat in [P0, P1] {
        for rest_first in [true, false] {
            let mut state = islands();
            state.active_player = seat;
            state.priority_player = seat;
            let opalescence = put(&mut state, seat, "Opalescence", Zone::Hand);
            enter(&mut state, opalescence);
            settled(&mut state);
            let rest = put(&mut state, seat, "Rest in Peace", Zone::Battlefield);
            assert!(is_creature(&state, rest));
            let first = put(&mut state, seat, "Llanowar Elves", Zone::Battlefield);
            let second = put(&mut state, seat, "Llanowar Elves", Zone::Battlefield);
            // A fourth creature, so each sacrifice is a choice.
            let spare = put(&mut state, seat, "Llanowar Elves", Zone::Battlefield);
            let dread = put(&mut state, seat, "Dread Return", Zone::Graveyard);
            let giant = put(&mut state, seat, "Lotleth Giant", Zone::Graveyard);
            let mut chosen = vec![rest, first, second];
            if !rest_first {
                chosen.rotate_left(1);
            }
            act(&mut state, Action::CastSpell(dread));
            choose_target(&mut state, Target::Object(giant));
            for &member in &chosen {
                match next(&mut state) {
                    Decision::ChooseCostTargets { candidates, .. } => {
                        assert!(candidates.contains(&member));
                        act(&mut state, Action::ChooseCostTarget(member));
                    }
                    other => panic!("expected the flashback sacrifice, got {other:?}"),
                }
            }
            // The cost is paid as the cast finishes, before priority.
            let decision = next(&mut state);
            assert!(matches!(decision, Decision::CastSpellOrPass { .. }));
            let case = format!("{seat:?} rest_first={rest_first}");
            assert_eq!(zone(&state, spare), Zone::Battlefield, "{case}");
            for member in chosen {
                assert_eq!(zone(&state, member), Zone::Exile, "{case}");
            }
            // Lotleth Giant's entry trigger targets an opponent.
            settle_picking(&mut state, 0, None);
            assert_eq!(zone(&state, giant), Zone::Battlefield, "{case}");
            assert_eq!(zone(&state, dread), Zone::Exile, "{case}");
        }
    }
}

#[test]
fn opalescence_ignores_a_permanent_that_stopped_being_an_enchantment() {
    let mut state = islands();
    let first = put(&mut state, P0, "Opalescence", Zone::Hand);
    enter(&mut state, first);
    let seal = put(&mut state, P1, "Seal of Cleansing", Zone::Battlefield);
    assert_eq!(power_toughness(&state, seal), (2, 2));
    // Oko's +1 turns the animated Seal into a 3/3 Elk that is no longer an
    // enchantment.
    let oko = put(&mut state, P0, "Oko, Thief of Crowns", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::G, ManaColor::U], 1);
    cast(&mut state, oko, &[]);
    settled(&mut state);
    activate(&mut state, oko, 1, &[Target::Object(seal)]);
    settled(&mut state);
    assert!(!engine::object_has_type(
        &state,
        seal,
        CardType::Enchantment
    ));
    assert!(is_creature(&state, seal));
    assert_eq!(power_toughness(&state, seal), (3, 3));
    // A newer Opalescence doesn't apply to it: its eligibility is decided by
    // the layer 4 types, so its layer 7b setting doesn't override the Elk's.
    let second = put(&mut state, P0, "Opalescence", Zone::Hand);
    enter(&mut state, second);
    settled(&mut state);
    assert_eq!(power_toughness(&state, seal), (3, 3));
    assert!(
        is_creature(&state, first),
        "the newer one animates the older"
    );
}

#[test]
fn parallax_wave_fades_exiles_and_returns_its_cards() {
    let mut state = islands();
    let wave = put(&mut state, P0, "Parallax Wave", Zone::Hand);
    let elves = put(&mut state, P1, "Llanowar Elves", Zone::Battlefield);
    let tog = put(&mut state, P1, "Psychatog", Zone::Battlefield);
    pool(&mut state, P0, &[ManaColor::W, ManaColor::W], 2);
    cast(&mut state, wave, &[]);
    settled(&mut state);
    assert_eq!(p1b::fade_counters(&state, wave), 5);
    activate(&mut state, wave, 0, &[Target::Object(elves)]);
    next(&mut state);
    assert_eq!(p1b::fade_counters(&state, wave), 4, "paid as activated");
    settled(&mut state);
    activate(&mut state, wave, 0, &[Target::Object(tog)]);
    settled(&mut state);
    assert_eq!(zone(&state, elves), Zone::Exile);
    assert_eq!(zone(&state, tog), Zone::Exile);
    assert_eq!(p1b::fade_counters(&state, wave), 3);
    // Fading: one counter at its controller's upkeep.
    to_next_turn(&mut state, |_, _| None);
    assert_eq!(p1b::fade_counters(&state, wave), 2);
    // Leaving the battlefield returns them under their owner's control.
    to_graveyard(&mut state, wave);
    settled(&mut state);
    assert_eq!(zone(&state, elves), Zone::Battlefield);
    assert_eq!(zone(&state, tog), Zone::Battlefield);
    assert_eq!(state.objects.get(elves).controller, P1);
}

#[test]
fn stolen_parallax_wave_returns_only_its_own_exiles_after_destruction_or_flicker_both_seats() {
    use mtg_kernel::state::{AbilitySourceContractV4, StackItemKind};

    for owner in [P0, P1] {
        let thief = owner.opponent();
        let mut state = islands();
        state.active_player = owner;
        state.priority_player = owner;
        let wave = put(&mut state, owner, "Parallax Wave", Zone::Hand);
        let commandeer = put(&mut state, thief, "Commandeer", Zone::Hand);
        let seal = put(&mut state, owner, "Seal of Cleansing", Zone::Battlefield);
        let elves = put(&mut state, owner, "Llanowar Elves", Zone::Battlefield);
        let tog = put(&mut state, thief, "Psychatog", Zone::Battlefield);
        pool(&mut state, owner, &[ManaColor::W; 2], 2);
        cast(&mut state, wave, &[]);
        act(&mut state, Action::Pass);
        pool(&mut state, thief, &[ManaColor::U; 2], 5);
        cast(&mut state, commandeer, &[Target::Object(wave)]);
        settled(&mut state);
        let stolen = AbilitySourceContractV4::capture(&state, wave);
        assert_eq!(stolen.zone, Zone::Battlefield);
        assert_eq!(stolen.owner, owner);
        assert_eq!(stolen.controller, thief);

        act(&mut state, Action::Pass);
        activate(&mut state, wave, 0, &[Target::Object(elves)]);
        settled(&mut state);
        assert_eq!(zone(&state, elves), Zone::Exile);

        for flicker in [false, true] {
            let mut branch = state.clone();
            if flicker {
                // Two moves before collection, with control reverting on reentry.
                let opalescence = put(&mut branch, owner, "Opalescence", Zone::Hand);
                pool(&mut branch, owner, &[ManaColor::W; 2], 2);
                cast(&mut branch, opalescence, &[]);
                settled(&mut branch);
                assert!(is_creature(&branch, wave));
                let blink = put(&mut branch, thief, "Ephemerate", Zone::Hand);
                pool(&mut branch, thief, &[ManaColor::W], 0);
                act(&mut branch, Action::Pass);
                cast(&mut branch, blink, &[]);
                assert!(
                    matches!(next(&mut branch), Decision::ChooseTargets { player, .. } if player == thief)
                );
                branch = serde_json::from_slice(&serde_json::to_vec(&branch).unwrap()).unwrap();
                choose_target(&mut branch, Target::Object(wave));
            } else {
                activate(&mut branch, seal, 0, &[Target::Object(wave)]);
            }
            run_until(
                &mut branch,
                |s| {
                    s.stack.last().is_some_and(|item| {
                        item.source == wave && item.kind == StackItemKind::TriggeredAbility
                    })
                },
                |_, _| None,
            );
            let trigger = branch.stack.last().unwrap();
            assert_eq!(trigger.controller, thief);
            assert_eq!(trigger.v4.ability_source_contract, Some(stolen));
            assert_eq!(branch.objects.get(wave).controller, owner);
            assert_eq!(zone(&branch, elves), Zone::Exile);
            let mut restored: GameState =
                serde_json::from_slice(&serde_json::to_vec(&branch).unwrap()).unwrap();
            assert_eq!(branch.state_hash(), restored.state_hash());
            for game in [&mut branch, &mut restored] {
                if flicker {
                    assert_eq!(zone(game, wave), Zone::Battlefield);
                    assert_eq!(
                        game.objects.get(wave).zone_change_count,
                        stolen.zone_change_count + 2
                    );
                    // The new Wave can exile another creature in response. Its
                    // link must survive resolution of the old Wave's trigger.
                    activate(game, wave, 0, &[Target::Object(tog)]);
                    settled(game);
                    assert_eq!(zone(game, tog), Zone::Exile);
                    assert_eq!(zone(game, elves), Zone::Battlefield);
                    activate(game, seal, 0, &[Target::Object(wave)]);
                    settled(game);
                    assert_eq!(zone(game, tog), Zone::Battlefield);
                    assert_eq!(game.objects.get(tog).controller, thief);
                } else {
                    settled(game);
                }
                assert!(game.players[owner.index()].graveyard.contains(&wave));
                assert_eq!(zone(game, elves), Zone::Battlefield);
                assert_eq!(game.objects.get(elves).controller, owner);
            }
            assert_eq!(branch.state_hash(), restored.state_hash());
        }
    }
}

#[test]
fn parallax_wave_sacrifices_itself_when_it_cannot_fade() {
    let mut state = islands();
    let wave = put(&mut state, P0, "Parallax Wave", Zone::Hand);
    let elves: Vec<ObjectId> = (0..5)
        .map(|_| put(&mut state, P1, "Llanowar Elves", Zone::Battlefield))
        .collect();
    pool(&mut state, P0, &[ManaColor::W, ManaColor::W], 2);
    cast(&mut state, wave, &[]);
    settled(&mut state);
    for &elf in &elves {
        activate(&mut state, wave, 0, &[Target::Object(elf)]);
        settled(&mut state);
    }
    assert_eq!(p1b::fade_counters(&state, wave), 0);
    put(&mut state, P1, "Llanowar Elves", Zone::Battlefield);
    assert!(!activatable(&mut state, wave, 0), "no fade counter left");
    to_next_turn(&mut state, |_, _| None);
    assert_eq!(zone(&state, wave), Zone::Graveyard);
}

#[test]
fn phyrexian_furnace_exiles_graveyard_cards() {
    let mut state = islands();
    let furnace = put(&mut state, P0, "Phyrexian Furnace", Zone::Battlefield);
    let bottom = put(&mut state, P1, "Replenish", Zone::Graveyard);
    let top = put(&mut state, P1, "Opalescence", Zone::Graveyard);
    activate(&mut state, furnace, 0, &[Target::Player(P1)]);
    settled(&mut state);
    assert_eq!(zone(&state, bottom), Zone::Exile);
    assert_eq!(zone(&state, top), Zone::Graveyard);
    pool(&mut state, P0, &[], 1);
    activate(&mut state, furnace, 1, &[Target::Object(top)]);
    settled(&mut state);
    assert_eq!(zone(&state, top), Zone::Exile);
    assert_eq!(zone(&state, furnace), Zone::Graveyard);
    assert_eq!(state.players[0].hand.len(), 1);
}

#[test]
fn psychatog_grows_by_discarding_and_by_exiling_two_graveyard_cards() {
    let mut state = islands();
    let tog = put(&mut state, P0, "Psychatog", Zone::Battlefield);
    let card = put(&mut state, P0, "Island", Zone::Hand);
    put(&mut state, P0, "Island", Zone::Graveyard);
    activate(&mut state, tog, 0, &[]);
    settle_with(&mut state, |_, decision| first_answer(decision));
    assert_eq!(zone(&state, card), Zone::Graveyard);
    assert_eq!(power_toughness(&state, tog), (2, 3));
    activate(&mut state, tog, 1, &[]);
    settle_with(&mut state, |_, decision| first_answer(decision));
    assert_eq!(state.players[0].graveyard.len(), 0);
    assert_eq!(power_toughness(&state, tog), (3, 4));
    assert!(!activatable(&mut state, tog, 1), "no graveyard left");
}

#[test]
fn quirion_dryad_grows_from_white_blue_black_and_red_spells() {
    let mut state = islands();
    let dryad = put(&mut state, P0, "Quirion Dryad", Zone::Battlefield);
    let leak = put(&mut state, P0, "Accumulated Knowledge", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::U], 1);
    cast(&mut state, leak, &[]);
    settled(&mut state);
    assert_eq!(power_toughness(&state, dryad), (2, 2));
    let guile = put(&mut state, P0, "Mirri's Guile", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::G], 0);
    cast(&mut state, guile, &[]);
    settled(&mut state);
    assert_eq!(power_toughness(&state, dryad), (2, 2), "green adds nothing");
}

#[test]
fn replenish_returns_enchantments_and_attaches_auras() {
    let mut state = islands();
    let land = put(&mut state, P0, "Forest", Zone::Battlefield);
    let seal = put(&mut state, P0, "Seal of Cleansing", Zone::Graveyard);
    let wave = put(&mut state, P0, "Parallax Wave", Zone::Graveyard);
    let growth = put(&mut state, P0, "Wild Growth", Zone::Graveyard);
    let rancor = put(&mut state, P0, "Rancor", Zone::Graveyard);
    let theirs = put(&mut state, P1, "Standstill", Zone::Graveyard);
    let replenish = put(&mut state, P0, "Replenish", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::W], 3);
    cast(&mut state, replenish, &[]);
    settle_picking(&mut state, 0, Some(land));
    assert_eq!(zone(&state, seal), Zone::Battlefield);
    assert_eq!(zone(&state, wave), Zone::Battlefield);
    assert_eq!(p1b::fade_counters(&state, wave), 5);
    assert_eq!(zone(&state, growth), Zone::Battlefield);
    assert_eq!(
        state
            .objects
            .get(growth)
            .v4
            .attached_to
            .map(|host| host.object),
        Some(land)
    );
    // No creature to enchant: Rancor stays.
    assert_eq!(zone(&state, rancor), Zone::Graveyard);
    assert_eq!(
        zone(&state, theirs),
        Zone::Graveyard,
        "only its controller's"
    );
}

#[test]
fn solitary_confinement_skips_draws_shrouds_and_prevents_damage() {
    let mut state = game(&["Island"; 10]);
    let confinement = put(&mut state, P0, "Solitary Confinement", Zone::Battlefield);
    put(&mut state, P0, "Island", Zone::Hand);
    let city = put(&mut state, P0, "City of Brass", Zone::Battlefield);
    damage(&mut state, city, Target::Player(P0), 3);
    assert_eq!(
        state.players[0].life, 20,
        "damage to its controller prevented"
    );
    // Shroud: the controller can't be targeted.
    let furnace = put(&mut state, P1, "Phyrexian Furnace", Zone::Battlefield);
    state.active_player = P1;
    state.priority_player = P1;
    act(&mut state, Action::ActivateAbility(furnace, 0));
    match next(&mut state) {
        Decision::ChooseTargets { legal_targets, .. } => {
            assert!(!legal_targets.contains(&Target::Player(P0)));
            assert!(legal_targets.contains(&Target::Player(P1)));
        }
        other => panic!("expected targets, got {other:?}"),
    }

    // At upkeep: discard to keep it, and no draw step.
    let mut state = game(&["Island"; 10]);
    let confinement2 = put(&mut state, P0, "Solitary Confinement", Zone::Battlefield);
    let _ = confinement;
    let card = put(&mut state, P0, "Forest", Zone::Hand);
    to_next_turn(&mut state, |_, decision| match decision {
        // Discard rather than sacrifice.
        Decision::ChooseEffectOption { .. } => Some(Action::ChooseEffectOption(1)),
        _ => None,
    });
    assert_eq!(zone(&state, card), Zone::Graveyard);
    assert_eq!(zone(&state, confinement2), Zone::Battlefield);
    assert!(state.players[0].hand.is_empty(), "skipped the draw step");

    // With no card in hand, it is sacrificed.
    let mut state = game(&["Island"; 10]);
    let confinement3 = put(&mut state, P0, "Solitary Confinement", Zone::Battlefield);
    to_next_turn(&mut state, |_, _| None);
    assert_eq!(zone(&state, confinement3), Zone::Graveyard);
    assert_eq!(state.players[0].hand.len(), 1, "drew once it was gone");
}

#[test]
fn standstill_is_sacrificed_and_the_casters_opponent_draws_three() {
    let mut state = islands();
    let standstill = put(&mut state, P0, "Standstill", Zone::Battlefield);
    let seal = put(&mut state, P1, "Seal of Cleansing", Zone::Hand);
    state.active_player = P1;
    state.priority_player = P1;
    pool(&mut state, P1, &[ManaColor::W], 1);
    cast(&mut state, seal, &[]);
    settled(&mut state);
    assert_eq!(zone(&state, standstill), Zone::Graveyard);
    assert_eq!(state.players[0].hand.len(), 3);
    assert_eq!(state.players[1].hand.len(), 0);
    // Its own controller casting makes the opponent draw.
    let mut state = islands();
    put(&mut state, P0, "Standstill", Zone::Battlefield);
    let seal = put(&mut state, P0, "Seal of Cleansing", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::W], 1);
    cast(&mut state, seal, &[]);
    settled(&mut state);
    assert_eq!(state.players[1].hand.len(), 3);
}

#[test]
fn sterling_grove_shrouds_enchantments_and_tutors_one_to_the_top() {
    let mut state = game(&["Island"; 10]);
    let seal = put(&mut state, P0, "Seal of Cleansing", Zone::Battlefield);
    assert!(!keyword(&state, seal, Keywords::SHROUD));
    let grove = put(&mut state, P0, "Sterling Grove", Zone::Hand);
    enter(&mut state, grove);
    assert!(keyword(&state, seal, Keywords::SHROUD));
    assert!(
        !keyword(&state, grove, Keywords::SHROUD),
        "other enchantments"
    );
    let wanted = put(&mut state, P0, "Opalescence", Zone::Library);
    // Bury it under an Island.
    let library = &mut state.players[0].library;
    let position = library.iter().position(|&card| card == wanted).unwrap();
    library.remove(position);
    library.insert(3, wanted);
    pool(&mut state, P0, &[], 1);
    activate(&mut state, grove, 0, &[]);
    settle_picking(&mut state, 0, Some(wanted));
    assert_eq!(zone(&state, grove), Zone::Graveyard);
    assert_eq!(state.players[0].library[0], wanted);
    assert!(!keyword(&state, seal, Keywords::SHROUD));
}

#[test]
fn tsabos_web_draws_and_keeps_utility_lands_tapped() {
    let mut state = game(&["Island"; 10]);
    let web = put(&mut state, P0, "Tsabo's Web", Zone::Hand);
    let bowl = put(&mut state, P0, "Dust Bowl", Zone::Battlefield);
    let island = put(&mut state, P0, "Island", Zone::Battlefield);
    pool(&mut state, P0, &[], 2);
    cast(&mut state, web, &[]);
    settled(&mut state);
    assert_eq!(zone(&state, web), Zone::Battlefield);
    assert_eq!(state.players[0].hand.len(), 1);
    event::propose_and_commit(&mut state, ProposedEvent::tap(bowl));
    event::propose_and_commit(&mut state, ProposedEvent::tap(island));
    to_next_turn(&mut state, |_, _| None);
    assert!(state.objects.get(bowl).tapped, "Dust Bowl stays tapped");
    assert!(!state.objects.get(island).tapped);
}

#[test]
fn legacys_allure_is_bounded_by_its_own_treasure_counters() {
    let mut state = islands();
    let rich = put(&mut state, P0, "Legacy's Allure", Zone::Battlefield);
    let poor = put(&mut state, P0, "Legacy's Allure", Zone::Battlefield);
    let elves = put(&mut state, P1, "Llanowar Elves", Zone::Battlefield);
    // Only the first Allure takes counters.
    for _ in 0..2 {
        upkeep_options(&mut state, |source| u16::from(source == rich));
    }
    assert_eq!(p1b::treasure_counters(&state, rich), 2);
    assert_eq!(p1b::treasure_counters(&state, poor), 0);
    assert!(
        !activatable(&mut state, poor, 0),
        "another Allure's counters don't count"
    );
    activate(&mut state, rich, 0, &[Target::Object(elves)]);
    settled(&mut state);
    assert_eq!(state.objects.get(elves).controller, P0);
    // The sacrificed Allure's record ends with its ability.
    assert!(mtg_kernel::eternal_premodern_p1b_v1::read_state(&state)
        .is_none_or(|p1b| p1b.sacrificed_allures.is_empty()));
    put(&mut state, P1, "Llanowar Elves", Zone::Battlefield);
    assert!(
        !activatable(&mut state, poor, 0),
        "no stale record of a sacrificed Allure"
    );
}

#[test]
fn an_opponents_sacrificed_allure_does_not_bound_another_allure() {
    let mut state = islands();
    let theirs = put(&mut state, P1, "Legacy's Allure", Zone::Battlefield);
    let mine = put(&mut state, P0, "Legacy's Allure", Zone::Battlefield);
    let elves = put(&mut state, P0, "Llanowar Elves", Zone::Battlefield);
    put(&mut state, P1, "Llanowar Elves", Zone::Battlefield);
    // Through P1's upkeep (a counter for theirs) to P0's (none for mine).
    upkeep_options(&mut state, |source| u16::from(source == theirs));
    assert_eq!(p1b::treasure_counters(&state, theirs), 1);
    assert_eq!(p1b::treasure_counters(&state, mine), 0);
    // P1 sacrifices theirs for P0's Elves at instant speed.
    state.priority_player = P1;
    act(&mut state, Action::ActivateAbility(theirs, 0));
    choose_target(&mut state, Target::Object(elves));
    settled(&mut state);
    assert_eq!(state.objects.get(elves).controller, P1);
    state.priority_player = P0;
    assert!(
        !activatable(&mut state, mine, 0),
        "the opponent's sacrificed Allure doesn't bound it"
    );
}

#[test]
fn cast_triggers_need_no_spell_on_the_stack() {
    let mut state = islands();
    put(&mut state, P0, "Argothian Enchantress", Zone::Battlefield);
    put(&mut state, P0, "Enchantress's Presence", Zone::Battlefield);
    let standstill = put(&mut state, P0, "Standstill", Zone::Battlefield);
    let decree = put(&mut state, P1, "Decree of Silence", Zone::Battlefield);
    // A genuine paid cast creates the triggers. APNAP puts the opponent's
    // Decree trigger on top, so it counters Seal before any draw resolves.
    let seal = put(&mut state, P0, "Seal of Cleansing", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::W], 1);
    cast(&mut state, seal, &[]);
    run_until(
        &mut state,
        |state| zone(state, seal) == Zone::Graveyard,
        |_, _| None,
    );
    assert!(state.stack.iter().all(|item| item.source != seal));
    assert!(state.stack.iter().any(|item| item.source == standstill));
    assert_eq!(zone(&state, standstill), Zone::Battlefield);
    assert!(state.players.iter().all(|player| player.hand.is_empty()));
    assert_eq!(p1b::depletion_counters(&state, decree), 1);
    let mut replay: GameState =
        serde_json::from_slice(&serde_json::to_vec(&state).unwrap()).unwrap();
    assert_eq!(state.state_hash(), replay.state_hash());
    for branch in [&mut state, &mut replay] {
        settled(branch);
        assert_eq!(branch.players[0].hand.len(), 2, "both enchantresses drew");
        assert_eq!(zone(branch, standstill), Zone::Graveyard);
        assert_eq!(branch.players[1].hand.len(), 3, "Standstill's draws");
        assert_eq!(p1b::depletion_counters(branch, decree), 1);
    }
    assert_eq!(state.state_hash(), replay.state_hash());
}

#[test]
fn injected_departed_spell_cast_cannot_mint_standstill_draw_ownership() {
    let mut state = islands();
    let standstill = put(&mut state, P0, "Standstill", Zone::Battlefield);
    put(&mut state, P0, "Island", Zone::Battlefield);
    let seal = put(&mut state, P0, "Seal of Cleansing", Zone::Graveyard);
    next(&mut state);
    // This is deliberately not an actual cast and has no finalized native
    // cast identity. It cannot borrow the old card ID to authorize draws.
    // The driver's next advance reads it and halts on the Standstill; no
    // answer (a mana activation used to be one) is admitted before that.
    state
        .engine
        .event_log
        .push(mtg_kernel::event::CommittedEvent::SpellCast {
            spell: seal,
            controller: P0,
        });
    assert!(
        matches!(engine::advance_until_decision(&mut state), Decision::Halted { source, .. } if source == standstill)
    );
    assert_eq!(zone(&state, standstill), Zone::Battlefield);
    assert!(state.players.iter().all(|player| player.hand.is_empty()));
    assert!(!state.engine.event_history.iter().any(|event| matches!(
        event,
        mtg_kernel::event::CommittedEvent::EternalOwnedDrawV1 { .. }
    )));
}

#[test]
fn sickening_dreams_cast_without_paying_its_mana_cost_still_announces_x() {
    let mut state = islands();
    put(&mut state, P0, "Omniscience", Zone::Battlefield);
    let elves = put(&mut state, P1, "Llanowar Elves", Zone::Battlefield);
    put(&mut state, P0, "Island", Zone::Hand);
    put(&mut state, P0, "Island", Zone::Hand);
    let dreams = put(&mut state, P0, "Sickening Dreams", Zone::Hand);
    assert!(castable(&mut state, dreams), "free with no mana");
    act(&mut state, Action::CastSpell(dreams));
    // X is an additional cost's count, not part of the waived mana cost.
    match next(&mut state) {
        Decision::ChooseEffectOption { option_count, .. } => assert_eq!(option_count, 3),
        other => panic!("expected X, got {other:?}"),
    }
    act(&mut state, Action::ChooseEffectOption(1));
    settle_with(&mut state, |_, decision| first_answer(decision));
    assert_eq!(state.players[0].hand.len(), 1, "discarded one");
    assert_eq!(state.players[0].life, 19);
    assert_eq!(state.players[1].life, 19);
    assert_eq!(zone(&state, elves), Zone::Graveyard);
}

#[test]
fn parallax_wave_exile_after_its_leaves_trigger_is_permanent() {
    let mut state = islands();
    let wave = put(&mut state, P0, "Parallax Wave", Zone::Hand);
    let elves = put(&mut state, P1, "Llanowar Elves", Zone::Battlefield);
    pool(&mut state, P0, &[ManaColor::W, ManaColor::W], 2);
    cast(&mut state, wave, &[]);
    settled(&mut state);
    activate(&mut state, wave, 0, &[Target::Object(elves)]);
    next(&mut state);
    // The Wave leaves with its exile ability still on the stack: its leaves
    // trigger resolves first and returns nothing.
    to_graveyard(&mut state, wave);
    settled(&mut state);
    assert_eq!(zone(&state, elves), Zone::Exile);
    to_next_turn(&mut state, |_, _| None);
    assert_eq!(zone(&state, elves), Zone::Exile, "never returns");
}

#[test]
fn legacys_allure_keeps_its_bound_after_the_sacrificed_card_moves_again() {
    let mut state = islands();
    let allure = put(&mut state, P0, "Legacy's Allure", Zone::Battlefield);
    let furnace = put(&mut state, P0, "Phyrexian Furnace", Zone::Battlefield);
    // A 2/2: Llanowar Elves with a +1/+1 counter.
    let elves = put(&mut state, P1, "Llanowar Elves", Zone::Battlefield);
    state.objects.get_mut(elves).counters.plus1_plus1 = 1;
    for _ in 0..2 {
        upkeep_options(&mut state, |source| u16::from(source == allure));
    }
    assert_eq!(p1b::treasure_counters(&state, allure), 2);
    activate(&mut state, allure, 0, &[Target::Object(elves)]);
    next(&mut state);
    assert_eq!(zone(&state, allure), Zone::Graveyard);
    // In response, the sacrificed Allure is exiled from the graveyard.
    pool(&mut state, P0, &[], 1);
    activate(&mut state, furnace, 1, &[Target::Object(allure)]);
    settled(&mut state);
    assert_eq!(zone(&state, allure), Zone::Exile);
    assert_eq!(
        state.objects.get(elves).controller,
        P0,
        "the bound is the ability's own sacrificed Allure"
    );
}

#[test]
fn sterling_grove_and_opalescence_survive_phasing() {
    let mut state = islands();
    let opalescence = put(&mut state, P0, "Opalescence", Zone::Hand);
    enter(&mut state, opalescence);
    let grove = put(&mut state, P0, "Sterling Grove", Zone::Hand);
    enter(&mut state, grove);
    let seal = put(&mut state, P0, "Seal of Cleansing", Zone::Battlefield);
    settled(&mut state);
    assert!(is_creature(&state, grove), "Opalescence animates the Grove");
    assert!(keyword(&state, seal, Keywords::SHROUD));
    // Talon Gates of Madara phases the Grove out.
    let gates = put(&mut state, P0, "Talon Gates of Madara", Zone::Hand);
    pool(&mut state, P0, &[], 4);
    activate(&mut state, gates, 0, &[]);
    settle_picking(&mut state, 0, Some(grove));
    assert!(!state.players[0].battlefield.contains(&grove), "phased out");
    assert!(!keyword(&state, seal, Keywords::SHROUD));
    // It phases in at its controller's next untap step, granting shroud
    // again, and Opalescence still animates it.
    to_next_turn(&mut state, |_, _| None);
    assert!(state.players[0].battlefield.contains(&grove), "phased in");
    assert!(keyword(&state, seal, Keywords::SHROUD));
    assert!(is_creature(&state, grove));
}
