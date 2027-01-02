//! Eternal wave P1a: native rules tests for the Premodern cards that
//! complete Stiflenought, Sligh, RG Aggro, Goblins, Terrageddon and
//! Mono-Black Aggro, with the cards they share with wave P1b.
#![cfg(feature = "eternal-fixtures")]

use mtg_kernel::card_def::{
    card_id_by_name, AltCostCondition, CardCapability, CardDef, Keywords, Subtype, CARD_DEFS,
};
use mtg_kernel::engine::{self, Action, CastMode, Decision, OptionalCostChoice};
use mtg_kernel::eternal_premodern_p1a_v1::statics;
use mtg_kernel::event::{self, ProposedEvent};
use mtg_kernel::ids::{ObjectId, PlayerId};
use mtg_kernel::mana::ManaColor;
use mtg_kernel::state::{GameObject, GameState, ObjectStateV4, Step, Target, Zone};

const P0: PlayerId = PlayerId::P0;
const P1: PlayerId = PlayerId::P1;

const P1A_CARDS: [&str; 53] = [
    "Anurid Brushhopper",
    "Armageddon",
    "Ball Lightning",
    "Barbarian Ring",
    "Call of the Herd",
    "Cursed Scroll",
    "Diabolic Edict",
    "Disenchant",
    "Exalted Angel",
    "Fire // Ice",
    "Flash of Insight",
    "Foil",
    "Funeral Charm",
    "Gempalm Incinerator",
    "Gemstone Mine",
    "Goblin Goon",
    "Goblin Lackey",
    "Goblin Matron",
    "Goblin Piledriver",
    "Goblin Ringleader",
    "Goblin Sharpshooter",
    "Goblin Vandal",
    "Goblin Warchief",
    "Graveborn Muse",
    "Grim Lavamancer",
    "Hypnotic Specter",
    "Incinerate",
    "Jackal Pup",
    "Knight of Stromgald",
    "Mogg Fanatic",
    "Mystic Enforcer",
    "Nantuko Shade",
    "Naturalize",
    "Portent",
    "Powder Keg",
    "Price of Progress",
    "Rishadan Port",
    "Rith's Grove",
    "Seal of Fire",
    "Secluded Steppe",
    "Siege-Gang Commander",
    "Skeletal Scrying",
    "Skirk Prospector",
    "Smother",
    "Sulfuric Vortex",
    "Sylvan Library",
    "Terravore",
    "Thwart",
    "Tranquil Thicket",
    "Vision Charm",
    "Weathered Wayfarer",
    "Wild Mongrel",
    "Withered Wretch",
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
        0x5031_4121_0001,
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

/// Settles, taking the first candidate of every selection that has none
/// selected yet (searches find a card) and the first answer otherwise.
fn settle_taking(state: &mut GameState) {
    settle_with(state, |_, decision| match decision {
        Decision::ChooseEffectTargets {
            legal_targets,
            selected_count: 0,
            ..
        } if !legal_targets.is_empty() => Action::ChooseEffectTarget(legal_targets[0]),
        other => first_answer(other),
    });
}

/// Settles, answering only the order of a multi-card mill (each card in
/// turn); any other choice fails.
fn settle_ordering(state: &mut GameState) {
    let mut chosen = Vec::new();
    settle_with(state, |_, decision| match decision {
        Decision::ChooseEffectTargets {
            legal_targets,
            selected_count,
            can_finish: false,
            ..
        } => {
            if selected_count == 0 {
                chosen.clear();
            }
            let target = *legal_targets
                .iter()
                .find(|target| !chosen.contains(*target))
                .expect("an unordered card");
            chosen.push(target);
            Action::ChooseEffectTarget(target)
        }
        Decision::ChooseEffectTargets {
            can_finish: true, ..
        } => Action::FinishEffectSelection,
        other => panic!("unexpected choice: {other:?}"),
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

/// The attackers P0 may declare in this turn's combat.
fn eligible_attackers(state: &mut GameState) -> Vec<ObjectId> {
    pass_until(state, |state| state.step == Step::DeclareAttackers);
    match next(state) {
        Decision::DeclareAttackers { eligible, .. } => eligible,
        _ => Vec::new(),
    }
}

fn hand_contains(state: &GameState, player: PlayerId, object: ObjectId) -> bool {
    state.players[player.index()].hand.contains(&object)
}

fn mana(state: &GameState, player: PlayerId, color: ManaColor) -> u8 {
    state.players[player.index()].mana_pool[color.pool_index()]
}

/// Puts `object` onto the battlefield under its owner's control, as if an
/// effect did.
fn enter(state: &mut GameState, object: ObjectId) {
    event::propose_and_commit(state, ProposedEvent::zone_change(object, Zone::Battlefield));
}

/// Deals `amount` damage from `source` to `object`.
fn damage(state: &mut GameState, source: ObjectId, object: ObjectId, amount: i32) {
    event::propose_and_commit(
        state,
        ProposedEvent::damage(source, Target::Object(object), amount),
    );
}

fn has_subtype(state: &GameState, object: ObjectId, subtype: Subtype) -> bool {
    engine::has_effective_subtype(state, object, subtype)
}

/// Answers the rest of a cast in progress with first answers until
/// priority returns.
fn finish_cast(state: &mut GameState) {
    for _ in 0..16 {
        match next(state) {
            Decision::CastSpellOrPass { .. } => return,
            other => act(state, first_answer(other)),
        }
    }
    panic!("the cast did not finish");
}

/// Plays the rest of this turn's combat with first answers, to the second
/// main phase with an empty stack.
fn attack_finish(state: &mut GameState) {
    run_until(
        state,
        |state| {
            state.step == Step::Main2
                && state.stack.is_empty()
                && state.engine.pending_triggers.is_empty()
                && state.engine.pending_effect.is_none()
        },
        |_, _| None,
    );
}

/// Passes priority until `player` holds it with something on the stack.
fn pass_to(state: &mut GameState, player: PlayerId) {
    for _ in 0..16 {
        match next(state) {
            Decision::CastSpellOrPass { .. } if state.priority_player == player => return,
            Decision::CastSpellOrPass { .. } => act(state, Action::Pass),
            other => act(state, first_answer(other)),
        }
    }
    panic!("{player:?} never got priority");
}

// ---- Characteristics -----------------------------------------------------------

#[test]
fn p1a_cards_are_full_with_their_printed_characteristics() {
    for name in P1A_CARDS {
        assert_eq!(def(name).capability, CardCapability::Full, "{name}");
        assert!(!def(name).is_token, "{name}");
    }
    let elephant = def("Elephant Token");
    assert!(elephant.is_token && elephant.capability == CardCapability::Full);
    assert_eq!((elephant.power, elephant.toughness), (Some(3), Some(3)));
    assert_eq!(elephant.subtypes, &[Subtype::Elephant]);

    let ball = def("Ball Lightning");
    assert!(ball.keywords.has(Keywords::TRAMPLE) && ball.keywords.has(Keywords::HASTE));
    let angel = def("Exalted Angel");
    assert!(angel.keywords.has(Keywords::FLYING) && !angel.keywords.has(Keywords::LIFELINK));
    assert_eq!(
        angel.alt_cost.map(|alt| alt.condition),
        Some(AltCostCondition::DisguiseFromHand)
    );
    assert!(def("Goblin Ringleader").keywords.has(Keywords::HASTE));
    assert!(def("Hypnotic Specter").keywords.has(Keywords::FLYING));
    assert!(def("Terravore").keywords.has(Keywords::TRAMPLE));
    for name in ["Call of the Herd", "Flash of Insight"] {
        assert!(def(name).flashback.is_some(), "{name}");
    }
    for name in ["Foil", "Thwart"] {
        assert_eq!(
            def(name).alt_cost.map(|alt| alt.condition),
            Some(AltCostCondition::Always),
            "{name}"
        );
    }
    assert!(def("Skeletal Scrying").additional_cost.is_some());
    for name in ["Secluded Steppe", "Tranquil Thicket"] {
        assert!(def(name).enters_battlefield_tapped, "{name}");
    }
    assert!(def("Funeral Charm").mode2.is_some() && def("Funeral Charm").mode3.is_some());
    assert!(def("Vision Charm").mode2.is_some() && def("Vision Charm").mode3.is_some());
    let fire = def("Fire // Ice");
    assert_eq!(fire.mana_value, 4);
    assert_eq!(fire.adventure.as_ref().map(|ice| ice.name), Some("Ice"));
    assert!(def("Rith's Grove").subtypes.contains(&Subtype::Lair));
    for (name, subtype) in [
        ("Jackal Pup", Subtype::Jackal),
        ("Hypnotic Specter", Subtype::Specter),
        ("Nantuko Shade", Subtype::Shade),
        ("Mystic Enforcer", Subtype::Mystic),
    ] {
        assert!(def(name).subtypes.contains(&subtype), "{name}");
        assert!(subtype.is_creature_type(), "{name}");
    }
}

// ---- Lands -------------------------------------------------------------------------

#[test]
fn barbarian_ring_pings_for_red_and_shoots_with_threshold() {
    let mut state = islands();
    let ring = put(&mut state, P0, "Barbarian Ring", Zone::Battlefield);
    next(&mut state);
    act(&mut state, Action::ActivateManaAbility(ring));
    assert_eq!(mana(&state, P0, ManaColor::R), 1);
    assert_eq!(state.players[0].life, 19);

    let mut state = islands();
    let ring = put(&mut state, P0, "Barbarian Ring", Zone::Battlefield);
    pool(&mut state, P0, &[ManaColor::R], 0);
    assert!(!activatable(&mut state, ring, 0), "no threshold");
    for _ in 0..7 {
        put(&mut state, P0, "Island", Zone::Graveyard);
    }
    activate(&mut state, ring, 0, &[Target::Player(P1)]);
    settled(&mut state);
    assert_eq!(zone(&state, ring), Zone::Graveyard);
    assert_eq!(state.players[1].life, 18);
}

#[test]
fn gemstone_mine_taps_three_times_for_any_color_then_is_sacrificed() {
    let mut state = islands();
    let mine = put(&mut state, P0, "Gemstone Mine", Zone::Hand);
    next(&mut state);
    act(&mut state, Action::PlayLand(mine));
    assert_eq!(statics::mining_counters(&state, mine), 3);
    for (turn, color) in [ManaColor::B, ManaColor::G, ManaColor::W]
        .into_iter()
        .enumerate()
    {
        state.objects.get_mut(mine).tapped = false;
        next(&mut state);
        act(&mut state, Action::ActivateManaAbilityChoice(mine, color));
        assert_eq!(mana(&state, P0, color), 1);
        assert_eq!(
            statics::mining_counters(&state, mine),
            2 - u8::try_from(turn).unwrap()
        );
    }
    assert_eq!(
        zone(&state, mine),
        Zone::Graveyard,
        "no mining counters left"
    );
}

#[test]
fn gemstone_mine_under_blood_moon_taps_for_red_and_keeps_its_counters() {
    let mut state = islands();
    let mine = put(&mut state, P0, "Gemstone Mine", Zone::Hand);
    next(&mut state);
    act(&mut state, Action::PlayLand(mine));
    let moon = put(&mut state, P1, "Blood Moon", Zone::Hand);
    state.active_player = P1;
    state.priority_player = P1;
    pool(&mut state, P1, &[ManaColor::R], 2);
    cast(&mut state, moon, &[]);
    settled(&mut state);
    state.active_player = P0;
    state.priority_player = P0;
    for _ in 0..4 {
        state.objects.get_mut(mine).tapped = false;
        next(&mut state);
        act(&mut state, Action::ActivateManaAbility(mine));
    }
    assert_eq!(mana(&state, P0, ManaColor::R), 4);
    assert_eq!(
        statics::mining_counters(&state, mine),
        3,
        "a Mountain's ability"
    );
    assert_eq!(zone(&state, mine), Zone::Battlefield);
}

#[test]
fn rishadan_port_taps_a_land_and_adds_colorless() {
    let mut state = islands();
    let port = put(&mut state, P0, "Rishadan Port", Zone::Battlefield);
    let island = put(&mut state, P1, "Island", Zone::Battlefield);
    next(&mut state);
    act(&mut state, Action::ActivateManaAbility(port));
    assert_eq!(mana(&state, P0, ManaColor::C), 1);
    state.objects.get_mut(port).tapped = false;
    activate(&mut state, port, 0, &[Target::Object(island)]);
    settled(&mut state);
    assert!(state.objects.get(island).tapped);
    assert!(state.objects.get(port).tapped);
}

#[test]
fn riths_grove_returns_a_non_lair_land_or_is_sacrificed() {
    let mut state = islands();
    let forest = put(&mut state, P0, "Forest", Zone::Battlefield);
    let grove = put(&mut state, P0, "Rith's Grove", Zone::Hand);
    next(&mut state);
    act(&mut state, Action::PlayLand(grove));
    settle_with(&mut state, |_, decision| match decision {
        Decision::ChooseEffectTargets {
            legal_targets,
            selected_count: 0,
            ..
        } => {
            assert_eq!(legal_targets, vec![Target::Object(forest)]);
            Action::ChooseEffectTarget(Target::Object(forest))
        }
        other => first_answer(other),
    });
    assert!(hand_contains(&state, P0, forest));
    assert_eq!(zone(&state, grove), Zone::Battlefield);
    next(&mut state);
    for color in [ManaColor::R, ManaColor::G, ManaColor::W] {
        state.objects.get_mut(grove).tapped = false;
        act(&mut state, Action::ActivateManaAbilityChoice(grove, color));
        assert_eq!(mana(&state, P0, color), 1);
    }

    // No other land: it is sacrificed.
    let mut state = islands();
    let grove = put(&mut state, P0, "Rith's Grove", Zone::Hand);
    next(&mut state);
    act(&mut state, Action::PlayLand(grove));
    settled(&mut state);
    assert_eq!(zone(&state, grove), Zone::Graveyard);
}

#[test]
fn secluded_steppe_and_tranquil_thicket_enter_tapped_and_cycle() {
    for (name, color, cost) in [
        ("Secluded Steppe", ManaColor::W, ManaColor::W),
        ("Tranquil Thicket", ManaColor::G, ManaColor::G),
    ] {
        let mut state = islands();
        let land = put(&mut state, P0, name, Zone::Hand);
        next(&mut state);
        act(&mut state, Action::PlayLand(land));
        assert!(state.objects.get(land).tapped, "{name}");
        state.objects.get_mut(land).tapped = false;
        next(&mut state);
        act(&mut state, Action::ActivateManaAbility(land));
        assert_eq!(mana(&state, P0, color), 1, "{name}");

        let mut state = islands();
        let land = put(&mut state, P0, name, Zone::Hand);
        pool(&mut state, P0, &[cost], 0);
        activate(&mut state, land, 0, &[]);
        settled(&mut state);
        assert_eq!(zone(&state, land), Zone::Graveyard, "{name}");
        assert_eq!(state.players[0].hand.len(), 1, "{name} drew");
    }
}

// ---- Spells ------------------------------------------------------------------------

#[test]
fn armageddon_destroys_every_land() {
    let mut state = islands();
    let mine = put(&mut state, P0, "Plains", Zone::Battlefield);
    let theirs = put(&mut state, P1, "Wasteland", Zone::Battlefield);
    let elves = put(&mut state, P1, "Llanowar Elves", Zone::Battlefield);
    let armageddon = put(&mut state, P0, "Armageddon", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::W], 3);
    cast(&mut state, armageddon, &[]);
    settled(&mut state);
    assert_eq!(zone(&state, mine), Zone::Graveyard);
    assert_eq!(zone(&state, theirs), Zone::Graveyard);
    assert_eq!(zone(&state, elves), Zone::Battlefield);
}

#[test]
fn call_of_the_herd_makes_an_elephant_and_flashes_back() {
    let mut state = islands();
    let call = put(&mut state, P0, "Call of the Herd", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::G], 2);
    cast(&mut state, call, &[]);
    settled(&mut state);
    let elephants = controls(&state, P0, "Elephant Token");
    assert_eq!(elephants.len(), 1);
    assert_eq!(power_toughness(&state, elephants[0]), (3, 3));
    assert_eq!(zone(&state, call), Zone::Graveyard);
    pool(&mut state, P0, &[ManaColor::G], 3);
    cast(&mut state, call, &[]);
    settled(&mut state);
    assert_eq!(controls(&state, P0, "Elephant Token").len(), 2);
    assert_eq!(zone(&state, call), Zone::Exile, "flashback exiles it");
}

#[test]
fn diabolic_edict_makes_target_player_sacrifice_a_creature() {
    let mut state = islands();
    let elves = put(&mut state, P1, "Llanowar Elves", Zone::Battlefield);
    let edict = put(&mut state, P0, "Diabolic Edict", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::B], 1);
    cast(&mut state, edict, &[Target::Player(P1)]);
    settle_taking(&mut state);
    assert_eq!(zone(&state, elves), Zone::Graveyard);
}

#[test]
fn disenchant_and_naturalize_destroy_an_artifact_or_enchantment() {
    for (name, color) in [("Disenchant", ManaColor::W), ("Naturalize", ManaColor::G)] {
        let mut state = islands();
        let ring = put(&mut state, P1, "Sol Ring", Zone::Battlefield);
        let elves = put(&mut state, P1, "Llanowar Elves", Zone::Battlefield);
        let spell = put(&mut state, P0, name, Zone::Hand);
        pool(&mut state, P0, &[color], 1);
        assert!(castable(&mut state, spell));
        act(&mut state, Action::CastSpell(spell));
        match next(&mut state) {
            Decision::ChooseTargets { legal_targets, .. } => {
                assert!(legal_targets.contains(&Target::Object(ring)));
                assert!(!legal_targets.contains(&Target::Object(elves)), "{name}");
                act(&mut state, Action::ChooseTarget(Target::Object(ring)));
            }
            other => panic!("{other:?}"),
        }
        settled(&mut state);
        assert_eq!(zone(&state, ring), Zone::Graveyard, "{name}");
    }
}

#[test]
fn fire_divides_two_damage_and_ice_taps_and_draws() {
    let mut state = islands();
    let first = put(&mut state, P1, "Llanowar Elves", Zone::Battlefield);
    let fire = put(&mut state, P0, "Fire // Ice", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::R], 1);
    assert!(castable(&mut state, fire));
    act(&mut state, Action::CastSpell(fire));
    let mut picks = 0;
    settle_with(&mut state, |_, decision| match decision {
        Decision::ChooseSpellMode { .. } => Action::ChooseSpellMode(0),
        Decision::ChooseTargets { legal_targets, .. } => {
            picks += 1;
            assert!(legal_targets.contains(&Target::Player(P1)));
            Action::ChooseTarget(if picks == 1 {
                Target::Object(first)
            } else {
                Target::Player(P1)
            })
        }
        other => first_answer(other),
    });
    assert_eq!(picks, 2);
    assert_eq!(zone(&state, first), Zone::Graveyard);
    assert_eq!(state.players[1].life, 19);
    assert_eq!(zone(&state, fire), Zone::Graveyard);

    // Both picks on one target deal it 2.
    let mut state = islands();
    let fire = put(&mut state, P0, "Fire // Ice", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::R], 1);
    act(&mut state, Action::CastSpell(fire));
    settle_with(&mut state, |_, decision| match decision {
        Decision::ChooseSpellMode { .. } => Action::ChooseSpellMode(0),
        Decision::ChooseTargets { .. } => Action::ChooseTarget(Target::Player(P1)),
        other => first_answer(other),
    });
    assert_eq!(state.players[1].life, 18);

    // Ice: tap target permanent, draw a card; it goes to the graveyard.
    let mut state = islands();
    let elves = put(&mut state, P1, "Llanowar Elves", Zone::Battlefield);
    let ice = put(&mut state, P0, "Fire // Ice", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::U], 1);
    act(&mut state, Action::CastSpell(ice));
    settle_with(&mut state, |_, decision| match decision {
        Decision::ChooseSpellMode { legal_modes, .. } => {
            assert!(legal_modes.contains(&1));
            Action::ChooseSpellMode(1)
        }
        Decision::ChooseTargets { .. } => Action::ChooseTarget(Target::Object(elves)),
        other => first_answer(other),
    });
    assert!(state.objects.get(elves).tapped);
    assert_eq!(state.players[0].hand.len(), 1);
    assert_eq!(
        zone(&state, ice),
        Zone::Graveyard,
        "a split card is not exiled"
    );
}

#[test]
fn ices_draw_may_be_dredged() {
    let mut state = islands();
    let elves = put(&mut state, P1, "Llanowar Elves", Zone::Battlefield);
    let thug = put(&mut state, P0, "Golgari Thug", Zone::Graveyard);
    let ice = put(&mut state, P0, "Fire // Ice", Zone::Hand);
    let library = state.players[0].library.len();
    pool(&mut state, P0, &[ManaColor::U], 1);
    act(&mut state, Action::CastSpell(ice));
    let mut offered = false;
    settle_with(&mut state, |_, decision| match decision {
        Decision::ChooseSpellMode { .. } => Action::ChooseSpellMode(1),
        Decision::ChooseTargets { .. } => Action::ChooseTarget(Target::Object(elves)),
        Decision::ChooseEffectTargets { legal_targets, .. }
            if legal_targets.contains(&Target::Object(thug)) && !offered =>
        {
            offered = true;
            Action::ChooseEffectTarget(Target::Object(thug))
        }
        Decision::ChooseEffectTargets {
            selected_count: 1, ..
        } => Action::FinishEffectSelection,
        other => first_answer(other),
    });
    assert!(offered, "Ice's draw offers dredge");
    assert!(state.objects.get(elves).tapped);
    assert_eq!(zone(&state, thug), Zone::Hand, "dredged instead of drawing");
    assert_eq!(
        state.players[0].library.len(),
        library - 4,
        "dredge 4 mills four"
    );
}

#[test]
fn a_split_card_half_on_the_stack_has_its_own_color_and_mana_value() {
    let mut state = islands();
    let ice = put(&mut state, P0, "Fire // Ice", Zone::Hand);
    let elves = put(&mut state, P1, "Llanowar Elves", Zone::Battlefield);
    assert_eq!(engine::object_mana_value(&state, ice), 4);
    pool(&mut state, P0, &[ManaColor::U], 1);
    act(&mut state, Action::CastSpell(ice));
    // Only Ice is affordable, so its half is chosen without asking.
    choose_target(&mut state, Target::Object(elves));
    finish_cast(&mut state);
    assert_eq!(zone(&state, ice), Zone::Stack);
    assert_eq!(engine::object_mana_value(&state, ice), 2);
    let blue = mtg_kernel::card_def::mana_color_mask(ManaColor::U);
    assert_eq!(engine::object_color_mask(&state, ice), blue);
}

mod fire_ice {
    use super::*;
    use mtg_kernel::card_def::{mana_colors_mask, CardType};
    use mtg_kernel::engine::object_color_mask;
    use mtg_kernel::event::CommittedEvent::{
        Damage, Draw, SpellCopyCeasedV1, SpellCopyCreatedV1, Tap,
    };
    use mtg_kernel::state::{
        CastMethodV4::{self, Bestow, Normal, Omen},
        StackItem, StackItemKind, StackSourceContractV4, StackTargetContractV4,
    };
    use ManaColor::{G, R, U, W};
    use Target::{Object, Player};

    fn protected_scene(caster: PlayerId, creature: &str) -> (GameState, ObjectId, ObjectId) {
        let mut state = islands();
        state.active_player = caster;
        state.priority_player = caster;
        let target = put(&mut state, caster.opponent(), creature, Zone::Battlefield);
        let spell = put(&mut state, caster, "Fire // Ice", Zone::Hand);
        assert_eq!(object_color_mask(&state, spell), mana_colors_mask(&[U, R]));
        (state, spell, target)
    }

    fn scene(caster: PlayerId) -> (GameState, ObjectId, ObjectId) {
        let (state, spell, piledriver) = protected_scene(caster, "Goblin Piledriver");
        assert_eq!(power_toughness(&state, piledriver), (1, 2));
        (state, spell, piledriver)
    }

    fn announce(state: &mut GameState, spell: ObjectId, pip: ManaColor) {
        let player = state.objects.get(spell).owner;
        assert_eq!(state.priority_player, player);
        pool(state, player, &[pip], 1);
        assert_eq!(priority(state).0, [spell]);
        act(state, Action::CastSpell(spell));
    }

    fn target_and_pay(
        state: &mut GameState,
        spell: ObjectId,
        method: CastMethodV4,
        colors: &[ManaColor],
        menu: &[Target],
        picks: &[Target],
    ) {
        let player = state.objects.get(spell).owner;
        for (index, &pick) in picks.iter().enumerate() {
            assert_eq!(
                next(state),
                Decision::ChooseTargets {
                    player,
                    spell,
                    remaining: (picks.len() - index) as u8,
                    legal_targets: menu.to_vec(),
                    can_finish: false,
                }
            );
            assert_eq!(object_color_mask(state, spell), mana_colors_mask(colors));
            act(state, Action::ChooseTarget(pick));
        }
        assert!(matches!(next(state), Decision::CastSpellOrPass { player: p, .. } if p == player));
        assert_eq!(state.players[player.index()].mana_pool, [0; 6]);
        check_hand_spell(state, spell, method, colors, picks);
    }

    fn check_hand_spell(
        state: &GameState,
        spell: ObjectId,
        method: CastMethodV4,
        colors: &[ManaColor],
        picks: &[Target],
    ) {
        let card = state.objects.get(spell);
        let player = card.owner;
        let origin = card.v4.spell_cast_origin.unwrap();
        assert_eq!(card.zone, Zone::Stack);
        assert!(card.spell_copy_origin.is_none());
        assert_eq!(origin.origin_zone, Zone::Hand);
        assert_eq!(origin.origin_zone_change_count + 1, card.zone_change_count);
        assert_eq!(origin.finalized_method, Some(method));
        assert_eq!(object_color_mask(state, spell), mana_colors_mask(colors));
        // Chandra's trigger can already be above the paid spell.
        let item = state
            .stack
            .iter()
            .rfind(|item| item.kind == StackItemKind::Spell)
            .unwrap();
        assert_eq!(item.source, spell);
        assert_eq!(item.controller, player);
        assert!(!item.is_copy);
        assert_eq!(item.v4.cast_method, Some(method));
        assert_eq!(
            item.v4.source_contract,
            Some(StackSourceContractV4::capture(state, spell, method))
        );
        assert_eq!(item.targets, picks);
        let contracts: Vec<_> = picks
            .iter()
            .map(|&pick| StackTargetContractV4::try_capture(state, pick).unwrap())
            .collect();
        assert_eq!(item.v4.target_contracts, contracts);
    }

    fn cast_fire(state: &mut GameState, fire: ObjectId, creatures: &[Target], picks: [Target; 2]) {
        announce(state, fire, R);
        let mut menu = creatures.to_vec();
        menu.extend([Player(P0), Player(P1)]);
        target_and_pay(state, fire, Normal, &[R], &menu, &picks);
    }

    // Resume the paid spell from the same priority decision in both games.
    fn replay_paid(state: &mut GameState, play: impl Fn(&mut GameState)) {
        let decision = next(state);
        assert!(matches!(decision, Decision::CastSpellOrPass { .. }));
        replay_decision(state, decision, play);
    }

    fn replay_decision(state: &mut GameState, decision: Decision, play: impl Fn(&mut GameState)) {
        let mut restored: GameState =
            serde_json::from_slice(&serde_json::to_vec(state).unwrap()).unwrap();
        assert_eq!(next(&mut restored), decision);
        assert_eq!(restored.stack, state.stack);
        for item in &state.stack {
            let source = item.source;
            assert_eq!(restored.objects.get(source), state.objects.get(source));
            assert_eq!(
                object_color_mask(&restored, source),
                object_color_mask(state, source)
            );
        }
        play(state);
        play(&mut restored);
        assert_eq!(*state, restored);
    }

    fn check_result(
        state: &GameState,
        spell: ObjectId,
        colors: &[ManaColor],
        damage: &[(Target, i32)],
    ) {
        assert!(state.stack.is_empty());
        assert_eq!(zone(state, spell), Zone::Graveyard);
        let card = state.objects.get(spell);
        assert!(card.v4.spell_cast_origin.is_none());
        assert_eq!(object_color_mask(state, spell), mana_colors_mask(colors));
        let dealt: Vec<_> = state
            .engine
            .event_history
            .iter()
            .filter_map(|event| match event {
                Damage {
                    source,
                    target,
                    amount,
                } => {
                    assert_eq!(*source, spell);
                    Some((*target, *amount))
                }
                _ => None,
            })
            .collect();
        assert_eq!(dealt, damage);
        assert_eq!(state.players[card.owner.index()].life, 20);
    }

    #[test]
    fn fire_deals_both_points_to_piledriver_as_one_event() {
        for caster in [P0, P1] {
            let (mut state, fire, piledriver) = scene(caster);
            let goblin = Object(piledriver);
            cast_fire(&mut state, fire, &[goblin], [goblin, goblin]);
            replay_paid(&mut state, settled);
            check_result(&state, fire, &[U, R], &[(goblin, 2)]);
            assert_eq!(zone(&state, piledriver), Zone::Graveyard);
            assert_eq!(state.players[caster.opponent().index()].life, 20);
        }
    }

    #[test]
    fn fire_deals_one_to_piledriver_and_one_to_the_player_in_either_order() {
        for caster in [P0, P1] {
            for player_first in [false, true] {
                let (mut state, fire, piledriver) = scene(caster);
                let mut picks = [Object(piledriver), Player(caster.opponent())];
                if player_first {
                    picks.reverse();
                }
                cast_fire(&mut state, fire, &[Object(piledriver)], picks);
                replay_paid(&mut state, settled);
                check_result(&state, fire, &[U, R], &picks.map(|pick| (pick, 1)));
                assert_eq!(zone(&state, piledriver), Zone::Battlefield);
                assert_eq!(state.objects.get(piledriver).damage, 1);
                assert_eq!(state.players[caster.opponent().index()].life, 19);
            }
        }
    }

    #[test]
    fn ice_excludes_piledriver_taps_the_island_and_draws() {
        for caster in [P0, P1] {
            let (mut state, ice, piledriver) = scene(caster);
            let island = put(&mut state, caster.opponent(), "Island", Zone::Battlefield);
            let top = state.players[caster.index()].library[0];
            announce(&mut state, ice, U);
            let only = [Object(island)];
            target_and_pay(&mut state, ice, Omen, &[U], &only, &only);
            replay_paid(&mut state, settled);
            check_result(&state, ice, &[U, R], &[]);
            assert_eq!(zone(&state, piledriver), Zone::Battlefield);
            assert!(!state.objects.get(piledriver).tapped);
            assert!(state.objects.get(island).tapped);
            assert_eq!(state.players[caster.index()].hand, [top]);
            let mut events = state.engine.event_history.iter();
            assert!(events.any(|e| *e == Tap { object: island }));
            let draw = Draw {
                player: caster,
                object: Some(top),
            };
            assert!(events.any(|e| *e == draw));
            assert_eq!(state.players[caster.opponent().index()].life, 20);
        }
    }

    // Checkpoint both the paid spell or copy and the paid response above it.
    fn respond(
        state: &mut GameState,
        response: ObjectId,
        pip: ManaColor,
        colors: &[ManaColor],
        menu: &[Target],
        target: ObjectId,
        check: impl Fn(&mut GameState),
    ) {
        let spells = state.stack.clone();
        let opponent = state.objects.get(response).owner;
        replay_paid(state, |game| {
            pass_to(game, opponent);
            announce(game, response, pip);
            target_and_pay(game, response, Normal, colors, menu, &[Object(target)]);
            assert_eq!(game.stack.len(), spells.len() + 1);
            assert_eq!(&game.stack[..spells.len()], spells.as_slice());
            replay_paid(game, |branch| {
                pass_until(branch, |s| zone(s, response) == Zone::Graveyard);
                // Only Negate takes a spell off the stack in these responses.
                let first_remaining = usize::from(target == spells[0].source);
                assert_eq!(branch.stack.as_slice(), &spells[first_remaining..]);
                for item in &branch.stack {
                    assert_eq!(zone(branch, item.source), Zone::Stack);
                }
                check(branch);
                settled(branch);
            });
        });
    }

    #[test]
    fn fire_does_not_redistribute_a_removed_targets_point() {
        for caster in [P0, P1] {
            let (mut state, fire, piledriver) = scene(caster);
            let opponent = caster.opponent();
            let elves = put(&mut state, opponent, "Llanowar Elves", Zone::Battlefield);
            let bounce = put(&mut state, opponent, "Echoing Truth", Zone::Hand);
            let goblin = Object(piledriver);
            let elf = Object(elves);
            cast_fire(&mut state, fire, &[goblin, elf], [elf, goblin]);
            respond(&mut state, bounce, U, &[U], &[elf], elves, |game| {
                assert_eq!(zone(game, elves), Zone::Hand);
                assert_eq!(object_color_mask(game, fire), mana_colors_mask(&[R]));
            });
            check_result(&state, fire, &[U, R], &[(goblin, 1)]);
            assert_eq!(state.players[opponent.index()].hand, [elves]);
            assert_eq!(state.players[opponent.index()].life, 20);
            assert_eq!(zone(&state, piledriver), Zone::Battlefield);
            assert_eq!(state.objects.get(piledriver).damage, 1);
        }
    }

    fn announce_under_lattice(
        state: &mut GameState,
        spell: ObjectId,
        method: CastMethodV4,
    ) -> (ObjectId, ObjectId, ObjectId) {
        let caster = state.objects.get(spell).owner;
        // Paint each half the color of the other, then cover it with Lattice.
        let (paint, pip, mode) = if method == Omen { (R, U, 1) } else { (U, R, 0) };
        let painter = put(state, caster, "Painter's Servant", Zone::Hand);
        pool(state, caster, &[], 2);
        cast(state, painter, &[]);
        assert!(matches!(
            settle(state),
            Some(Decision::ChooseEffectOption { player, option_count: 5, .. }) if player == caster
        ));
        act(state, Action::ChooseEffectOption(paint.pool_index() as u16));
        settled(state);
        assert_eq!(state.objects.get(painter).v4.chosen_color, Some(paint));
        let lattice = put(state, caster, "Mycosynth Lattice", Zone::Hand);
        pool(state, caster, &[], 6);
        cast(state, lattice, &[]);
        settled(state);
        assert_eq!(object_color_mask(state, spell), 0);

        let remove = put(state, caster.opponent(), "Disenchant", Zone::Hand);
        announce(state, spell, pip);
        assert_eq!(
            next(state),
            Decision::ChooseSpellMode {
                player: caster,
                spell,
                mode_count: 2,
                legal_modes: vec![0, 1],
            }
        );
        act(state, Action::ChooseSpellMode(mode));
        (painter, lattice, remove)
    }

    #[test]
    fn fire_rechecks_painters_blue_only_if_lattice_leaves() {
        for caster in [P0, P1] {
            for remove_lattice in [false, true] {
                let (mut state, fire, piledriver) = scene(caster);
                let opponent = caster.opponent();
                let (painter, lattice, remove) = announce_under_lattice(&mut state, fire, Normal);
                let goblin = Object(piledriver);
                // Each menu visits P0's battlefield first. Lattice makes all three artifacts.
                let mut menu = [goblin, Object(painter), Player(P0), Player(P1)];
                let mut artifacts = [goblin, Object(painter), Object(lattice)];
                if caster == P0 {
                    menu.swap(0, 1);
                    artifacts.rotate_left(1);
                }
                let picks = [goblin, Player(opponent)];
                target_and_pay(&mut state, fire, Normal, &[], &menu, &picks);
                let target = if remove_lattice { lattice } else { painter };
                respond(&mut state, remove, W, &[], &artifacts, target, |game| {
                    assert_eq!(zone(game, target), Zone::Graveyard);
                    let mask = if remove_lattice {
                        mana_colors_mask(&[R, U])
                    } else {
                        0
                    };
                    assert_eq!(object_color_mask(game, fire), mask);
                    assert_eq!(
                        engine::damage_is_prevented_by_protection(game, fire, goblin),
                        remove_lattice
                    );
                });
                if remove_lattice {
                    check_result(&state, fire, &[U, R], &[(Player(opponent), 1)]);
                    assert_eq!(state.objects.get(piledriver).damage, 0);
                } else {
                    check_result(&state, fire, &[], &picks.map(|pick| (pick, 1)));
                    assert_eq!(state.objects.get(piledriver).damage, 1);
                }
                assert_eq!(zone(&state, piledriver), Zone::Battlefield);
                assert_eq!(state.players[opponent.index()].life, 19);
            }
        }
    }

    fn chandra_scene(caster: PlayerId) -> (GameState, ObjectId, ObjectId, ObjectId) {
        let (mut state, spell, piledriver) = scene(caster);
        let chandra = put(&mut state, caster, "Chandra, Hope's Beacon", Zone::Hand);
        pool(&mut state, caster, &[R, R], 4);
        cast(&mut state, chandra, &[]);
        settled(&mut state);
        assert_eq!(state.players[caster.index()].mana_pool, [0; 6]);
        assert_eq!(zone(&state, chandra), Zone::Battlefield);
        (state, spell, piledriver, chandra)
    }

    fn keep_targets(
        state: &mut GameState,
        spell: ObjectId,
        chandra: ObjectId,
        method: CastMethodV4,
        colors: &[ManaColor],
        menu: &[Target],
        picks: &[Target],
    ) {
        target_and_pay(state, spell, method, colors, menu, picks);
        assert_eq!(state.stack.len(), 2);
        let original = state.stack[0].clone();
        assert_eq!(original.source, spell);
        assert_eq!(state.stack[1].kind, StackItemKind::TriggeredAbility);
        assert_eq!(state.stack[1].source, chandra);
        for _ in picks {
            assert_eq!(
                settle(state),
                Some(Decision::ChooseEffectTargets {
                    player: original.controller,
                    source: chandra,
                    selected_count: 0,
                    min_targets: 0,
                    max_targets: 1,
                    legal_targets: menu.to_vec(),
                    can_finish: true,
                })
            );
            act(state, Action::FinishEffectSelection);
        }
        assert!(
            matches!(next(state), Decision::CastSpellOrPass { player, .. } if player == original.controller)
        );
        assert_eq!(state.stack.len(), 2);
        assert_eq!(state.stack[0], original);
        let item = &state.stack[1];
        let copy = item.source;
        assert_ne!(copy, spell);
        assert_ne!(item.v4.stack_item_id, original.v4.stack_item_id);
        assert_eq!(item.kind, StackItemKind::Spell);
        assert!(item.is_copy);
        assert_eq!(item.controller, original.controller);
        assert_eq!(item.v4.cast_method, Some(method));
        assert_eq!(
            item.v4.source_contract,
            Some(StackSourceContractV4::capture(state, copy, method))
        );
        assert_eq!(item.targets, picks);
        assert_eq!(item.v4.target_contracts, original.v4.target_contracts);
        let source = state.objects.get(copy);
        assert_eq!(source.spell_copy_origin.unwrap().parent, spell);
        assert!(source.v4.spell_cast_origin.is_none());
        for id in [spell, copy] {
            assert_eq!(zone(state, id), Zone::Stack);
            assert_eq!(object_color_mask(state, id), mana_colors_mask(colors));
        }
    }

    fn spell_events(state: &GameState) -> Vec<event::CommittedEvent> {
        state
            .engine
            .event_history
            .iter()
            .filter(|event| {
                matches!(
                    event,
                    SpellCopyCreatedV1 { .. }
                        | Damage { .. }
                        | Tap { .. }
                        | Draw { .. }
                        | SpellCopyCeasedV1 { .. }
                )
            })
            .cloned()
            .collect()
    }

    fn copy_markers(
        state: &GameState,
        item: &StackItem,
    ) -> (event::CommittedEvent, event::CommittedEvent) {
        assert!(item.is_copy);
        let copy = item.source;
        let stack_item_id = item.v4.stack_item_id;
        (
            SpellCopyCreatedV1 {
                copy,
                stack_item_id,
                origin: state.objects.get(copy).spell_copy_origin.unwrap(),
            },
            SpellCopyCeasedV1 {
                copy,
                stack_item_id,
            },
        )
    }

    fn fire_shares(
        spell: &StackItem,
        piledriver: ObjectId,
        blue: bool,
    ) -> impl Iterator<Item = event::CommittedEvent> + '_ {
        spell
            .targets
            .iter()
            .copied()
            .filter(move |&target| !blue || target != Object(piledriver))
            .map(move |target| Damage {
                source: spell.source,
                target,
                amount: 1,
            })
    }

    fn resolve_copy(state: &mut GameState, piledriver: ObjectId, blue: bool) {
        let item = state.stack.last().unwrap().clone();
        let (created, ceased) = copy_markers(state, &item);
        let copy = item.source;
        let caster = item.controller;
        let printed = mana_colors_mask(&[U, R]);
        let mask = if blue {
            printed
        } else {
            mana_colors_mask(&[R])
        };
        for spell in &state.stack {
            assert_eq!(object_color_mask(state, spell.source), mask);
            assert_eq!(
                engine::damage_is_prevented_by_protection(state, spell.source, Object(piledriver)),
                blue
            );
        }
        let mut expected = vec![created];
        assert_eq!(spell_events(state), expected);
        let remaining = state.stack.len() - 1;
        pass_until(state, |game| game.stack.len() == remaining);
        expected.extend(fire_shares(&item, piledriver, blue));
        expected.push(ceased);
        assert_eq!(spell_events(state), expected);
        assert_eq!(zone(state, piledriver), Zone::Battlefield);
        assert_eq!(
            state.objects.get(piledriver).damage,
            if blue { 0 } else { 1 }
        );
        assert_eq!(state.players[caster.opponent().index()].life, 19);
        assert_eq!(state.players[caster.index()].life, 20);

        check_ceased(state, copy);
    }

    // A ceased copy still says Stack but has no row or physical destination.
    fn check_ceased(state: &GameState, copy: ObjectId) {
        let printed = mana_colors_mask(&[U, R]);
        assert!(state.stack.iter().all(|row| row.source != copy));
        assert_eq!(zone(state, copy), Zone::Stack);
        assert_eq!(state.objects.get(copy).v4.effective_color_mask, printed);
        assert_eq!(object_color_mask(state, copy), printed);
        assert!(!state.exile.contains(&copy));
        for player in &state.players {
            assert!(!player.graveyard.contains(&copy));
            assert!(!player.battlefield.contains(&copy));
            assert!(!player.hand.contains(&copy));
            assert!(!player.library.contains(&copy));
        }
    }

    fn resolve_both(state: &mut GameState, piledriver: ObjectId, blue: bool) {
        assert_eq!(state.stack.len(), 2);
        let original = state.stack[0].clone();
        let caster = original.controller;
        let opponent = caster.opponent();
        let fire = original.source;
        let color = object_color_mask(state, fire);
        resolve_copy(state, piledriver, blue);
        assert_eq!(state.stack[0], original);
        assert_eq!(object_color_mask(state, fire), color);
        let mut expected = spell_events(state);
        expected.extend(fire_shares(&original, piledriver, blue));
        settled(state);
        assert_eq!(spell_events(state), expected);
        assert_eq!(state.players[opponent.index()].life, 18);
        assert_eq!(state.players[caster.index()].life, 20);
        if blue {
            assert_eq!(zone(state, piledriver), Zone::Battlefield);
            assert_eq!(state.objects.get(piledriver).damage, 0);
        } else {
            assert_eq!(zone(state, piledriver), Zone::Graveyard);
            assert_eq!(state.players[opponent.index()].graveyard, [piledriver]);
        }
        assert_eq!(zone(state, fire), Zone::Graveyard);
        assert!(state.players[caster.index()].graveyard.contains(&fire));
        assert!(state.objects.get(fire).v4.spell_cast_origin.is_none());
        assert_eq!(object_color_mask(state, fire), mana_colors_mask(&[U, R]));
    }

    fn copy_red_fire(
        state: &mut GameState,
        fire: ObjectId,
        piledriver: ObjectId,
        chandra: ObjectId,
        player_first: bool,
    ) {
        let caster = state.objects.get(fire).owner;
        let mut menu = [Object(chandra), Object(piledriver), Player(P0), Player(P1)];
        if caster == P1 {
            menu.swap(0, 1);
        }
        let mut picks = [Object(piledriver), Player(caster.opponent())];
        if player_first {
            picks.reverse();
        }
        announce(state, fire, R);
        keep_targets(state, fire, chandra, Normal, &[R], &menu, &picks);
    }

    #[test]
    fn chandras_fire_copy_marks_piledriver_before_the_original_kills_it() {
        for caster in [P0, P1] {
            for player_first in [false, true] {
                let (mut state, fire, piledriver, chandra) = chandra_scene(caster);
                copy_red_fire(&mut state, fire, piledriver, chandra, player_first);
                replay_paid(&mut state, |game| resolve_both(game, piledriver, false));
            }
        }
    }

    #[test]
    fn chandras_fire_copy_stays_red_after_negate_counters_the_original() {
        for caster in [P0, P1] {
            let (mut state, fire, piledriver, chandra) = chandra_scene(caster);
            let opponent = caster.opponent();
            let negate = put(&mut state, opponent, "Negate", Zone::Hand);
            copy_red_fire(&mut state, fire, piledriver, chandra, true);
            let menu = [Object(fire), Object(state.stack[1].source)];
            respond(&mut state, negate, U, &[U], &menu, fire, |branch| {
                assert_eq!(zone(branch, fire), Zone::Graveyard);
                assert_eq!(object_color_mask(branch, fire), mana_colors_mask(&[U, R]));
                resolve_copy(branch, piledriver, false);
                assert!(branch.stack.is_empty());
            });
        }
    }

    #[test]
    fn chandras_fire_copy_and_original_lose_only_piledrivers_share_when_painter_adds_blue() {
        for caster in [P0, P1] {
            let (mut state, fire, piledriver, chandra) = chandra_scene(caster);
            let opponent = caster.opponent();
            let (painter, lattice, remove) = announce_under_lattice(&mut state, fire, Normal);
            let mut artifacts = [
                Object(chandra),
                Object(painter),
                Object(lattice),
                Object(piledriver),
            ];
            if caster == P1 {
                artifacts.rotate_right(1);
            }
            let mut menu = artifacts.to_vec();
            menu.retain(|&target| target != Object(lattice));
            menu.extend([Player(P0), Player(P1)]);
            let picks = [Object(piledriver), Player(opponent)];
            keep_targets(&mut state, fire, chandra, Normal, &[], &menu, &picks);
            respond(&mut state, remove, W, &[], &artifacts, lattice, |branch| {
                assert_eq!(zone(branch, lattice), Zone::Graveyard);
                assert_eq!(zone(branch, painter), Zone::Battlefield);
                resolve_both(branch, piledriver, true);
            });
        }
    }

    fn put_acolyte(state: &mut GameState, caster: PlayerId) -> ObjectId {
        let opponent = caster.opponent();
        put(state, opponent, "Crimson Acolyte", Zone::Battlefield)
    }

    fn check_offer(state: &mut GameState, spell: ObjectId, offered: bool) {
        check_hand_offer(state, spell, &[U, R], offered);
    }

    fn check_hand_offer(
        state: &mut GameState,
        spell: ObjectId,
        colors: &[ManaColor],
        offered: bool,
    ) {
        let card = state.objects.get(spell).clone();
        let player = card.owner;
        assert_eq!(card.zone, Zone::Hand);
        let mana = state.players[player.index()].mana_pool;
        let decision = next(state);
        let Decision::CastSpellOrPass {
            player: actor,
            castable_spells,
            ..
        } = &decision
        else {
            panic!("expected priority, got {decision:?}");
        };
        assert_eq!(*actor, player);
        assert_eq!(
            castable_spells.as_slice(),
            offered.then_some(spell).as_slice()
        );
        replay_decision(state, decision, |game| {
            assert_eq!(game.objects.get(spell), &card);
            assert_eq!(object_color_mask(game, spell), mana_colors_mask(colors));
            assert_eq!(game.players[player.index()].mana_pool, mana);
            assert!(game.engine.pending_cast.is_none());
            if offered {
                act(game, Action::CastSpell(spell));
            }
        });
    }

    fn resolve_offer(
        state: &mut GameState,
        spell: ObjectId,
        method: CastMethodV4,
        color: ManaColor,
        menu: &[Target],
        picks: &[Target],
    ) {
        // Check the full menu, cost and contracts without a reload, then
        // compare with a fresh checkpoint at each pick and at paid priority.
        let mut uninterrupted = state.clone();
        target_and_pay(&mut uninterrupted, spell, method, &[color], menu, picks);
        for &pick in picks {
            let decision = next(state);
            replay_decision(state, decision, |game| {
                act(game, Action::ChooseTarget(pick))
            });
        }
        assert!(matches!(next(state), Decision::CastSpellOrPass { .. }));
        assert_eq!(*state, uninterrupted);
        replay_paid(state, settled);
    }

    fn resolve_piledriver_offer(
        state: &mut GameState,
        fire: ObjectId,
        piledriver: ObjectId,
        menu: &[Target],
    ) {
        let goblin = Object(piledriver);
        resolve_offer(state, fire, Normal, R, menu, &[goblin; 2]);
        check_result(state, fire, &[U, R], &[(goblin, 2)]);
        assert_eq!(zone(state, piledriver), Zone::Graveyard);
    }

    fn resolve_acolyte_offer(
        state: &mut GameState,
        ice: ObjectId,
        piledriver: ObjectId,
        acolyte: ObjectId,
    ) {
        let caster = state.objects.get(ice).owner;
        let top = state.players[caster.index()].library[0];
        let target = [Object(acolyte)];
        resolve_offer(state, ice, Omen, U, &target, &target);
        check_result(state, ice, &[U, R], &[]);
        assert_eq!(zone(state, piledriver), Zone::Battlefield);
        assert!(!state.objects.get(piledriver).tapped);
        assert_eq!(state.objects.get(piledriver).damage, 0);
        assert!(state.objects.get(acolyte).tapped);
        assert_eq!(state.players[caster.index()].graveyard, [ice]);
        assert_eq!(state.players[caster.index()].hand, [top]);
        assert_eq!(
            spell_events(state),
            [
                Tap { object: acolyte },
                Draw {
                    player: caster,
                    object: Some(top),
                },
            ]
        );
    }

    #[test]
    fn ice_is_offered_with_only_piledriver_and_crimson_acolyte() {
        for caster in [P0, P1] {
            let (mut state, ice, piledriver) = scene(caster);
            let acolyte = put_acolyte(&mut state, caster);
            assert!(state.players[caster.index()].battlefield.is_empty());
            assert_eq!(
                state.players[caster.opponent().index()].battlefield,
                [piledriver, acolyte]
            );
            pool(&mut state, caster, &[U], 1);
            check_offer(&mut state, ice, true);
            resolve_acolyte_offer(&mut state, ice, piledriver, acolyte);
        }
    }

    #[test]
    fn ice_is_unavailable_with_piledriver_alone_and_no_red_mana() {
        for caster in [P0, P1] {
            let (mut state, ice, _) = scene(caster);
            pool(&mut state, caster, &[U], 1);
            check_offer(&mut state, ice, false);
            assert!(state.stack.is_empty());
            assert!(spell_events(&state).is_empty());
        }
    }

    fn scarlett_ice_offer(
        caster: PlayerId,
        creature: &str,
        offered: bool,
    ) -> (GameState, ObjectId, ObjectId) {
        let opponent = caster.opponent();
        let mut state = islands();
        state.active_player = opponent;
        state.priority_player = opponent;
        let target = put(&mut state, opponent, creature, Zone::Battlefield);
        let scarlett = put(&mut state, caster, "Headliner Scarlett", Zone::Battlefield);
        let ice = put(&mut state, caster, "Fire // Ice", Zone::Library);
        let bolt = put(&mut state, caster, "Lightning Bolt", Zone::Hand);
        pass_until(&mut state, |s| {
            s.active_player == caster && s.step == Step::Upkeep && !s.stack.is_empty()
        });
        assert_eq!(state.stack.last().unwrap().source, scarlett);
        settled(&mut state);
        assert_eq!(state.exile, [ice]);

        // Remove Scarlett after her trigger resolves so Ice has no fallback target.
        pool(&mut state, caster, &[R], 0);
        cast(&mut state, bolt, &[Object(scarlett)]);
        replay_paid(&mut state, settled);
        check_result(&state, bolt, &[R], &[(Object(scarlett), 3)]);
        assert_eq!(zone(&state, scarlett), Zone::Graveyard);
        assert!(state.players[caster.index()].battlefield.is_empty());
        assert_eq!(state.players[opponent.index()].battlefield, [target]);
        assert!(!state.objects.get(target).tapped);
        assert_eq!(state.players[caster.index()].mana_pool, [0; 6]);
        pool(&mut state, caster, &[U], 1);

        let card = state.objects.get(ice).clone();
        assert_eq!(card.zone, Zone::Exile);
        assert_eq!(card.v4.face_down_v1.unwrap().lookers, 1 << caster.index());
        let permission = engine::PlayPermission {
            object: ice,
            holder: caster,
            zone_change_generation: card.zone_change_count,
            play_or_cast: engine::PlayOrCast::Cast,
            expiry: engine::PlayPermissionExpiry::EndOfTurn,
            without_mana_cost: Default::default(),
            any_mana_type: Default::default(),
        };
        assert_eq!(state.engine.exile_play_permissions, [permission]);
        let surface = mtg_kernel::surface_v2::HarnessSurfaceV2::new();
        let views = |game: &GameState| {
            [caster, opponent]
                .map(|viewer| mtg_kernel::rl::observe_v2(game, &surface, viewer, 0).unwrap())
        };
        let before = views(&state);
        assert_eq!(before[0].known_face_down_cards.len(), 1);
        assert_eq!(before[0].known_face_down_cards[0].card_db_id, card.card_def);
        assert!(before[1].known_face_down_cards.is_empty());
        let decision = next(&mut state);
        assert!(
            matches!(
                &decision,
                Decision::CastSpellOrPass { player, castable_spells, .. }
                    if *player == caster && castable_spells.as_slice() == offered.then_some(ice).as_slice()
            ),
            "{creature}: {decision:?}"
        );
        replay_decision(&mut state, decision, |game| {
            assert_eq!(game.objects.get(ice), &card);
            assert_eq!(object_color_mask(game, ice), 0);
            assert_eq!(game.engine.exile_play_permissions, [permission]);
            assert_eq!(views(game), before);
            assert!(game.engine.pending_cast.is_none());
            if offered {
                act(game, Action::CastSpell(ice));
            }
        });
        (state, ice, target)
    }

    #[test]
    fn scarlett_does_not_offer_ice_against_a_lone_protected_permanent() {
        for caster in [P0, P1] {
            for creature in [
                "Guardian of the Guildpact",
                "Goblin Piledriver",
                "Emrakul, the Aeons Torn",
            ] {
                scarlett_ice_offer(caster, creature, false);
            }
        }
    }

    #[test]
    fn scarlett_offers_ice_from_concealed_exile_to_tap_crimson_acolyte() {
        use mtg_kernel::state::{SpellCastOriginV4, SpellCastRouteV4};

        for caster in [P0, P1] {
            let (mut state, ice, acolyte) = scarlett_ice_offer(caster, "Crimson Acolyte", true);
            let generation = state.engine.exile_play_permissions[0].zone_change_generation;
            let top = state.players[caster.index()].library[0];
            let pick = Object(acolyte);
            let decision = next(&mut state);
            assert_eq!(
                decision,
                Decision::ChooseTargets {
                    player: caster,
                    spell: ice,
                    remaining: 1,
                    legal_targets: vec![pick],
                    can_finish: false,
                }
            );
            replay_decision(&mut state, decision, |game| {
                assert_eq!(object_color_mask(game, ice), mana_colors_mask(&[U]));
                act(game, Action::ChooseTarget(pick));
            });
            replay_paid(&mut state, |game| {
                assert_eq!(game.players[caster.index()].mana_pool, [0; 6]);
                assert!(game.exile.is_empty());
                let card = game.objects.get(ice);
                assert_eq!(card.zone, Zone::Stack);
                assert!(card.v4.face_down_v1.is_none());
                assert_eq!(card.zone_change_count, generation + 1);
                assert_eq!(
                    card.v4.spell_cast_origin,
                    Some(SpellCastOriginV4 {
                        origin_zone: Zone::Exile,
                        origin_zone_change_count: generation,
                        route: SpellCastRouteV4::ExilePermission {
                            holder: caster,
                            permission_zone_change_count: generation,
                        },
                        finalized_method: Some(Omen),
                    })
                );
                assert_eq!(object_color_mask(game, ice), mana_colors_mask(&[U]));
                let item = game.stack.last().unwrap();
                assert_eq!(item.source, ice);
                assert_eq!(
                    item.v4.source_contract,
                    Some(StackSourceContractV4::capture(game, ice, Omen))
                );
                assert_eq!(item.targets, [pick]);
                assert_eq!(
                    item.v4.target_contracts,
                    [StackTargetContractV4::try_capture(game, pick).unwrap()]
                );
                settled(game);
            });
            assert_eq!(zone(&state, ice), Zone::Graveyard);
            assert_eq!(object_color_mask(&state, ice), mana_colors_mask(&[U, R]));
            assert_eq!(zone(&state, acolyte), Zone::Battlefield);
            assert!(state.objects.get(acolyte).tapped);
            assert_eq!(state.players[caster.index()].hand, [top]);
            assert_eq!(
                &spell_events(&state)[1..],
                [
                    Tap { object: acolyte },
                    Draw {
                        player: caster,
                        object: Some(top),
                    },
                ]
            );
        }
    }

    #[test]
    fn both_payable_halves_offer_their_own_protected_targets() {
        for caster in [P0, P1] {
            for mode in [0, 1] {
                let (mut state, spell, piledriver) = scene(caster);
                let acolyte = put_acolyte(&mut state, caster);
                pool(&mut state, caster, &[U, R], 0);
                check_offer(&mut state, spell, true);
                let decision = next(&mut state);
                assert_eq!(
                    decision,
                    Decision::ChooseSpellMode {
                        player: caster,
                        spell,
                        mode_count: 2,
                        legal_modes: vec![0, 1],
                    }
                );
                replay_decision(&mut state, decision, |game| {
                    let pending = game.engine.pending_cast.as_ref().unwrap();
                    assert_eq!(pending.spell, spell);
                    assert_eq!(pending.mode_chosen, None);
                    assert_eq!(object_color_mask(game, spell), mana_colors_mask(&[U, R]));
                    act(game, Action::ChooseSpellMode(mode));
                });
                if mode == 1 {
                    resolve_acolyte_offer(&mut state, spell, piledriver, acolyte);
                } else {
                    let menu = [Object(piledriver), Player(P0), Player(P1)];
                    resolve_piledriver_offer(&mut state, spell, piledriver, &menu);
                    assert!(!state.objects.get(acolyte).tapped);
                    assert!(state.players[caster.index()].hand.is_empty());
                }
            }
        }
    }

    fn shroud_players_and_veil_creature(state: &mut GameState, creature: ObjectId) {
        for player in [P0, P1] {
            put(state, player, "Solitary Confinement", Zone::Battlefield);
        }
        // Veil checks the source's colors independently of protection.
        let opponent = state.objects.get(creature).controller;
        let veil = put(state, opponent, "Veil of Summer", Zone::Hand);
        pass_to(state, opponent);
        pool(state, opponent, &[ManaColor::G], 0);
        cast(state, veil, &[]);
        settled(state);
        assert_eq!(zone(state, veil), Zone::Graveyard);
        let e3 = state.eternal_v1.as_ref().unwrap().e3.as_ref().unwrap();
        let shield = &e3.veils[0];
        assert_eq!(shield.player, opponent);
        assert!(shield.permanents.iter().any(|link| link.object == creature));
    }

    #[test]
    fn fire_is_offered_when_player_shroud_leaves_only_veiled_piledriver() {
        for caster in [P0, P1] {
            let (mut state, fire, piledriver) = scene(caster);
            shroud_players_and_veil_creature(&mut state, piledriver);
            pool(&mut state, caster, &[R], 1);
            check_offer(&mut state, fire, true);
            resolve_piledriver_offer(&mut state, fire, piledriver, &[Object(piledriver)]);
        }
    }

    #[test]
    fn fire_is_unavailable_when_player_shroud_leaves_only_veiled_guardian() {
        for caster in [P0, P1] {
            let (mut state, fire, guardian) = protected_scene(caster, "Guardian of the Guildpact");
            shroud_players_and_veil_creature(&mut state, guardian);
            pool(&mut state, caster, &[R], 1);
            check_offer(&mut state, fire, false);
            assert!(state.stack.is_empty());
            assert_eq!(state.objects.get(guardian).damage, 0);
        }
    }

    #[test]
    fn ice_is_unavailable_when_guardian_is_the_only_permanent() {
        for caster in [P0, P1] {
            let (mut state, ice, guardian) = protected_scene(caster, "Guardian of the Guildpact");
            pool(&mut state, caster, &[U], 1);
            check_offer(&mut state, ice, false);
            assert!(!state.objects.get(guardian).tapped);
            assert!(spell_events(&state).is_empty());
        }
    }

    #[test]
    fn neither_monocolored_half_offers_guardian_alongside_legal_targets() {
        for caster in [P0, P1] {
            for pip in [R, U] {
                let (mut state, spell, piledriver) = scene(caster);
                let acolyte = put_acolyte(&mut state, caster);
                let guardian = put(
                    &mut state,
                    caster.opponent(),
                    "Guardian of the Guildpact",
                    Zone::Battlefield,
                );
                pool(&mut state, caster, &[pip], 1);
                check_offer(&mut state, spell, true);
                if pip == R {
                    let menu = [Object(piledriver), Player(P0), Player(P1)];
                    resolve_piledriver_offer(&mut state, spell, piledriver, &menu);
                } else {
                    resolve_acolyte_offer(&mut state, spell, piledriver, acolyte);
                }
                assert_eq!(zone(&state, guardian), Zone::Battlefield);
                assert_eq!(state.objects.get(guardian).damage, 0);
                assert!(!state.objects.get(guardian).tapped);
            }
        }
    }

    #[test]
    fn omniscience_offers_free_fire_against_veiled_piledriver_with_players_shrouded() {
        for caster in [P0, P1] {
            let (mut state, fire, piledriver) = scene(caster);
            shroud_players_and_veil_creature(&mut state, piledriver);
            assert_eq!(state.players[caster.index()].mana_pool, [0; 6]);
            check_offer(&mut state, fire, false);
            put(&mut state, caster, "Omniscience", Zone::Battlefield);
            check_offer(&mut state, fire, true);
            // Ice can also target an enchantment. Choose Fire explicitly.
            choose_hand_form(&mut state, fire, 0);
            assert!(matches!(next(&mut state), Decision::ChooseTargets { .. }));
            let pending = state.engine.pending_cast.as_ref().unwrap();
            assert_eq!(pending.spell, fire);
            assert_eq!(pending.mode_chosen, Some(0));
            assert_eq!(
                pending.hand_free_cast_v1,
                Some(engine::HandFreeCastV1::Undecided)
            );
            resolve_piledriver_offer(&mut state, fire, piledriver, &[Object(piledriver)]);
        }
    }

    fn cast_payment(state: &GameState, spell: ObjectId) -> (u16, bool) {
        let records = &state.eternal_v1.as_ref().unwrap().vintage.cast_mana;
        let paid = records.last().unwrap();
        assert_eq!(paid.spell.object, spell);
        (paid.total, paid.colored)
    }

    fn choose_hand_form(state: &mut GameState, spell: ObjectId, form: u8) {
        let decision = next(state);
        assert_eq!(
            decision,
            Decision::ChooseSpellMode {
                player: state.objects.get(spell).owner,
                spell,
                mode_count: 2,
                legal_modes: vec![0, 1],
            }
        );
        replay_decision(state, decision, |game| {
            assert_eq!(game.engine.pending_cast.as_ref().unwrap().mode_chosen, None);
            act(game, Action::ChooseSpellMode(form));
        });
    }

    fn choose_second_target(
        state: &mut GameState,
        spell: ObjectId,
        color: ManaColor,
        menu: Vec<Target>,
        target: Target,
    ) {
        let decision = next(state);
        assert_eq!(
            decision,
            Decision::ChooseTargets {
                player: state.objects.get(spell).owner,
                spell,
                remaining: 1,
                legal_targets: menu,
                can_finish: false,
            }
        );
        replay_decision(state, decision, |game| {
            assert_eq!(
                game.engine.pending_cast.as_ref().unwrap().mode_chosen,
                Some(1)
            );
            assert_eq!(object_color_mask(game, spell), mana_colors_mask(&[color]));
            act(game, Action::ChooseTarget(target));
        });
    }

    // If only one price is payable, the very next decision must be priority.
    // In these fixtures paying spends the entire pool, including any tax.
    fn finish_hand_cast(
        state: &mut GameState,
        spell: ObjectId,
        method: CastMethodV4,
        color: ManaColor,
        picks: &[Target],
        choice: Option<u16>,
        spent: (u16, bool),
    ) {
        let caster = state.objects.get(spell).owner;
        let mana = state.players[caster.index()].mana_pool;
        if let Some(index) = choice {
            let decision = next(state);
            assert_eq!(
                decision,
                Decision::ChooseEffectOption {
                    player: caster,
                    source: spell,
                    option_count: 2,
                }
            );
            replay_decision(state, decision, |game| {
                let pending = game.engine.pending_cast.as_ref().unwrap();
                assert_eq!(pending.mode_chosen, Some(1));
                assert_eq!(pending.targets_chosen, picks);
                assert_eq!(
                    pending.hand_free_cast_v1,
                    Some(engine::HandFreeCastV1::Undecided)
                );
                act(game, Action::ChooseEffectOption(index));
            });
        }
        replay_paid(state, |game| {
            assert_eq!(game.priority_player, caster);
            assert_eq!(game.stack.len(), 1);
            assert!(game.engine.pending_cast.is_none());
            check_hand_spell(game, spell, method, &[color], picks);
            let card = game.objects.get(spell);
            assert_eq!(
                card.v4.spell_cast_origin.unwrap().route,
                mtg_kernel::state::SpellCastRouteV4::Hand
            );
            let seat = &game.players[caster.index()];
            assert_eq!(seat.mana_pool, if spent.0 == 0 { mana } else { [0; 6] });
            assert_eq!(seat.spells_cast_this_turn, 1);
            assert_eq!(cast_payment(game, spell), spent);
            let records = &game.eternal_v1.as_ref().unwrap().vintage.cast_mana;
            assert_eq!(records.len(), 1);
            assert_eq!(records[0].spell.zone_change_count, card.zone_change_count);
            let casts = game
                .engine
                .event_history
                .iter()
                .filter_map(|event| match event {
                    event::CommittedEvent::SpellCast { spell, controller }
                        if *controller == caster =>
                    {
                        Some((*spell, *controller))
                    }
                    _ => None,
                });
            assert!(casts.eq([(spell, caster)]));
            settled(game);
        });
    }

    fn resolve_hand_ice(
        state: &mut GameState,
        ice: ObjectId,
        island: ObjectId,
        choice: Option<u16>,
        spent: (u16, bool),
    ) {
        let caster = state.objects.get(ice).owner;
        let top = state.players[caster.index()].library[0];
        let menu = state
            .players
            .iter()
            .flat_map(|p| p.battlefield.iter().copied().map(Object))
            .collect();
        assert!(!state.objects.get(island).tapped);
        choose_second_target(state, ice, U, menu, Object(island));
        finish_hand_cast(state, ice, Omen, U, &[Object(island)], choice, spent);
        check_result(state, ice, &[U, R], &[]);
        assert!(state.objects.get(island).tapped);
        assert_eq!(state.players[caster.index()].hand, [top]);
        assert_eq!(state.players[caster.index()].graveyard, [ice]);
        assert_eq!(
            spell_events(state),
            [
                Tap { object: island },
                Draw {
                    player: caster,
                    object: Some(top),
                },
            ]
        );
    }

    #[test]
    fn omniscience_offers_both_halves_and_casts_either_without_mana() {
        for caster in [P0, P1] {
            let (mut state, spell, island) = protected_scene(caster, "Island");
            put(&mut state, caster, "Omniscience", Zone::Battlefield);
            assert_eq!(state.players[caster.index()].mana_pool, [0; 6]);
            check_offer(&mut state, spell, true);
            let mut fire = state.clone();
            choose_hand_form(&mut state, spell, 1);
            resolve_hand_ice(&mut state, spell, island, None, (0, false));

            choose_hand_form(&mut fire, spell, 0);
            let opponent = caster.opponent();
            let target = Player(opponent);
            resolve_offer(
                &mut fire,
                spell,
                Normal,
                R,
                &[Player(P0), Player(P1)],
                &[target; 2],
            );
            check_result(&fire, spell, &[U, R], &[(target, 2)]);
            assert_eq!(cast_payment(&fire, spell), (0, false));
            assert_eq!(fire.players[opponent.index()].life, 18);
            assert!(!fire.objects.get(island).tapped);
            assert!(fire.players[caster.index()].hand.is_empty());
        }
    }

    #[test]
    fn omniscience_offers_paid_and_free_ice_only_when_blue_is_available() {
        for caster in [P0, P1] {
            let (mut state, spell, island) = protected_scene(caster, "Island");
            put(&mut state, caster, "Omniscience", Zone::Battlefield);
            let mut red = state.clone();
            pool(&mut red, caster, &[R], 1);
            check_offer(&mut red, spell, true);
            choose_hand_form(&mut red, spell, 1);
            resolve_hand_ice(&mut red, spell, island, None, (0, false));

            pool(&mut state, caster, &[U], 1);
            check_offer(&mut state, spell, true);
            choose_hand_form(&mut state, spell, 1);
            let mut paid = state.clone();
            resolve_hand_ice(&mut paid, spell, island, Some(0), (2, true));
            resolve_hand_ice(&mut state, spell, island, Some(1), (0, false));
        }
    }

    #[test]
    fn ice_without_a_hand_waiver_requires_its_printed_cost() {
        for caster in [P0, P1] {
            let (mut state, spell, island) = protected_scene(caster, "Island");
            pool(&mut state, caster, &[U], 0);
            check_offer(&mut state, spell, false);
            pool(&mut state, caster, &[], 1);
            check_offer(&mut state, spell, true);
            resolve_hand_ice(&mut state, spell, island, None, (2, true));
        }
    }

    #[test]
    fn omniscience_ice_avoids_chill_but_still_pays_sphere_of_resistance() {
        for caster in [P0, P1] {
            let (mut state, spell, island) = protected_scene(caster, "Island");
            put(&mut state, caster, "Omniscience", Zone::Battlefield);
            let mut chilled = state.clone();
            put(&mut chilled, caster.opponent(), "Chill", Zone::Battlefield);
            // Fire alone would fail at priority. Ice is the only payable form.
            check_offer(&mut chilled, spell, true);
            resolve_hand_ice(&mut chilled, spell, island, None, (0, false));

            put(
                &mut state,
                caster.opponent(),
                "Sphere of Resistance",
                Zone::Battlefield,
            );
            check_offer(&mut state, spell, false);
            pool(&mut state, caster, &[], 1);
            check_offer(&mut state, spell, true);
            choose_hand_form(&mut state, spell, 1);
            resolve_hand_ice(&mut state, spell, island, None, (1, false));
        }
    }

    fn giant_on_opponents_turn(caster: PlayerId) -> (GameState, ObjectId) {
        let mut state = islands();
        state.active_player = caster.opponent();
        state.priority_player = caster;
        let giant = put(&mut state, caster, "Bonecrusher Giant", Zone::Hand);
        (state, giant)
    }

    /// Every creature on the battlefield, then both players.
    fn any_target_menu(state: &GameState) -> Vec<Target> {
        state
            .players
            .iter()
            .flat_map(|seat| seat.battlefield.iter().copied())
            .filter(|&object| engine::object_has_type(state, object, CardType::Creature))
            .map(Object)
            .chain([Player(P0), Player(P1)])
            .collect()
    }

    /// Stomp lists both players first, then every creature.
    fn stomp_menu(state: &GameState) -> Vec<Target> {
        let mut menu = any_target_menu(state);
        menu.rotate_right(2);
        menu
    }

    fn resolve_hand_stomp(state: &mut GameState, giant: ObjectId, choice: Option<u16>, paid: bool) {
        let opponent = state.objects.get(giant).owner.opponent();
        let target = Player(opponent);
        let menu = stomp_menu(state);
        choose_second_target(state, giant, R, menu, target);
        let spent = if paid { (2, true) } else { (0, false) };
        finish_hand_cast(state, giant, Omen, R, &[target], choice, spent);
        assert_eq!(state.players[opponent.index()].life, 18);
        assert_eq!(
            spell_events(state),
            [Damage {
                source: giant,
                target,
                amount: 2,
            }]
        );
        assert_eq!(state.exile, [giant]);
        assert_eq!(zone(state, giant), Zone::Exile);
        assert!(state.objects.get(giant).v4.on_adventure);
    }

    #[test]
    fn omniscience_offers_paid_and_free_stomp_when_the_giant_lacks_timing() {
        for caster in [P0, P1] {
            let (mut state, giant) = giant_on_opponents_turn(caster);
            check_hand_offer(&mut state, giant, &[R], false);
            put(&mut state, caster, "Omniscience", Zone::Battlefield);
            let mut empty = state.clone();
            check_hand_offer(&mut empty, giant, &[R], true);
            resolve_hand_stomp(&mut empty, giant, None, false);

            pool(&mut state, caster, &[R], 1);
            check_hand_offer(&mut state, giant, &[R], true);
            let mut paid = state.clone();
            resolve_hand_stomp(&mut paid, giant, Some(0), true);
            resolve_hand_stomp(&mut state, giant, Some(1), false);
        }
    }

    #[test]
    fn aluren_grants_the_giant_flash_and_free_casting_but_stomp_must_pay() {
        for caster in [P0, P1] {
            let (mut state, giant) = giant_on_opponents_turn(caster);
            put(&mut state, caster.opponent(), "Aluren", Zone::Battlefield);
            let mut empty = state.clone();
            check_hand_offer(&mut empty, giant, &[R], true);
            // Only the creature can be cast, with no mode or payment prompt.
            finish_hand_cast(&mut empty, giant, Normal, R, &[], None, (0, false));
            assert_eq!(zone(&empty, giant), Zone::Battlefield);
            assert!(spell_events(&empty).is_empty());

            pool(&mut state, caster, &[R], 1);
            check_hand_offer(&mut state, giant, &[R], true);
            choose_hand_form(&mut state, giant, 1);
            resolve_hand_stomp(&mut state, giant, None, true);
        }
    }

    #[test]
    fn omniscience_prices_the_flush_out_omen_separately_from_stormshriek_feral() {
        for caster in [P0, P1] {
            let mut state = islands();
            state.active_player = caster;
            state.priority_player = caster;
            put(&mut state, caster, "Omniscience", Zone::Battlefield);
            let feral = put(&mut state, caster, "Stormshriek Feral", Zone::Hand);
            pool(&mut state, caster, &[R], 1);
            check_hand_offer(&mut state, feral, &[R], true);
            choose_hand_form(&mut state, feral, 1);
            for (choice, spent) in [(0, (2, true)), (1, (0, false))] {
                let mut branch = state.clone();
                finish_hand_cast(&mut branch, feral, Omen, R, &[], Some(choice), spent);
                let seat = &branch.players[caster.index()];
                assert!(seat.hand.is_empty());
                assert!(seat.graveyard.is_empty());
                assert_eq!(zone(&branch, feral), Zone::Library);
                assert!(seat.library.contains(&feral));
            }
        }
    }

    /// Resolves a fully paid spell cast this turn. A free cast leaves the
    /// pool alone. A paid one spends all of it in these fixtures.
    fn resolve_paid_spell(
        state: &mut GameState,
        spell: ObjectId,
        method: CastMethodV4,
        spent: (u16, bool),
    ) {
        let caster = state.objects.get(spell).owner;
        let mana = state.players[caster.index()].mana_pool;
        replay_paid(state, |game| {
            assert_eq!(game.stack.len(), 1);
            assert_eq!(game.stack[0].source, spell);
            assert_eq!(game.stack[0].v4.cast_method, Some(method));
            assert_eq!(cast_payment(game, spell), spent);
            let left = game.players[caster.index()].mana_pool;
            assert_eq!(left, if spent.0 == 0 { mana } else { [0; 6] });
            settled(game);
        });
    }

    /// Each card that taxes spells with a chosen name, and the extra mana it
    /// charges its controller's opponent.
    const NAMERS: [(&str, u8); 2] = [("Disruptor Flute", 3), ("Anointed Peacekeeper", 2)];

    /// `player` casts `namer` in their main phase and chooses `named`.
    fn resolve_namer(state: &mut GameState, player: PlayerId, namer: &str, named: &str) {
        let source = put(state, player, namer, Zone::Hand);
        pool(state, player, &[], 2);
        if namer == "Anointed Peacekeeper" {
            pool(state, player, &[W], 0);
        }
        cast(state, source, &[]);
        let (group, index) = mtg_kernel::eternal_vintage_v1::nameable_definitions()
            .iter()
            .enumerate()
            .find_map(|(group, ids)| {
                ids.iter()
                    .position(|&id| CARD_DEFS[usize::from(id)].object_name == named)
                    .map(|index| (group, index))
            })
            .unwrap();
        // The name is chosen by its first letter, then within that letter.
        for option in [group, index] {
            let option = u16::try_from(option).unwrap();
            let Some(Decision::ChooseEffectOption {
                player: chooser,
                option_count,
                ..
            }) = settle(state)
            else {
                panic!("{namer} did not ask for a name");
            };
            assert_eq!(chooser, player);
            assert!(option < option_count);
            act(state, Action::ChooseEffectOption(option));
        }
        settled(state);
        assert_eq!(zone(state, source), Zone::Battlefield);
        assert_eq!(state.players[player.index()].mana_pool, [0; 6]);
    }

    /// The opponent named Bonecrusher Giant and passed priority in their own
    /// main phase, so the caster can cast Stomp but not the creature.
    fn named_giant_on_opponents_turn(caster: PlayerId, namer: &str) -> (GameState, ObjectId) {
        let (mut state, giant) = giant_on_opponents_turn(caster);
        let opponent = caster.opponent();
        state.priority_player = opponent;
        resolve_namer(&mut state, opponent, namer, "Bonecrusher Giant");
        pass_to(&mut state, caster);
        (state, giant)
    }

    /// The opponent chose `named` before the caster's main phase.
    fn named_on_casters_turn(caster: PlayerId, namer: &str, named: &str) -> GameState {
        let opponent = caster.opponent();
        let mut state = islands();
        state.active_player = opponent;
        state.priority_player = opponent;
        resolve_namer(&mut state, opponent, namer, named);
        state.active_player = caster;
        state.priority_player = caster;
        state
    }

    #[test]
    fn issue1484_stomp_costs_two_mana_when_the_giant_is_named() {
        for caster in [P0, P1] {
            for (namer, _) in NAMERS {
                let (mut state, giant) = named_giant_on_opponents_turn(caster, namer);
                pool(&mut state, caster, &[R], 0);
                check_hand_offer(&mut state, giant, &[R], false);
                pool(&mut state, caster, &[], 1);
                check_hand_offer(&mut state, giant, &[R], true);
                resolve_hand_stomp(&mut state, giant, None, true);
            }
        }
    }

    /// Casts Stomp at the opponent with {R} and four colorless mana.
    fn cast_stomp_with_surplus(state: &mut GameState, giant: ObjectId) {
        let caster = state.objects.get(giant).owner;
        pool(state, caster, &[R], 4);
        check_hand_offer(state, giant, &[R], true);
        let menu = stomp_menu(state);
        choose_second_target(state, giant, R, menu, Player(caster.opponent()));
    }

    #[test]
    fn issue1484_stomp_spends_only_two_of_five_mana_when_the_giant_is_named() {
        for caster in [P0, P1] {
            for (namer, _) in NAMERS {
                let (mut state, giant) = named_giant_on_opponents_turn(caster, namer);
                cast_stomp_with_surplus(&mut state, giant);
                let mut left = [0; 6];
                left[ManaColor::C.pool_index()] = 3;
                replay_paid(&mut state, |game| {
                    assert_eq!(game.players[caster.index()].mana_pool, left);
                    assert_eq!(cast_payment(game, giant), (2, true));
                    settled(game);
                });
                assert_eq!(state.players[caster.opponent().index()].life, 18);
                assert_eq!(state.exile, [giant]);
            }
        }
    }

    #[test]
    fn issue1484_the_named_giant_still_pays_the_tax_from_its_adventure() {
        for caster in [P0, P1] {
            for (namer, tax) in NAMERS {
                let (mut state, giant) = named_giant_on_opponents_turn(caster, namer);
                cast_stomp_with_surplus(&mut state, giant);
                replay_paid(&mut state, settled);
                assert!(state.objects.get(giant).v4.on_adventure);
                pass_until(&mut state, |s| {
                    s.active_player == caster && s.step == Step::Main1
                });
                assert_eq!(state.players[caster.index()].mana_pool, [0; 6]);
                pool(&mut state, caster, &[R], 1 + tax);
                assert!(!castable(&mut state, giant), "{namer}: one mana short");
                pool(&mut state, caster, &[], 1);
                cast(&mut state, giant, &[]);
                resolve_paid_spell(&mut state, giant, Normal, (3 + u16::from(tax), true));
                assert_eq!(zone(&state, giant), Zone::Battlefield);
            }
        }
    }

    #[test]
    fn issue1484_peacekeeper_never_taxes_its_own_controller() {
        for caster in [P0, P1] {
            // Flute taxes every player, including the one who chose the name.
            for (namer, tax) in [("Disruptor Flute", 3), ("Anointed Peacekeeper", 0)] {
                let mut state = islands();
                state.active_player = caster;
                state.priority_player = caster;
                resolve_namer(&mut state, caster, namer, "Bonecrusher Giant");
                let giant = put(&mut state, caster, "Bonecrusher Giant", Zone::Hand);
                let mut short = state.clone();
                pool(&mut short, caster, &[R], 1 + tax);
                check_hand_offer(&mut short, giant, &[R], true);
                // One mana short of the creature, only Stomp is left.
                assert!(matches!(next(&mut short), Decision::ChooseTargets { .. }));
                let pending = short.engine.pending_cast.as_ref().unwrap();
                assert_eq!(pending.mode_chosen, Some(1));

                pool(&mut state, caster, &[R], 2 + tax);
                check_hand_offer(&mut state, giant, &[R], true);
                choose_hand_form(&mut state, giant, 0);
                resolve_paid_spell(&mut state, giant, Normal, (3 + u16::from(tax), true));
                assert_eq!(zone(&state, giant), Zone::Battlefield);
            }
        }
    }

    #[test]
    fn issue1484_flush_out_costs_two_mana_when_stormshriek_feral_is_named() {
        for caster in [P0, P1] {
            for (namer, tax) in NAMERS {
                let mut state = named_on_casters_turn(caster, namer, "Stormshriek Feral");
                let feral = put(&mut state, caster, "Stormshriek Feral", Zone::Hand);
                let mut creature = state.clone();
                pool(&mut state, caster, &[R], 0);
                check_hand_offer(&mut state, feral, &[R], false);
                pool(&mut state, caster, &[], 1);
                check_hand_offer(&mut state, feral, &[R], true);
                finish_hand_cast(&mut state, feral, Omen, R, &[], None, (2, true));
                assert_eq!(zone(&state, feral), Zone::Library);

                // The named creature still pays the tax.
                pool(&mut creature, caster, &[R], 3 + tax);
                let mut short = creature.clone();
                cast(&mut short, feral, &[]);
                assert!(matches!(next(&mut short), Decision::CastSpellOrPass { .. }));
                assert_eq!(short.stack[0].v4.cast_method, Some(Omen));
                pool(&mut creature, caster, &[], 1);
                check_hand_offer(&mut creature, feral, &[R], true);
                choose_hand_form(&mut creature, feral, 0);
                resolve_paid_spell(&mut creature, feral, Normal, (5 + u16::from(tax), true));
                assert_eq!(zone(&creature, feral), Zone::Battlefield);
            }
        }
    }

    #[test]
    fn issue1484_a_full_split_name_still_taxes_both_halves() {
        for caster in [P0, P1] {
            for (namer, tax) in NAMERS {
                let mut state = named_on_casters_turn(caster, namer, "Fire // Ice");
                let opponent = caster.opponent();
                let island = put(&mut state, opponent, "Island", Zone::Battlefield);
                let spell = put(&mut state, caster, "Fire // Ice", Zone::Hand);
                let spent = (2 + u16::from(tax), true);

                let mut ice = state.clone();
                pool(&mut ice, caster, &[U], tax);
                check_offer(&mut ice, spell, false);
                pool(&mut ice, caster, &[], 1);
                check_offer(&mut ice, spell, true);
                resolve_hand_ice(&mut ice, spell, island, None, spent);

                pool(&mut state, caster, &[R], tax);
                check_offer(&mut state, spell, false);
                pool(&mut state, caster, &[], 1);
                check_offer(&mut state, spell, true);
                let menu = any_target_menu(&state);
                let target = Player(opponent);
                resolve_offer(&mut state, spell, Normal, R, &menu, &[target; 2]);
                check_result(&state, spell, &[U, R], &[(target, 2)]);
                assert_eq!(cast_payment(&state, spell), spent);
            }
        }
    }

    #[test]
    fn issue1484_overload_keeps_the_named_cards_tax() {
        for caster in [P0, P1] {
            for (namer, tax) in NAMERS {
                let mut state = named_on_casters_turn(caster, namer, "Vandalblast");
                let ring = put(&mut state, caster.opponent(), "Sol Ring", Zone::Battlefield);
                let blast = put(&mut state, caster, "Vandalblast", Zone::Hand);
                pool(&mut state, caster, &[R], 3 + tax);
                // One mana short of overload, only the targeted form is left.
                let mut short = state.clone();
                check_hand_offer(&mut short, blast, &[R], true);
                assert!(matches!(next(&mut short), Decision::ChooseTargets { .. }));
                let pending = short.engine.pending_cast.as_ref().unwrap();
                assert_eq!(pending.mode_chosen, Some(0));

                pool(&mut state, caster, &[], 1);
                check_hand_offer(&mut state, blast, &[R], true);
                choose_hand_form(&mut state, blast, 1);
                resolve_paid_spell(&mut state, blast, Omen, (5 + u16::from(tax), true));
                assert_eq!(zone(&state, ring), Zone::Graveyard);
                assert_eq!(zone(&state, blast), Zone::Graveyard);
            }
        }
    }

    #[test]
    fn issue1484_a_face_down_or_transformed_spell_lacks_the_named_front() {
        for caster in [P0, P1] {
            for (namer, _) in NAMERS {
                // A morph cast face down has no name. Lunarch Veteran cast
                // with disturb has the name of its back face.
                for (name, from, white, generic) in [
                    ("Exalted Angel", Zone::Hand, 0, 3),
                    ("Lunarch Veteran", Zone::Graveyard, 1, 1),
                ] {
                    let mut state = named_on_casters_turn(caster, namer, name);
                    let spell = put(&mut state, caster, name, from);
                    pool(&mut state, caster, &[W][..white], generic - 1);
                    assert!(!castable(&mut state, spell), "{namer}: {name} is short");
                    pool(&mut state, caster, &[], 1);
                    cast(&mut state, spell, &[]);
                    let spent = (white as u16 + u16::from(generic), white == 1);
                    resolve_paid_spell(&mut state, spell, CastMethodV4::Alternative, spent);
                    assert_eq!(zone(&state, spell), Zone::Battlefield);
                }
            }
        }
    }

    const WAIVERS: [&str; 2] = ["Omniscience", "Aluren"];

    /// The caster's main phase with `waiver` and Baleful Strix on their
    /// battlefield and `name`, a card with bestow, in hand.
    fn bestow_scene(caster: PlayerId, waiver: &str, name: &str) -> (GameState, ObjectId, ObjectId) {
        let mut state = islands();
        state.active_player = caster;
        state.priority_player = caster;
        put(&mut state, caster, waiver, Zone::Battlefield);
        let host = put(&mut state, caster, "Baleful Strix", Zone::Battlefield);
        let spell = put(&mut state, caster, name, Zone::Hand);
        (state, spell, host)
    }

    fn choose_bestow(state: &mut GameState, spell: ObjectId, color: ManaColor, host: ObjectId) {
        choose_hand_form(state, spell, 1);
        choose_second_target(state, spell, color, vec![Object(host)], Object(host));
    }

    fn answer_option(state: &mut GameState, spell: ObjectId, option_count: u16, option: u16) {
        let decision = next(state);
        assert_eq!(
            decision,
            Decision::ChooseEffectOption {
                player: state.objects.get(spell).owner,
                source: spell,
                option_count,
            }
        );
        replay_decision(state, decision, |game| {
            act(game, Action::ChooseEffectOption(option));
        });
    }

    fn check_attached(state: &GameState, aura: ObjectId, host: ObjectId, size: (i32, i32)) {
        assert_eq!(zone(state, aura), Zone::Battlefield);
        let card = state.objects.get(aura);
        assert_eq!(card.v4.attached_to.unwrap().object, host);
        assert!(!engine::object_has_type(state, aura, CardType::Creature));
        assert_eq!(power_toughness(state, host), size);
        assert!(state.players[card.owner.index()].hand.is_empty());
    }

    #[test]
    fn issue1485_nantuko_bestow_is_paid_once_without_a_waiver_prompt() {
        for caster in [P0, P1] {
            for waiver in WAIVERS {
                let (mut state, nantuko, strix) =
                    bestow_scene(caster, waiver, "Springheart Nantuko");
                pool(&mut state, caster, &[G], 1);
                check_hand_offer(&mut state, nantuko, &[G], true);
                choose_bestow(&mut state, nantuko, G, strix);
                let host = [Object(strix)];
                finish_hand_cast(&mut state, nantuko, Bestow, G, &host, None, (2, true));
                check_attached(&state, nantuko, strix, (2, 2));
            }
        }
    }

    #[test]
    fn issue1485_nantuko_the_creature_keeps_its_paid_and_free_choices() {
        for caster in [P0, P1] {
            for waiver in WAIVERS {
                let (mut state, nantuko, _) = bestow_scene(caster, waiver, "Springheart Nantuko");
                // Without {1}{G}, only the free creature is left.
                for green in [0, 1] {
                    let mut short = state.clone();
                    pool(&mut short, caster, &[G][..green], 0);
                    check_hand_offer(&mut short, nantuko, &[G], true);
                    finish_hand_cast(&mut short, nantuko, Normal, G, &[], None, (0, false));
                    assert_eq!(zone(&short, nantuko), Zone::Battlefield);
                }

                pool(&mut state, caster, &[G], 1);
                check_hand_offer(&mut state, nantuko, &[G], true);
                choose_hand_form(&mut state, nantuko, 0);
                for (option, spent) in [(0, (2, true)), (1, (0, false))] {
                    let mut branch = state.clone();
                    answer_option(&mut branch, nantuko, 2, option);
                    resolve_paid_spell(&mut branch, nantuko, Normal, spent);
                    assert_eq!(zone(&branch, nantuko), Zone::Battlefield);
                    assert!(branch.objects.get(nantuko).v4.attached_to.is_none());
                    assert_eq!(power_toughness(&branch, nantuko), (1, 1));
                }
            }
        }
    }

    #[test]
    fn issue1485_phoenix_bestow_needs_only_its_own_mana_and_evidence() {
        for caster in [P0, P1] {
            for waiver in WAIVERS {
                let (mut state, phoenix, strix) =
                    bestow_scene(caster, waiver, "Detective's Phoenix");
                let drifter = put(&mut state, caster, "Mulldrifter", Zone::Graveyard);
                let bolt = put(&mut state, caster, "Lightning Bolt", Zone::Graveyard);
                // {R} pays for bestow but not for the {2}{R} creature.
                pool(&mut state, caster, &[R], 0);
                check_hand_offer(&mut state, phoenix, &[R], true);
                choose_bestow(&mut state, phoenix, R, strix);
                // Collecting evidence comes next, not a waiver prompt.
                let evidence = next(&mut state);
                assert_eq!(
                    evidence,
                    Decision::ChooseEffectTargets {
                        player: caster,
                        source: phoenix,
                        selected_count: 0,
                        min_targets: 1,
                        max_targets: 2,
                        legal_targets: vec![Object(drifter), Object(bolt)],
                        can_finish: false,
                    }
                );
                replay_decision(&mut state, evidence, finish_cast);
                resolve_paid_spell(&mut state, phoenix, Bestow, (1, true));
                assert_eq!(zone(&state, drifter), Zone::Exile);
                assert_eq!(zone(&state, bolt), Zone::Exile);
                check_attached(&state, phoenix, strix, (3, 3));
            }
        }
    }

    #[test]
    fn issue1485_hydra_bestow_chooses_a_real_x_and_the_free_creature_has_zero() {
        for caster in [P0, P1] {
            for waiver in WAIVERS {
                let (mut state, hydra, strix) = bestow_scene(caster, waiver, "Nyxborn Hydra");
                pool(&mut state, caster, &[G, G], 2);
                check_hand_offer(&mut state, hydra, &[G], true);
                let mut creature = state.clone();

                // Bestow {X}{G}{G}: four mana allows X up to 2.
                choose_bestow(&mut state, hydra, G, strix);
                answer_option(&mut state, hydra, 3, 2);
                resolve_paid_spell(&mut state, hydra, Bestow, (4, true));
                assert_eq!(state.objects.get(hydra).counters.plus1_plus1, 2);
                check_attached(&state, hydra, strix, (3, 3));

                // The {X}{G} creature: X up to 3 when paid, 0 when free.
                choose_hand_form(&mut creature, hydra, 0);
                let mut free = creature.clone();
                answer_option(&mut creature, hydra, 2, 0);
                answer_option(&mut creature, hydra, 4, 3);
                resolve_paid_spell(&mut creature, hydra, Normal, (4, true));
                assert_eq!(creature.objects.get(hydra).counters.plus1_plus1, 3);
                answer_option(&mut free, hydra, 2, 1);
                resolve_paid_spell(&mut free, hydra, Normal, (0, false));
                assert_eq!(zone(&free, hydra), Zone::Battlefield);
                assert_eq!(free.objects.get(hydra).counters.plus1_plus1, 0);
            }
        }
    }

    #[test]
    fn issue1485_a_cast_saved_at_the_old_waiver_prompt_continues_as_paid_bestow() {
        for caster in [P0, P1] {
            for waiver in WAIVERS {
                let (mut state, nantuko, strix) =
                    bestow_scene(caster, waiver, "Springheart Nantuko");
                pool(&mut state, caster, &[G], 1);
                act(&mut state, Action::CastSpell(nantuko));
                choose_bestow(&mut state, nantuko, G, strix);
                // Earlier rules stopped here to offer the waiver.
                let pending = state.engine.pending_cast.as_ref().unwrap();
                let undecided = Some(engine::HandFreeCastV1::Undecided);
                assert_eq!(pending.hand_free_cast_v1, undecided);
                let saved = serde_json::to_vec(&state).unwrap();
                let load = || -> GameState { serde_json::from_slice(&saved).unwrap() };

                // Neither answer to that prompt is accepted, before or after
                // the loaded game moves on, and neither halts the game.
                for option in [0, 1] {
                    let answer = Action::ChooseEffectOption(option);
                    let mut game = load();
                    assert!(engine::step(&mut game, answer.clone()).is_err());
                    assert!(game.engine.halted.is_none());
                    let mut game = load();
                    assert!(matches!(next(&mut game), Decision::CastSpellOrPass { .. }));
                    assert!(engine::step(&mut game, answer).is_err());
                    assert!(game.engine.halted.is_none());
                }

                // A save that already waived the bestow cost is still refused.
                let mut waived = load();
                let pending = waived.engine.pending_cast.as_mut().unwrap();
                pending.hand_free_cast_v1 = Some(engine::HandFreeCastV1::WithoutManaCost);
                assert!(matches!(
                    engine::advance_until_decision(&mut waived),
                    Decision::Halted { .. }
                ));

                let host = [Object(strix)];
                finish_hand_cast(&mut load(), nantuko, Bestow, G, &host, None, (2, true));
            }
        }
    }

    #[test]
    fn issue1485_hydra_saved_at_the_old_waiver_prompt_chooses_x_after_advancing() {
        for caster in [P0, P1] {
            let (mut state, hydra, strix) = bestow_scene(caster, "Omniscience", "Nyxborn Hydra");
            pool(&mut state, caster, &[G, G], 1);
            act(&mut state, Action::CastSpell(hydra));
            choose_bestow(&mut state, hydra, G, strix);
            // Earlier rules stopped here to offer the waiver.
            let pending = state.engine.pending_cast.as_ref().unwrap();
            let undecided = Some(engine::HandFreeCastV1::Undecided);
            assert_eq!(pending.hand_free_cast_v1, undecided);
            let saved = serde_json::to_vec(&state).unwrap();
            let load = || -> GameState { serde_json::from_slice(&saved).unwrap() };

            for x in [0, 1] {
                // As an answer to the old prompt, the number is refused.
                let mut game = load();
                assert!(engine::step(&mut game, Action::ChooseEffectOption(x)).is_err());
                assert!(game.engine.halted.is_none());

                // Once that same game advances, the number chooses X.
                answer_option(&mut game, hydra, 2, x);
                let mut left = [0; 6];
                left[ManaColor::C.pool_index()] = 1 - x;
                replay_paid(&mut game, |game| {
                    assert_eq!(game.stack.len(), 1);
                    assert_eq!(game.stack[0].v4.cast_method, Some(Bestow));
                    assert_eq!(cast_payment(game, hydra), (2 + x, true));
                    let pool = game.players[caster.index()].mana_pool;
                    assert_eq!(pool.map(u16::from), left);
                    settled(game);
                });
                let x = i32::from(x);
                assert_eq!(game.objects.get(hydra).counters.plus1_plus1, x);
                check_attached(&game, hydra, strix, (1 + x, 1 + x));
            }
        }
    }

    #[test]
    fn issue1485_hydra_bestow_can_need_the_x_that_herald_discounts() {
        // Bestow {X}{G}{G} costs {1} more with Sphere of Resistance. Under
        // Mycosynth Lattice, X = 6 makes the Hydra a colorless spell of mana
        // value 7, which each It That Heralds the End makes {1} cheaper.
        let scene = |caster: PlayerId, waiver: &str, heralds: i32, colorless: u8| {
            let (mut state, hydra, strix) = bestow_scene(caster, waiver, "Nyxborn Hydra");
            put(&mut state, caster, "Mycosynth Lattice", Zone::Battlefield);
            put(
                &mut state,
                caster.opponent(),
                "Sphere of Resistance",
                Zone::Battlefield,
            );
            let mut hosts = vec![Object(strix)];
            for _ in 0..heralds {
                let herald = "It That Heralds the End";
                hosts.push(Object(put(&mut state, caster, herald, Zone::Battlefield)));
            }
            pool(&mut state, caster, &[G, G], colorless);
            check_hand_offer(&mut state, hydra, &[], true);
            (state, hydra, strix, hosts)
        };
        for caster in [P0, P1] {
            for waiver in WAIVERS {
                // Seven Heralds and {G}{G} pay for X = 6 alone. Five Heralds
                // and three mana pay for X = 0 alone.
                for (heralds, colorless, x) in [(7, 0, 6u16), (5, 1, 0)] {
                    let (mut state, hydra, strix, hosts) =
                        scene(caster, waiver, heralds, colorless);
                    choose_hand_form(&mut state, hydra, 1);
                    let target = next(&mut state);
                    assert_eq!(
                        target,
                        Decision::ChooseTargets {
                            player: caster,
                            spell: hydra,
                            remaining: 1,
                            legal_targets: hosts,
                            can_finish: false,
                        }
                    );
                    let finish = |game: &mut GameState| {
                        // The only payable X needs no choice.
                        assert!(matches!(next(game), Decision::CastSpellOrPass { .. }));
                        assert_eq!(game.stack.len(), 1);
                        assert_eq!(game.stack[0].v4.x_value, x);
                        let spent = (2 + u16::from(colorless), true);
                        resolve_paid_spell(game, hydra, Bestow, spent);
                        let x = i32::from(x);
                        assert_eq!(game.objects.get(hydra).counters.plus1_plus1, x);
                        // The Heralds also boost the colorless host.
                        let size = 1 + heralds + x;
                        check_attached(game, hydra, strix, (size, size));
                    };
                    // Finish live and from a save at the target choice.
                    let mut played = state.clone();
                    replay_decision(&mut played, target, |game| {
                        act(game, Action::ChooseTarget(Object(strix)));
                        finish(game);
                    });

                    // Finish from a save at the old waiver prompt.
                    act(&mut state, Action::ChooseTarget(Object(strix)));
                    let pending = state.engine.pending_cast.as_ref().unwrap();
                    let undecided = Some(engine::HandFreeCastV1::Undecided);
                    assert_eq!(pending.hand_free_cast_v1, undecided);
                    let saved = serde_json::to_vec(&state).unwrap();
                    let load = || -> GameState { serde_json::from_slice(&saved).unwrap() };
                    for option in [0, 1] {
                        let mut game = load();
                        let answer = Action::ChooseEffectOption(option);
                        assert!(engine::step(&mut game, answer).is_err());
                        assert!(game.engine.halted.is_none());
                    }
                    finish(&mut load());

                    // With one {G} less in that save, no X can be paid and
                    // the card returns to hand.
                    let mut short = load();
                    let mana = &mut short.players[caster.index()].mana_pool;
                    mana[G.pool_index()] -= 1;
                    let mana = *mana;
                    assert!(matches!(next(&mut short), Decision::CastSpellOrPass { .. }));
                    assert!(short.engine.pending_cast.is_none());
                    assert!(short.stack.is_empty());
                    assert_eq!(zone(&short, hydra), Zone::Hand);
                    let seat = &short.players[caster.index()];
                    assert_eq!(seat.mana_pool, mana);
                    assert_eq!(seat.spells_cast_this_turn, 0);
                }

                // With six Heralds, X = 0 and X = 6 both cost three. {G}{G}
                // pays for neither, so only the creature is offered.
                let (mut state, hydra, _, _) = scene(caster, waiver, 6, 0);
                let decision = next(&mut state);
                assert_eq!(
                    decision,
                    Decision::ChooseEffectOption {
                        player: caster,
                        source: hydra,
                        option_count: 2,
                    }
                );
                replay_decision(&mut state, decision, |game| {
                    let pending = game.engine.pending_cast.as_ref().unwrap();
                    assert_eq!(pending.mode_chosen, Some(0));
                });
            }
        }
    }

    const MAD_MAGE: u16 = 3;

    fn mad_wizards_lair(caster: PlayerId, creature: &str) -> (GameState, ObjectId, ObjectId) {
        use mtg_kernel::state::{SpellCastOriginV4, SpellCastRouteV4};

        let mut library = ["Island"; 7];
        library[2] = "Fire // Ice";
        let mut state = game(&library);
        state.active_player = caster;
        state.priority_player = caster;
        let cards = state.players[caster.index()].library.clone();
        let spell = cards[2];
        let acererak = put(&mut state, caster, "Acererak the Archlich", Zone::Hand);
        for player in [P0, P1] {
            put(
                &mut state,
                player,
                "Solitary Confinement",
                Zone::Battlefield,
            );
        }
        let target = put(&mut state, caster.opponent(), creature, Zone::Battlefield);
        let cast_acererak = |game: &mut GameState| {
            pool(game, caster, &[ManaColor::B], 2);
            let decision = next(game);
            replay_decision(game, decision, |branch| {
                cast(branch, acererak, &[]);
                assert!(matches!(next(branch), Decision::CastSpellOrPass { .. }));
                assert_eq!(cast_payment(branch, acererak), (3, true));
            });
        };

        // Goblin Bazaar makes a Treasure. Runestone Caverns exiles the first
        // two Islands and avoids creating any other creatures. Keep every scry.
        for mut option in [Some(1), None, Some(0), None, Some(0), None] {
            cast_acererak(&mut state);
            while let Some(decision) = settle(&mut state) {
                let action = match &decision {
                    Decision::ChooseEffectOption { .. } => {
                        Action::ChooseEffectOption(option.take().unwrap())
                    }
                    Decision::ChooseEffectTargets { legal_targets, .. } => {
                        Action::ChooseEffectTarget(legal_targets[0])
                    }
                    other => panic!("unexpected room choice: {other:?}"),
                };
                replay_decision(&mut state, decision, |game| act(game, action.clone()));
            }
            assert!(option.is_none());
            assert_eq!(zone(&state, acererak), Zone::Hand);
            assert_eq!(state.players[caster.index()].mana_pool, [0; 6]);
        }
        assert_eq!(state.exile, cards[..2]);
        assert_eq!(controls(&state, caster, "Treasure Token").len(), 1);
        cast_acererak(&mut state);
        let choice = settle(&mut state).expect("Mad Wizard's Lair");
        let seat = &state.players[caster.index()];
        assert_eq!(seat.dungeon.dungeon_id, Some(MAD_MAGE));
        assert_eq!(seat.dungeon.room_id, Some(9));
        assert!(seat.dungeon.completed_dungeons.is_empty());
        assert_eq!(seat.mana_pool, [0; 6]);
        assert_eq!(seat.hand, [acererak, spell, cards[3], cards[4]]);
        assert_eq!(seat.library, cards[5..]);
        assert_eq!(
            spell_events(&state),
            [spell, cards[3], cards[4]].map(|card| Draw {
                player: caster,
                object: Some(card),
            })
        );
        assert_eq!(
            choice,
            Decision::ChooseEffectTargets {
                player: caster,
                source: acererak,
                selected_count: 0,
                min_targets: 0,
                max_targets: 1,
                legal_targets: vec![Object(spell)],
                can_finish: true,
            }
        );
        let generation = state.objects.get(spell).zone_change_count;
        replay_decision(&mut state, choice, |game| {
            assert_eq!(object_color_mask(game, spell), mana_colors_mask(&[U, R]));
            act(game, Action::ChooseEffectTarget(Object(spell)));
        });
        assert!(matches!(
            next(&mut state),
            Decision::ChooseSpellMode { .. } | Decision::ChooseTargets { .. }
        ));
        let pending = state.engine.pending_cast.as_ref().unwrap();
        assert_eq!(pending.spell, spell);
        assert_eq!(pending.hand_free_cast_v1, None);
        assert_eq!(
            pending.source_contract.spell_cast_origin,
            Some(SpellCastOriginV4 {
                origin_zone: Zone::Hand,
                origin_zone_change_count: generation,
                route: SpellCastRouteV4::ResolvingEffectV1 {
                    holder: caster,
                    maximum_mana_value: None,
                },
                finalized_method: None,
            })
        );
        (state, spell, target)
    }

    fn check_lair_result(state: &GameState, spell: ObjectId) {
        let caster = state.objects.get(spell).owner;
        let seat = &state.players[caster.index()];
        assert!(state.stack.is_empty());
        assert!(state.engine.pending_cast.is_none());
        assert_eq!(seat.dungeon.completed_dungeons, [MAD_MAGE]);
        assert_eq!(
            (seat.dungeon.dungeon_id, seat.dungeon.room_id),
            (None, None)
        );
        assert_eq!(seat.mana_pool, [0; 6]);
        assert_eq!(cast_payment(state, spell), (0, false));
        assert_eq!(seat.life, 21); // Yawning Portal
        assert_eq!(state.players[caster.opponent().index()].life, 20);
        assert_eq!(seat.graveyard, [spell]);
        assert_eq!(object_color_mask(state, spell), mana_colors_mask(&[U, R]));
        assert_eq!(controls(state, caster, "Treasure Token").len(), 1);
        let casts = state
            .engine
            .event_history
            .iter()
            .filter_map(|event| match event {
                event::CommittedEvent::SpellCast {
                    spell: id,
                    controller,
                } if *id == spell => Some(*controller),
                _ => None,
            });
        assert!(casts.eq([caster]));
    }

    #[test]
    fn mad_wizards_lair_forces_ice_when_guardian_is_the_only_creature() {
        for caster in [P0, P1] {
            let (mut state, ice, guardian) = mad_wizards_lair(caster, "Guardian of the Guildpact");
            let [first, second] = [P0, P1].map(|p| controls(&state, p, "Solitary Confinement")[0]);
            let treasure = controls(&state, caster, "Treasure Token")[0];
            let menu = if caster == P0 {
                [Object(first), Object(treasure), Object(second)]
            } else {
                [Object(first), Object(second), Object(treasure)]
            };
            let top = state.players[caster.index()].library[0];
            assert_eq!(
                state.engine.pending_cast.as_ref().unwrap().mode_chosen,
                Some(1)
            );
            resolve_offer(&mut state, ice, Omen, U, &menu, &[Object(treasure)]);
            check_lair_result(&state, ice);
            assert_eq!(zone(&state, guardian), Zone::Battlefield);
            assert!(!state.objects.get(guardian).tapped);
            assert!(state.objects.get(treasure).tapped);
            assert_eq!(zone(&state, top), Zone::Hand);
            assert_eq!(
                &spell_events(&state)[3..],
                [
                    Tap { object: treasure },
                    Draw {
                        player: caster,
                        object: Some(top),
                    },
                ]
            );
        }
    }

    #[test]
    fn mad_wizards_lair_offers_both_halves_and_fire_kills_piledriver() {
        for caster in [P0, P1] {
            let (mut state, fire, piledriver) = mad_wizards_lair(caster, "Goblin Piledriver");
            let choice = next(&mut state);
            assert_eq!(
                choice,
                Decision::ChooseSpellMode {
                    player: caster,
                    spell: fire,
                    mode_count: 2,
                    legal_modes: vec![0, 1],
                }
            );
            replay_decision(&mut state, choice, |game| {
                assert_eq!(game.engine.pending_cast.as_ref().unwrap().mode_chosen, None);
                assert_eq!(object_color_mask(game, fire), mana_colors_mask(&[U, R]));
                act(game, Action::ChooseSpellMode(0));
            });
            let goblin = Object(piledriver);
            resolve_offer(&mut state, fire, Normal, R, &[goblin], &[goblin; 2]);
            check_lair_result(&state, fire);
            assert_eq!(zone(&state, piledriver), Zone::Graveyard);
            assert_eq!(
                &spell_events(&state)[3..],
                [Damage {
                    source: fire,
                    target: goblin,
                    amount: 2,
                }]
            );
        }
    }

    fn cast_red_painter(state: &mut GameState, caster: PlayerId) -> ObjectId {
        let painter = put(state, caster, "Painter's Servant", Zone::Hand);
        pool(state, caster, &[], 2);
        cast(state, painter, &[]);
        assert!(matches!(
            settle(state),
            Some(Decision::ChooseEffectOption { player, option_count: 5, .. }) if player == caster
        ));
        act(state, Action::ChooseEffectOption(R.pool_index() as u16));
        settled(state);
        assert_eq!(state.objects.get(painter).v4.chosen_color, Some(R));
        assert_eq!(object_color_mask(state, painter), mana_colors_mask(&[R]));
        painter
    }

    #[test]
    fn painter_adding_red_excludes_ice_at_priority_and_at_form_choice() {
        for caster in [P0, P1] {
            let (mut state, spell, piledriver) = scene(caster);
            let acolyte = put_acolyte(&mut state, caster);
            let painter = cast_red_painter(&mut state, caster);

            // Painter itself would still be a legal target. Grant it protection too.
            let opponent = caster.opponent();
            pass_to(&mut state, opponent);
            pool(&mut state, opponent, &[W], 0);
            act(&mut state, Action::ActivateAbility(acolyte, 0));
            choose_target(&mut state, Object(painter));
            settled(&mut state);
            assert_eq!(state.players[opponent.index()].mana_pool, [0; 6]);
            let mut ice_only = state.clone();
            pool(&mut ice_only, caster, &[U], 1);
            check_offer(&mut ice_only, spell, false);

            // With mana for either half, Fire must be selected automatically.
            pool(&mut state, caster, &[U, R], 0);
            check_offer(&mut state, spell, true);
            let menu = [Object(piledriver), Player(P0), Player(P1)];
            resolve_piledriver_offer(&mut state, spell, piledriver, &menu);
        }
    }

    #[test]
    fn ice_can_target_guardian_while_painter_adds_red_and_rechecks_if_it_leaves() {
        for caster in [P0, P1] {
            let (mut state, ice, guardian) = protected_scene(caster, "Guardian of the Guildpact");
            let painter = cast_red_painter(&mut state, caster);
            let remove = put(&mut state, caster.opponent(), "Disenchant", Zone::Hand);
            let mut menu = [Object(painter), Object(guardian)];
            if caster == P1 {
                menu.swap(0, 1);
            }
            pool(&mut state, caster, &[U], 1);
            check_offer(&mut state, ice, true);
            let decision = next(&mut state);
            replay_decision(&mut state, decision, |game| {
                target_and_pay(game, ice, Omen, &[U, R], &menu, &[Object(guardian)]);
                assert!(!engine::object_is_monocolored(game, ice));
                assert!(engine::has_effective_keyword(
                    game,
                    guardian,
                    Keywords::PROTECTION_FROM_MONOCOLORED
                ));
            });

            let top = state.players[caster.index()].library[0];
            let mut kept = state.clone();
            replay_paid(&mut kept, settled);
            check_result(&kept, ice, &[U, R], &[]);
            assert!(kept.objects.get(guardian).tapped);
            assert_eq!(kept.players[caster.index()].hand, [top]);
            assert_eq!(
                spell_events(&kept),
                [
                    Tap { object: guardian },
                    Draw {
                        player: caster,
                        object: Some(top),
                    },
                ]
            );

            respond(
                &mut state,
                remove,
                W,
                &[W, R],
                &[Object(painter)],
                painter,
                |game| {
                    assert_eq!(zone(game, painter), Zone::Graveyard);
                    assert_eq!(object_color_mask(game, ice), mana_colors_mask(&[U]));
                    assert!(engine::object_is_monocolored(game, ice));
                },
            );
            check_result(&state, ice, &[U, R], &[]);
            assert!(!state.objects.get(guardian).tapped);
            assert!(spell_events(&state).is_empty());
            assert!(state.players[caster.index()].hand.is_empty());
            assert_eq!(state.players[caster.index()].library[0], top);
        }
    }

    #[test]
    fn physical_ice_taps_crimson_acolyte_without_a_copy() {
        for caster in [P0, P1] {
            let (mut state, ice, piledriver) = scene(caster);
            let acolyte = put_acolyte(&mut state, caster);
            // Give the cast offer an unprotected permanent before Ice is selected.
            let island = put(&mut state, caster.opponent(), "Island", Zone::Battlefield);
            let menu = [Object(acolyte), Object(island)];
            let top = state.players[caster.index()].library[0];
            announce(&mut state, ice, U);
            target_and_pay(&mut state, ice, Omen, &[U], &menu, &[Object(acolyte)]);
            replay_paid(&mut state, settled);
            check_result(&state, ice, &[U, R], &[]);
            assert!(!state.objects.get(piledriver).tapped);
            assert!(!state.objects.get(island).tapped);
            assert!(state.objects.get(acolyte).tapped);
            assert_eq!(state.players[caster.index()].hand, [top]);
            assert_eq!(
                spell_events(&state),
                [
                    Tap { object: acolyte },
                    Draw {
                        player: caster,
                        object: Some(top),
                    },
                ]
            );
        }
    }

    #[test]
    fn ice_draws_without_tapping_city_of_brass_again() {
        for caster in [P0, P1] {
            let (mut state, ice, _) = scene(caster);
            let city = put(&mut state, caster, "City of Brass", Zone::Battlefield);
            let top = state.players[caster.index()].library[0];
            act(&mut state, Action::ActivateManaAbilityChoice(city, U));
            settled(&mut state);
            assert!(state.objects.get(city).tapped);
            assert_eq!(state.players[caster.index()].life, 19);
            assert_eq!(state.players[caster.index()].mana_pool[U.pool_index()], 1);

            pool(&mut state, caster, &[], 1);
            assert_eq!(priority(&mut state).0, [ice]);
            act(&mut state, Action::CastSpell(ice));
            let target = [Object(city)];
            target_and_pay(&mut state, ice, Omen, &[U], &target, &target);
            replay_paid(&mut state, settled);
            assert_eq!(
                spell_events(&state),
                [
                    Tap { object: city },
                    Damage {
                        source: city,
                        target: Player(caster),
                        amount: 1,
                    },
                    Draw {
                        player: caster,
                        object: Some(top),
                    },
                ]
            );
            assert_eq!(state.players[caster.index()].life, 19);
            assert_eq!(state.players[caster.index()].hand, [top]);
            assert!(state.objects.get(city).tapped);
            assert_eq!(zone(&state, ice), Zone::Graveyard);
        }
    }

    fn copy_blue_ice(state: &mut GameState, ice: ObjectId, chandra: ObjectId) -> ObjectId {
        let caster = state.objects.get(ice).owner;
        let acolyte = put_acolyte(state, caster);
        // Piledriver's protection from blue excludes it from both menus.
        let mut menu = [Object(chandra), Object(acolyte)];
        if caster == P1 {
            menu.reverse();
        }
        announce(state, ice, U);
        keep_targets(state, ice, chandra, Omen, &[U], &menu, &[Object(acolyte)]);
        acolyte
    }

    fn resolve_ice_copy(state: &mut GameState, acolyte: ObjectId) {
        let item = state.stack.last().unwrap().clone();
        let (created, ceased) = copy_markers(state, &item);
        let player = item.controller;
        let library = state.players[player.index()].library.clone();
        assert_eq!(
            object_color_mask(state, item.source),
            mana_colors_mask(&[U])
        );
        assert!(!state.objects.get(acolyte).tapped);
        assert_eq!(state.players[player.index()].draws_this_turn, 0);
        let remaining = state.stack.len() - 1;
        pass_until(state, |game| game.stack.len() == remaining);
        assert_eq!(
            spell_events(state),
            [
                created,
                Tap { object: acolyte },
                Draw {
                    player,
                    object: Some(library[0]),
                },
                ceased,
            ]
        );
        assert!(state.objects.get(acolyte).tapped);
        assert_eq!(zone(state, acolyte), Zone::Battlefield);
        let seat = &state.players[player.index()];
        assert_eq!(seat.draws_this_turn, 1);
        assert_eq!(seat.hand, [library[0]]);
        assert_eq!(seat.library, &library[1..]);
        check_ceased(state, item.source);
    }

    fn draw_with_original_ice(state: &mut GameState, player: PlayerId, top: ObjectId) {
        // The caller has checked the exact sequence through the copy's departure.
        let mut expected = spell_events(state);
        expected.push(Draw {
            player,
            object: Some(top),
        });
        settled(state);
        assert_eq!(spell_events(state), expected);
    }

    #[test]
    fn chandras_ice_copy_taps_crimson_acolyte_and_draws_before_the_original() {
        for caster in [P0, P1] {
            let (mut state, ice, piledriver, chandra) = chandra_scene(caster);
            let acolyte = copy_blue_ice(&mut state, ice, chandra);
            let original = state.stack[0].clone();
            let library = state.players[caster.index()].library.clone();
            replay_paid(&mut state, |game| {
                resolve_ice_copy(game, acolyte);
                assert_eq!(game.stack[0], original);
                assert_eq!(object_color_mask(game, ice), mana_colors_mask(&[U]));
                draw_with_original_ice(game, caster, library[1]);
                check_result(game, ice, &[U, R], &[]);
                let seat = &game.players[caster.index()];
                assert_eq!(seat.draws_this_turn, 2);
                assert_eq!(seat.hand, &library[..2]);
                assert_eq!(seat.library, &library[2..]);
                assert_eq!(seat.graveyard, [ice]);
                assert!(game.objects.get(acolyte).tapped);
                assert!(!game.objects.get(piledriver).tapped);
            });
        }
    }

    #[test]
    fn chandras_ice_copy_taps_and_draws_after_negate_counters_the_original() {
        for caster in [P0, P1] {
            let (mut state, ice, _, chandra) = chandra_scene(caster);
            let negate = put(&mut state, caster.opponent(), "Negate", Zone::Hand);
            let acolyte = copy_blue_ice(&mut state, ice, chandra);
            let menu = [Object(ice), Object(state.stack[1].source)];
            respond(&mut state, negate, U, &[U], &menu, ice, |game| {
                assert_eq!(game.players[caster.index()].graveyard, [ice]);
                assert_eq!(game.players[caster.opponent().index()].graveyard, [negate]);
                assert_eq!(object_color_mask(game, ice), mana_colors_mask(&[U, R]));
                resolve_ice_copy(game, acolyte);
                check_result(game, ice, &[U, R], &[]);
            });
        }
    }

    #[test]
    fn chandras_ice_copy_taps_before_its_draw_is_dredged() {
        for caster in [P0, P1] {
            let (mut state, ice, _, chandra) = chandra_scene(caster);
            let thug = put(&mut state, caster, "Golgari Thug", Zone::Graveyard);
            let acolyte = copy_blue_ice(&mut state, ice, chandra);
            let spells = state.stack.clone();
            let copy = spells[1].source;
            let library = state.players[caster.index()].library.clone();
            replay_paid(&mut state, |game| {
                let (created, ceased) = copy_markers(game, &spells[1]);
                let prompt = settle(game).expect("the copy offers dredge");
                assert_eq!(
                    prompt,
                    Decision::ChooseEffectTargets {
                        player: caster,
                        source: copy,
                        selected_count: 0,
                        min_targets: 0,
                        max_targets: 1,
                        legal_targets: vec![Object(thug)],
                        can_finish: true,
                    }
                );
                assert_eq!(game.stack, spells);
                assert_eq!(
                    spell_events(game),
                    [created.clone(), Tap { object: acolyte }]
                );
                assert!(game.objects.get(acolyte).tapped);
                assert_eq!(game.players[caster.index()].library, library);
                assert_eq!(object_color_mask(game, copy), mana_colors_mask(&[U]));
                assert_eq!(
                    game.objects.get(copy).v4.effective_color_mask,
                    mana_colors_mask(&[U, R])
                );
                replay_decision(game, prompt, |branch| {
                    act(branch, Action::ChooseEffectTarget(Object(thug)));
                    pass_until(branch, |s| s.stack.len() == 1);
                    assert_eq!(branch.stack[0], spells[0]);
                    assert_eq!(
                        spell_events(branch),
                        [created.clone(), Tap { object: acolyte }, ceased.clone()]
                    );
                    check_ceased(branch, copy);
                    let seat = &branch.players[caster.index()];
                    assert_eq!(seat.draws_this_turn, 0);
                    assert_eq!(seat.hand, [thug]);
                    assert_eq!(seat.library, &library[4..]);
                    for &milled in &library[..4] {
                        assert_eq!(zone(branch, milled), Zone::Graveyard);
                    }
                    draw_with_original_ice(branch, caster, library[4]);
                    check_result(branch, ice, &[U, R], &[]);
                    let seat = &branch.players[caster.index()];
                    assert_eq!(seat.draws_this_turn, 1);
                    assert_eq!(seat.hand, [thug, library[4]]);
                    assert_eq!(seat.library, &library[5..]);
                });
            });
        }
    }

    #[test]
    fn chandras_ice_copy_and_original_lose_acolyte_when_painter_adds_red() {
        for caster in [P0, P1] {
            let (mut state, ice, piledriver, chandra) = chandra_scene(caster);
            let acolyte = put_acolyte(&mut state, caster);
            let (painter, lattice, remove) = announce_under_lattice(&mut state, ice, Omen);
            let mut menu = [
                Object(chandra),
                Object(painter),
                Object(lattice),
                Object(piledriver),
                Object(acolyte),
            ];
            if caster == P1 {
                menu.rotate_right(2);
            }
            keep_targets(
                &mut state,
                ice,
                chandra,
                Omen,
                &[],
                &menu,
                &[Object(acolyte)],
            );
            let copy = state.stack[1].clone();
            let library = state.players[caster.index()].library.clone();
            respond(&mut state, remove, W, &[], &menu, lattice, |game| {
                assert_eq!(zone(game, lattice), Zone::Graveyard);
                assert_eq!(zone(game, painter), Zone::Battlefield);
                for id in [ice, copy.source] {
                    assert_eq!(object_color_mask(game, id), mana_colors_mask(&[U, R]));
                }
                let (created, ceased) = copy_markers(game, &copy);
                settled(game);
                assert_eq!(spell_events(game), [created, ceased]);
                check_ceased(game, copy.source);
                check_result(game, ice, &[U, R], &[]);
                assert!(!game.objects.get(acolyte).tapped);
                let seat = &game.players[caster.index()];
                assert_eq!(seat.draws_this_turn, 0);
                assert!(seat.hand.is_empty());
                assert_eq!(seat.library, library);
            });
        }
    }
}

#[test]
fn flash_of_insight_looks_at_x_and_flashes_back_exiling_blue_cards() {
    let mut state = game(&["Island", "Opt", "Brainstorm", "Island", "Island"]);
    let flash = put(&mut state, P0, "Flash of Insight", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::U], 4);
    act(&mut state, Action::CastSpell(flash));
    // X = 3.
    let mut looked = None;
    settle_with(&mut state, |_, decision| match decision {
        Decision::ChooseEffectOption { option_count, .. } if option_count > 3 => {
            Action::ChooseEffectOption(3)
        }
        Decision::ChooseEffectTargets { legal_targets, .. } if !legal_targets.is_empty() => {
            looked.get_or_insert(legal_targets.len());
            Action::ChooseEffectTarget(legal_targets[0])
        }
        Decision::ChooseEffectTargets { .. } => Action::FinishEffectSelection,
        other => first_answer(other),
    });
    assert_eq!(looked, Some(3), "X is 3");
    assert_eq!(state.players[0].hand.len(), 1);
    assert_eq!(zone(&state, flash), Zone::Graveyard);

    // Flashback: exile two blue cards from the graveyard, X is 2.
    let mut state = game(&["Island", "Island", "Island", "Island", "Island"]);
    let flash = put(&mut state, P0, "Flash of Insight", Zone::Graveyard);
    let opt = put(&mut state, P0, "Opt", Zone::Graveyard);
    let brainstorm = put(&mut state, P0, "Brainstorm", Zone::Graveyard);
    let bolt = put(&mut state, P0, "Lightning Bolt", Zone::Graveyard);
    pool(&mut state, P0, &[ManaColor::U], 1);
    assert!(castable(&mut state, flash));
    act(&mut state, Action::CastSpell(flash));
    let mut offered_bolt = false;
    settle_with(&mut state, |_, decision| match decision {
        Decision::ChooseEffectTargets { legal_targets, .. } if !legal_targets.is_empty() => {
            offered_bolt |= legal_targets.contains(&Target::Object(bolt));
            Action::ChooseEffectTarget(legal_targets[0])
        }
        Decision::ChooseEffectTargets { .. } => Action::FinishEffectSelection,
        other => first_answer(other),
    });
    assert!(!offered_bolt, "only blue cards");
    assert_eq!(zone(&state, opt), Zone::Exile);
    assert_eq!(zone(&state, brainstorm), Zone::Exile);
    assert_eq!(zone(&state, bolt), Zone::Graveyard);
    assert_eq!(zone(&state, flash), Zone::Exile);
    assert_eq!(state.players[0].hand.len(), 1, "looked at two, took one");
}

#[test]
fn foil_and_thwart_counter_for_their_alternative_costs() {
    let mut state = islands();
    let bolt = put(&mut state, P1, "Lightning Bolt", Zone::Hand);
    let foil = put(&mut state, P0, "Foil", Zone::Hand);
    let island = put(&mut state, P0, "Island", Zone::Hand);
    let other = put(&mut state, P0, "Opt", Zone::Hand);
    state.active_player = P1;
    state.priority_player = P1;
    pool(&mut state, P1, &[ManaColor::R], 0);
    cast(&mut state, bolt, &[Target::Player(P0)]);
    pass_to(&mut state, P0);
    assert!(castable(&mut state, foil));
    act(&mut state, Action::CastSpell(foil));
    let mut costs = Vec::new();
    settle_with(&mut state, |_, decision| match decision {
        Decision::ChooseCastMode { .. } => Action::ChooseCastMode(CastMode::Alternative),
        Decision::ChooseCostTargets { candidates, .. } => {
            let pick = if costs.is_empty() {
                assert_eq!(candidates, vec![island], "the Island card first");
                island
            } else {
                assert!(candidates.contains(&other));
                other
            };
            costs.push(pick);
            Action::ChooseCostTarget(pick)
        }
        other => first_answer(other),
    });
    assert_eq!(zone(&state, island), Zone::Graveyard);
    assert_eq!(zone(&state, other), Zone::Graveyard);
    assert_eq!(zone(&state, bolt), Zone::Graveyard);
    assert_eq!(state.players[0].life, 20, "countered");

    let mut state = islands();
    let bolt = put(&mut state, P1, "Lightning Bolt", Zone::Hand);
    let thwart = put(&mut state, P0, "Thwart", Zone::Hand);
    let islands = (0..3)
        .map(|_| put(&mut state, P0, "Island", Zone::Battlefield))
        .collect::<Vec<_>>();
    state.active_player = P1;
    state.priority_player = P1;
    pool(&mut state, P1, &[ManaColor::R], 0);
    cast(&mut state, bolt, &[Target::Player(P0)]);
    pass_to(&mut state, P0);
    act(&mut state, Action::CastSpell(thwart));
    settle_with(&mut state, |_, decision| match decision {
        Decision::ChooseCastMode { .. } => Action::ChooseCastMode(CastMode::Alternative),
        other => first_answer(other),
    });
    for island in islands {
        assert!(hand_contains(&state, P0, island));
    }
    assert_eq!(state.players[0].life, 20, "countered");
}

#[test]
fn funeral_charm_discards_pumps_or_grants_swampwalk() {
    let mut state = islands();
    let card = put(&mut state, P1, "Island", Zone::Hand);
    let charm = put(&mut state, P0, "Funeral Charm", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::B], 0);
    act(&mut state, Action::CastSpell(charm));
    settle_with(&mut state, |_, decision| match decision {
        Decision::ChooseSpellMode { .. } => Action::ChooseSpellMode(0),
        Decision::ChooseTargets { .. } => Action::ChooseTarget(Target::Player(P1)),
        other => first_answer(other),
    });
    assert_eq!(zone(&state, card), Zone::Graveyard);

    let mut state = islands();
    let swiftspear = put(&mut state, P0, "Monastery Swiftspear", Zone::Battlefield);
    let charm = put(&mut state, P0, "Funeral Charm", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::B], 0);
    act(&mut state, Action::CastSpell(charm));
    settle_with(&mut state, |_, decision| match decision {
        Decision::ChooseSpellMode { .. } => Action::ChooseSpellMode(1),
        Decision::ChooseTargets { .. } => Action::ChooseTarget(Target::Object(swiftspear)),
        other => first_answer(other),
    });
    // Monastery Swiftspear's prowess adds +1/+1 for the cast.
    assert_eq!(power_toughness(&state, swiftspear), (4, 2));

    let mut state = islands();
    let elves = put(&mut state, P0, "Llanowar Elves", Zone::Battlefield);
    let blocker = put(&mut state, P1, "Monastery Swiftspear", Zone::Battlefield);
    put(&mut state, P1, "Swamp", Zone::Battlefield);
    let charm = put(&mut state, P0, "Funeral Charm", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::B], 0);
    act(&mut state, Action::CastSpell(charm));
    settle_with(&mut state, |_, decision| match decision {
        Decision::ChooseSpellMode { .. } => Action::ChooseSpellMode(2),
        Decision::ChooseTargets { .. } => Action::ChooseTarget(Target::Object(elves)),
        other => first_answer(other),
    });
    assert!(statics::has_swampwalk(&state, elves));
    pass_until(&mut state, |state| state.step == Step::DeclareAttackers);
    act(&mut state, Action::DeclareAttackers(vec![elves]));
    pass_until(&mut state, |state| state.step == Step::DeclareBlockers);
    assert!(
        engine::step(&mut state, Action::DeclareBlockers(vec![(blocker, elves)])).is_err(),
        "swampwalk"
    );
}

#[test]
fn incinerate_deals_three_and_stops_regeneration() {
    let mut state = islands();
    let troll = put(&mut state, P1, "Golgari Grave-Troll", Zone::Battlefield);
    state.objects.get_mut(troll).counters.plus1_plus1 = 2;
    mtg_kernel::eternal_vintage_e7b_v1::statics::add_regeneration_shield(&mut state, troll);
    let incinerate = put(&mut state, P0, "Incinerate", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::R], 1);
    cast(&mut state, incinerate, &[Target::Object(troll)]);
    settled(&mut state);
    assert_eq!(zone(&state, troll), Zone::Graveyard, "can't be regenerated");

    // A shield saves it from Lightning Bolt.
    let mut state = islands();
    let troll = put(&mut state, P1, "Golgari Grave-Troll", Zone::Battlefield);
    state.objects.get_mut(troll).counters.plus1_plus1 = 2;
    mtg_kernel::eternal_vintage_e7b_v1::statics::add_regeneration_shield(&mut state, troll);
    let bolt = put(&mut state, P0, "Lightning Bolt", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::R], 0);
    cast(&mut state, bolt, &[Target::Object(troll)]);
    settled(&mut state);
    assert_eq!(zone(&state, troll), Zone::Battlefield, "regenerated");

    let mut state = islands();
    let incinerate = put(&mut state, P0, "Incinerate", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::R], 1);
    cast(&mut state, incinerate, &[Target::Player(P1)]);
    settled(&mut state);
    assert_eq!(state.players[1].life, 17);
}

#[test]
fn smother_destroys_a_small_creature_that_cant_regenerate() {
    let mut state = islands();
    let elves = put(&mut state, P1, "Llanowar Elves", Zone::Battlefield);
    let angel = put(&mut state, P1, "Exalted Angel", Zone::Battlefield);
    let smother = put(&mut state, P0, "Smother", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::B], 1);
    act(&mut state, Action::CastSpell(smother));
    match next(&mut state) {
        Decision::ChooseTargets { legal_targets, .. } => {
            assert!(legal_targets.contains(&Target::Object(elves)));
            assert!(
                !legal_targets.contains(&Target::Object(angel)),
                "mana value 6"
            );
            act(&mut state, Action::ChooseTarget(Target::Object(elves)));
        }
        other => panic!("{other:?}"),
    }
    settled(&mut state);
    assert_eq!(zone(&state, elves), Zone::Graveyard);
}

#[test]
fn portent_reorders_target_library_may_shuffle_and_draws_next_upkeep() {
    let mut state = game(&["Island", "Opt", "Brainstorm", "Swamp", "Forest"]);
    let library = state.players[1].library.clone();
    let portent = put(&mut state, P0, "Portent", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::U], 0);
    cast(&mut state, portent, &[Target::Player(P1)]);
    // Order the top three in reverse, then decline the shuffle.
    let reversed = [library[2], library[1], library[0]];
    let mut picks = 0;
    settle_with(&mut state, |_, decision| match decision {
        Decision::ChooseEffectTargets { .. } => {
            let card = reversed[picks];
            picks += 1;
            Action::ChooseEffectTarget(Target::Object(card))
        }
        Decision::ChooseEffectOption { .. } => Action::ChooseEffectOption(1),
        other => first_answer(other),
    });
    assert_eq!(&state.players[1].library[..3], &reversed);
    assert!(state.players[0].hand.is_empty());
    pass_until(&mut state, |state| state.players[0].hand.len() == 1);
    assert_eq!(state.active_player, P1, "drew at the next turn's upkeep");
    assert_eq!(state.step, Step::Upkeep);
}

#[test]
fn price_of_progress_punishes_nonbasic_lands() {
    let mut state = islands();
    put(&mut state, P0, "Wasteland", Zone::Battlefield);
    put(&mut state, P0, "Mountain", Zone::Battlefield);
    put(&mut state, P1, "Volcanic Island", Zone::Battlefield);
    put(&mut state, P1, "Rishadan Port", Zone::Battlefield);
    let price = put(&mut state, P0, "Price of Progress", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::R], 1);
    cast(&mut state, price, &[]);
    settled(&mut state);
    assert_eq!(state.players[0].life, 18);
    assert_eq!(state.players[1].life, 16);
}

#[test]
fn skeletal_scrying_exiles_x_cards_to_draw_x_and_lose_x() {
    let mut state = islands();
    let scrying = put(&mut state, P0, "Skeletal Scrying", Zone::Hand);
    let graveyard = (0..3)
        .map(|_| put(&mut state, P0, "Swamp", Zone::Graveyard))
        .collect::<Vec<_>>();
    pool(&mut state, P0, &[ManaColor::B], 2);
    act(&mut state, Action::CastSpell(scrying));
    let mut exiled = 0;
    settle_with(&mut state, |_, decision| match decision {
        Decision::ChooseEffectTargets { legal_targets, .. } if exiled < 2 => {
            exiled += 1;
            Action::ChooseEffectTarget(legal_targets[0])
        }
        Decision::ChooseEffectTargets { can_finish, .. } => {
            assert!(can_finish, "three mana pays at most X = 2");
            Action::FinishEffectSelection
        }
        other => first_answer(other),
    });
    assert_eq!(
        graveyard
            .iter()
            .filter(|&&card| zone(&state, card) == Zone::Exile)
            .count(),
        2
    );
    assert_eq!(state.players[0].hand.len(), 2);
    assert_eq!(state.players[0].life, 18);
}

#[test]
fn skeletal_scrying_restores_both_draw_replacements_before_losing_x_life() {
    for actor in [P0, P1] {
        let opponent = actor.opponent();
        let mut state = islands();
        state.active_player = actor;
        state.priority_player = actor;
        put(&mut state, opponent, "Hullbreacher", Zone::Battlefield);
        let spell = put(&mut state, actor, "Skeletal Scrying", Zone::Hand);
        let fuel = [
            put(&mut state, actor, "Swamp", Zone::Graveyard),
            put(&mut state, actor, "Swamp", Zone::Graveyard),
        ];
        let thug = put(&mut state, actor, "Golgari Thug", Zone::Graveyard);
        pool(&mut state, actor, &[ManaColor::B], 2);
        cast(&mut state, spell, &[]);
        for card in fuel {
            assert!(matches!(
                next(&mut state),
                Decision::ChooseEffectTargets { legal_targets, .. }
                    if legal_targets.contains(&Target::Object(card))
            ));
            act(&mut state, Action::ChooseEffectTarget(Target::Object(card)));
        }
        if matches!(
            next(&mut state),
            Decision::ChooseEffectTargets {
                selected_count: 2,
                can_finish: true,
                ..
            }
        ) {
            act(&mut state, Action::FinishEffectSelection);
        }

        let history_start = state.engine.event_history.len();
        let life_before = state.players[actor.index()].life;
        let library_before = state.players[actor.index()].library.len();
        let is_replacement_choice = |decision: &Decision| {
            matches!(
                decision,
                Decision::ChooseEffectTargets { player, source, legal_targets, can_finish: true, .. }
                    if *player == actor && *source == spell && legal_targets.as_slice() == [Target::Object(thug)]
            )
        };
        let first = settle(&mut state).expect("Skeletal Scrying's first draw replacement");
        assert!(
            is_replacement_choice(&first),
            "unexpected first choice: {first:?}"
        );
        assert!(fuel.iter().all(|&card| zone(&state, card) == Zone::Exile));
        assert!(controls(&state, opponent, "Treasure Token").is_empty());
        let mut restored: GameState =
            serde_json::from_value(serde_json::to_value(&state).unwrap()).unwrap();
        assert_eq!(next(&mut restored), first);

        for branch in [&mut state, &mut restored] {
            act(branch, Action::FinishEffectSelection);
        }
        let second = settle(&mut state).expect("Skeletal Scrying's second draw replacement");
        assert!(
            is_replacement_choice(&second),
            "unexpected second choice: {second:?}"
        );
        assert_eq!(settle(&mut restored), Some(second));

        for branch in [&mut state, &mut restored] {
            assert_eq!(controls(branch, opponent, "Treasure Token").len(), 1);
            assert_eq!(branch.players[actor.index()].life, life_before);
            act(branch, Action::ChooseEffectTarget(Target::Object(thug)));
            settled(branch);
            assert_eq!(zone(branch, spell), Zone::Graveyard);
            assert_eq!(branch.players[actor.index()].hand, [thug]);
            assert_eq!(
                branch.players[actor.index()].library.len(),
                library_before - 4
            );
            assert_eq!(branch.players[actor.index()].draws_this_turn, 0);
            assert_eq!(controls(branch, opponent, "Treasure Token").len(), 1);
            assert_eq!(branch.players[actor.index()].life, life_before - 2);
            let losses: Vec<_> = branch.engine.event_history[history_start..]
                .iter()
                .filter_map(|event| match event {
                    event::CommittedEvent::LifeLoss { player, amount } if *player == actor => {
                        Some(*amount)
                    }
                    _ => None,
                })
                .collect();
            assert_eq!(losses, [2]);
        }
        assert_eq!(restored.state_hash(), state.state_hash());
    }
}

#[test]
fn skeletal_scrying_escape_pays_x_plus_three_and_draws_only_x() {
    for order in [0, 1] {
        let mut state = islands();
        put(&mut state, P0, "Underworld Breach", Zone::Battlefield);
        let spell = put(&mut state, P0, "Skeletal Scrying", Zone::Graveyard);
        let fuel: Vec<_> = (0..5)
            .map(|_| put(&mut state, P0, "Swamp", Zone::Graveyard))
            .collect();
        pool(&mut state, P0, &[ManaColor::B], 3);
        cast(&mut state, spell, &[]);
        // There is mana for X = 3, but only five cards for X + 3 exiles.
        assert!(matches!(
            next(&mut state),
            Decision::ChooseEffectOption {
                option_count: 3,
                ..
            }
        ));
        act(&mut state, Action::ChooseEffectOption(2));
        assert!(matches!(
            next(&mut state),
            Decision::ChooseEffectOption {
                option_count: 2,
                ..
            }
        ));
        act(&mut state, Action::ChooseEffectOption(order));
        for (i, &card) in fuel.iter().enumerate() {
            let first_group = if order == 0 { 2 } else { 3 };
            let expected = if i < first_group {
                first_group - i
            } else {
                5 - i
            };
            assert!(
                matches!(next(&mut state), Decision::ChooseCostTargets { candidates, remaining, .. }
                if usize::from(remaining) == expected && candidates.contains(&card)
                    && candidates.iter().all(|c| !fuel[..i].contains(c) && *c != spell))
            );
            act(&mut state, Action::ChooseCostTarget(card));
        }
        settled(&mut state);
        assert!(fuel.iter().all(|&card| zone(&state, card) == Zone::Exile));
        assert_eq!(zone(&state, spell), Zone::Graveyard);
        assert_eq!(state.players[0].mana_pool[ManaColor::C.pool_index()], 1);
        assert_eq!(state.players[0].hand.len(), 2);
        assert_eq!(state.players[0].life, 18);
    }
}

#[test]
fn skeletal_scrying_escape_zero_still_requires_three_other_cards_and_black_mana() {
    let mut state = islands();
    put(&mut state, P0, "Underworld Breach", Zone::Battlefield);
    let spell = put(&mut state, P0, "Skeletal Scrying", Zone::Graveyard);
    for _ in 0..2 {
        put(&mut state, P0, "Swamp", Zone::Graveyard);
    }
    pool(&mut state, P0, &[ManaColor::B], 0);
    assert!(!castable(&mut state, spell));
    put(&mut state, P0, "Swamp", Zone::Graveyard);
    let mut no_black = state.clone();
    no_black.players[0].mana_pool[ManaColor::B.pool_index()] = 0;
    assert!(!castable(&mut no_black, spell));
    cast(&mut state, spell, &[]);
    for expected in (1..=3).rev() {
        let Decision::ChooseCostTargets {
            remaining,
            candidates,
            ..
        } = next(&mut state)
        else {
            panic!("only escape fuel is chosen at X = 0");
        };
        assert_eq!(remaining, expected);
        act(&mut state, Action::ChooseCostTarget(candidates[0]));
    }
    settled(&mut state);
    assert_eq!(state.exile.len(), 3);
    assert_eq!(state.players[0].life, 20);
    assert!(state.players[0].hand.is_empty());
}

#[test]
fn skeletal_scrying_retrace_can_exile_its_discarded_land() {
    let mut state = islands();
    let wrenn = put(&mut state, P0, "Wrenn and Six", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::R, ManaColor::G], 0);
    cast(&mut state, wrenn, &[]);
    settled(&mut state);
    mtg_kernel::planeswalker_v1::change_loyalty(&mut state, wrenn, 4);
    activate(&mut state, wrenn, 2, &[]);
    settled(&mut state);
    // Wrenn goes to the graveyard after spending its last loyalty counter.
    assert_eq!(zone(&state, wrenn), Zone::Graveyard);
    let spell = put(&mut state, P0, "Skeletal Scrying", Zone::Graveyard);
    pool(&mut state, P0, &[ManaColor::B], 2);
    assert!(!castable(&mut state, spell));
    let land = put(&mut state, P0, "Swamp", Zone::Hand);
    cast(&mut state, spell, &[]);
    assert!(matches!(
        next(&mut state),
        Decision::ChooseEffectOption {
            option_count: 3,
            ..
        }
    ));
    act(&mut state, Action::ChooseEffectOption(2));
    // Only discarding first can provide both cards.
    assert!(
        matches!(next(&mut state), Decision::ChooseCostTargets { candidates, .. } if candidates == [land])
    );
    act(&mut state, Action::ChooseCostTarget(land));
    let mut restored: GameState =
        serde_json::from_value(serde_json::to_value(&state).unwrap()).unwrap();
    for game in [&mut state, &mut restored] {
        for card in [land, wrenn] {
            assert!(
                matches!(next(game), Decision::ChooseCostTargets { candidates, .. } if candidates.contains(&card))
            );
            act(game, Action::ChooseCostTarget(card));
        }
        settled(game);
        assert_eq!(zone(game, land), Zone::Exile);
        assert_eq!(zone(game, wrenn), Zone::Exile);
        assert_eq!(zone(game, spell), Zone::Graveyard);
        assert_eq!(game.players[0].hand.len(), 2);
        assert_eq!(game.players[0].life, 18);
    }
    assert_eq!(state, restored);
}

#[test]
fn vision_charm_mills_changes_land_types_or_phases_out_an_artifact() {
    let mut state = islands();
    let charm = put(&mut state, P0, "Vision Charm", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::U], 0);
    act(&mut state, Action::CastSpell(charm));
    settle_with(&mut state, |_, decision| match decision {
        Decision::ChooseSpellMode { .. } => Action::ChooseSpellMode(0),
        Decision::ChooseTargets { .. } => Action::ChooseTarget(Target::Player(P1)),
        other => first_answer(other),
    });
    assert_eq!(state.players[1].graveyard.len(), 4);

    // Islands become Swamps until end of turn.
    let mut state = islands();
    let island = put(&mut state, P1, "Island", Zone::Battlefield);
    let volcanic = put(&mut state, P1, "Volcanic Island", Zone::Battlefield);
    let charm = put(&mut state, P0, "Vision Charm", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::U], 0);
    act(&mut state, Action::CastSpell(charm));
    let mut option = 0;
    settle_with(&mut state, |_, decision| match decision {
        Decision::ChooseSpellMode { .. } => Action::ChooseSpellMode(1),
        Decision::ChooseEffectOption { .. } => {
            option += 1;
            // First Island (stable land type order: Plains, Island, ...),
            // then Swamp.
            Action::ChooseEffectOption(if option == 1 { 1 } else { 2 })
        }
        other => first_answer(other),
    });
    for land in [island, volcanic] {
        assert!(has_subtype(&state, land, Subtype::Swamp));
        assert!(!has_subtype(&state, land, Subtype::Island));
    }
    assert!(!has_subtype(&state, volcanic, Subtype::Mountain));

    let mut state = islands();
    let ring = put(&mut state, P1, "Sol Ring", Zone::Battlefield);
    let charm = put(&mut state, P0, "Vision Charm", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::U], 0);
    act(&mut state, Action::CastSpell(charm));
    settle_with(&mut state, |_, decision| match decision {
        Decision::ChooseSpellMode { .. } => Action::ChooseSpellMode(2),
        Decision::ChooseTargets { .. } => Action::ChooseTarget(Target::Object(ring)),
        other => first_answer(other),
    });
    assert!(!state.players[1].battlefield.contains(&ring), "phased out");
}

// ---- Artifacts and enchantments ------------------------------------------------------

#[test]
fn cursed_scroll_damages_when_the_random_card_has_the_named_name() {
    let mut state = islands();
    let scroll = put(&mut state, P0, "Cursed Scroll", Zone::Battlefield);
    put(&mut state, P0, "Lightning Bolt", Zone::Hand);
    pool(&mut state, P0, &[], 3);
    activate(&mut state, scroll, 0, &[Target::Player(P1)]);
    // Name "Lightning Bolt": its letter, then the name.
    let (letter, name) = naming_options("Lightning Bolt");
    let mut answers = vec![name, letter];
    settle_with(&mut state, |_, decision| match decision {
        Decision::ChooseEffectOption { .. } => {
            Action::ChooseEffectOption(answers.pop().expect("two naming options"))
        }
        other => first_answer(other),
    });
    assert_eq!(state.players[1].life, 18);

    // Naming another card deals nothing.
    let mut state = islands();
    let scroll = put(&mut state, P0, "Cursed Scroll", Zone::Battlefield);
    put(&mut state, P0, "Lightning Bolt", Zone::Hand);
    pool(&mut state, P0, &[], 3);
    activate(&mut state, scroll, 0, &[Target::Player(P1)]);
    let (letter, name) = naming_options("Island");
    let mut answers = vec![name, letter];
    settle_with(&mut state, |_, decision| match decision {
        Decision::ChooseEffectOption { .. } => {
            Action::ChooseEffectOption(answers.pop().expect("two naming options"))
        }
        other => first_answer(other),
    });
    assert_eq!(state.players[1].life, 20);
}

/// Cursed Scroll's naming options for `named`: its first letter's option,
/// then its option among the names with that letter (every executable
/// nontoken card name once, letters sorted, names in registry order).
fn naming_options(named: &str) -> (u16, u16) {
    let mut seen: Vec<&str> = Vec::new();
    let mut groups: Vec<(char, Vec<&str>)> = Vec::new();
    for def in CARD_DEFS.iter() {
        if def.is_token
            || !def.is_executable()
            || def.object_name.is_empty()
            || seen.contains(&def.object_name)
        {
            continue;
        }
        seen.push(def.object_name);
        let letter = def.object_name.chars().next().unwrap().to_ascii_uppercase();
        match groups.iter_mut().find(|(group, _)| *group == letter) {
            Some((_, names)) => names.push(def.object_name),
            None => groups.push((letter, vec![def.object_name])),
        }
    }
    groups.sort_by_key(|(letter, _)| *letter);
    let letter = groups
        .iter()
        .position(|(_, names)| names.contains(&named))
        .unwrap();
    let name = groups[letter]
        .1
        .iter()
        .position(|name| *name == named)
        .unwrap();
    (letter as u16, name as u16)
}

#[test]
fn powder_keg_counts_fuses_and_destroys_that_mana_value() {
    let mut state = islands();
    let keg = put(&mut state, P0, "Powder Keg", Zone::Battlefield);
    let ring = put(&mut state, P1, "Sol Ring", Zone::Battlefield);
    let elves = put(&mut state, P1, "Llanowar Elves", Zone::Battlefield);
    let bauble = put(&mut state, P1, "Mishra's Bauble", Zone::Battlefield);
    // P0's next upkeep: add a fuse counter.
    pass_until(&mut state, |state| {
        state.active_player == P0 && state.step == Step::Upkeep && !state.stack.is_empty()
    });
    settle_picking(&mut state, 0, None);
    assert_eq!(statics::fuse_counters(&state, keg), 1);
    pass_until(&mut state, |state| {
        state.step == Step::Main1 && state.active_player == P0
    });
    activate(&mut state, keg, 0, &[]);
    settled(&mut state);
    assert_eq!(zone(&state, keg), Zone::Graveyard);
    assert_eq!(zone(&state, ring), Zone::Graveyard);
    assert_eq!(zone(&state, elves), Zone::Graveyard);
    assert_eq!(zone(&state, bauble), Zone::Battlefield, "mana value 0");
}

#[test]
fn seal_of_fire_sacrifices_for_two_damage() {
    let mut state = islands();
    let seal = put(&mut state, P0, "Seal of Fire", Zone::Battlefield);
    activate(&mut state, seal, 0, &[Target::Player(P1)]);
    settled(&mut state);
    assert_eq!(zone(&state, seal), Zone::Graveyard);
    assert_eq!(state.players[1].life, 18);
}

#[test]
fn sulfuric_vortex_burns_each_upkeep_and_stops_life_gain() {
    let mut state = islands();
    put(&mut state, P0, "Sulfuric Vortex", Zone::Battlefield);
    let angel = put(&mut state, P1, "Exalted Angel", Zone::Battlefield);
    pass_until(&mut state, |state| {
        state.active_player == P1 && state.step == Step::Upkeep && !state.stack.is_empty()
    });
    settled(&mut state);
    assert_eq!(state.players[1].life, 18);
    // Exalted Angel's life gain trigger gains nothing.
    let bolt_target = put(&mut state, P0, "Llanowar Elves", Zone::Battlefield);
    damage(&mut state, angel, bolt_target, 4);
    settled(&mut state);
    assert_eq!(state.players[1].life, 18, "no life gained");
}

#[test]
fn sylvan_library_draws_two_and_charges_four_life_or_puts_back() {
    let mut state = game(&["Island"; 30]);
    put(&mut state, P0, "Sylvan Library", Zone::Battlefield);
    pass_until(&mut state, |state| {
        state.active_player == P0 && state.step == Step::Draw && !state.stack.is_empty()
    });
    // Draw two more, choose two of the three drawn, pay 4 life for one.
    let mut picked = 0;
    settle_with(&mut state, |_, decision| match decision {
        Decision::ChooseEffectOption { .. } => Action::ChooseEffectOption(0),
        Decision::ChooseEffectTargets {
            legal_targets,
            selected_count,
            ..
        } => {
            if picked == 0 {
                assert_eq!(legal_targets.len(), 3, "the three cards drawn this turn");
            }
            if picked < 2 || (picked == 2 && selected_count == 0) {
                picked += 1;
                Action::ChooseEffectTarget(legal_targets[0])
            } else {
                Action::FinishEffectSelection
            }
        }
        other => first_answer(other),
    });
    assert_eq!(state.players[0].hand.len(), 2, "drew three, put one back");
    assert_eq!(state.players[0].life, 16);
}

#[test]
fn sylvan_library_miracle_pauses_after_replaced_turn_draw() {
    let mut state = game(&[
        "Island",
        "Island",
        "Island",
        "Island",
        "Metamorphosis Fanatic",
        "Plains",
        "Swamp",
        "Mountain",
    ]);
    state.active_player = P1;
    state.priority_player = P1;
    let sylvan = put(&mut state, P0, "Sylvan Library", Zone::Battlefield);
    let thug = put(&mut state, P0, "Golgari Thug", Zone::Graveyard);
    let miracle = state.players[0].library[4];
    let later = state.players[0].library[5];
    run_until(
        &mut state,
        |s| s.active_player == P0 && s.step == Step::Draw && !s.stack.is_empty(),
        |_, decision| match decision {
            Decision::ChooseEffectOption {
                player: P0,
                option_count: 2,
                ..
            } => Some(Action::ChooseEffectOption(1)),
            _ => None,
        },
    );
    assert_eq!(zone(&state, thug), Zone::Hand);
    assert_eq!(state.players[0].draws_this_turn, 0);
    assert!(
        matches!(settle(&mut state), Some(Decision::ChooseEffectOption { source, .. }) if source == sylvan)
    );
    act(&mut state, Action::ChooseEffectOption(0));
    assert!(
        matches!(settle(&mut state), Some(Decision::ChooseEffectOption { source, .. }) if source == miracle)
    );
    assert_eq!(zone(&state, later), Zone::Library);
    crate::eternal_sideboard_s1b_v1::assert_miracle_remainder_rejected(&state, 1, 0);
    let stripped = crate::eternal_sideboard_s1b_v1::without_draw_journal(&state);
    assert!(mtg_kernel::effect::validate_pending_effect_choice(&stripped).is_err());
    let mut state: GameState =
        serde_json::from_slice(&serde_json::to_vec(&state).unwrap()).unwrap();
    act(&mut state, Action::ChooseEffectOption(0));
    assert!(
        matches!(settle(&mut state), Some(Decision::ChooseEffectTargets { legal_targets, .. })
        if legal_targets == [Target::Object(miracle), Target::Object(later)])
    );
    assert_eq!(state.players[0].draws_this_turn, 2);
}

#[test]
fn sylvan_library_miracle_after_two_separate_dredge_instructions() {
    let mut state = game(&[
        "Shenanigans",
        "Island",
        "Island",
        "Island",
        "Island",
        "Terminus",
        "Plains",
        "Swamp",
    ]);
    state.active_player = P1;
    state.priority_player = P1;
    let library = put(&mut state, P0, "Sylvan Library", Zone::Battlefield);
    put(&mut state, P0, "Golgari Thug", Zone::Graveyard);
    let shenanigans = state.players[0].library[0];
    let miracle = state.players[0].library[5];
    run_until(
        &mut state,
        |s| s.active_player == P0 && s.step == Step::Draw && !s.stack.is_empty(),
        |_, decision| match decision {
            Decision::ChooseEffectOption {
                player: P0,
                option_count: 2,
                ..
            } => Some(Action::ChooseEffectOption(1)),
            _ => None,
        },
    );
    assert!(
        matches!(settle(&mut state), Some(Decision::ChooseEffectOption {source,..}) if source == library)
    );
    act(&mut state, Action::ChooseEffectOption(0));
    assert!(
        matches!(settle(&mut state), Some(Decision::ChooseEffectTargets {legal_targets,..}) if legal_targets == [Target::Object(shenanigans)])
    );
    act(
        &mut state,
        Action::ChooseEffectTarget(Target::Object(shenanigans)),
    );
    assert!(
        matches!(settle(&mut state), Some(Decision::ChooseEffectOption {source,..}) if source == miracle)
    );
    crate::eternal_sideboard_s1b_v1::assert_miracle_remainder_rejected(&state, 0, 1);
    let ambiguous = crate::eternal_sideboard_s1b_v1::without_draw_journal(&state);
    assert!(
        mtg_kernel::effect::validate_pending_effect_choice(&ambiguous)
            .unwrap_err()
            .contains("generator receipt")
    );
    let mut restored: GameState =
        serde_json::from_slice(&serde_json::to_vec(&state).unwrap()).unwrap();
    act(&mut restored, Action::ChooseEffectOption(0));
    assert_eq!(restored.players[0].draws_this_turn, 1);
}

#[test]
fn skeletal_scrying_miracle_precedes_life_loss_and_resumes_adjusted_draws() {
    let mut state = game(&[
        "Metamorphosis Fanatic",
        "Island",
        "Plains",
        "Swamp",
        "Mountain",
        "Island",
    ]);
    let miracle = state.players[0].library[0];
    let later = state.players[0].library[1];
    put(&mut state, P0, "Quantum Riddler", Zone::Battlefield);
    let dredger = put(&mut state, P0, "Golgari Thug", Zone::Graveyard);
    let spell = put(&mut state, P0, "Skeletal Scrying", Zone::Hand);
    let fuel = [
        put(&mut state, P0, "Swamp", Zone::Graveyard),
        put(&mut state, P0, "Swamp", Zone::Graveyard),
    ];
    pool(&mut state, P0, &[ManaColor::B], 2);
    cast(&mut state, spell, &[]);
    for card in fuel {
        act(&mut state, Action::ChooseEffectTarget(Target::Object(card)));
    }
    if matches!(
        next(&mut state),
        Decision::ChooseEffectTargets {
            can_finish: true,
            ..
        }
    ) {
        act(&mut state, Action::FinishEffectSelection);
    }
    assert!(
        matches!(settle(&mut state), Some(Decision::ChooseEffectTargets { legal_targets, .. })
        if legal_targets == [Target::Object(dredger)])
    );
    act(&mut state, Action::FinishEffectSelection);
    assert!(
        matches!(settle(&mut state), Some(Decision::ChooseEffectOption { source, .. }) if source == miracle)
    );
    assert_eq!(state.players[0].life, 20);
    assert_eq!(zone(&state, later), Zone::Library);
    let mut state: GameState =
        serde_json::from_slice(&serde_json::to_vec(&state).unwrap()).unwrap();
    act(&mut state, Action::ChooseEffectOption(0));
    assert!(
        matches!(settle(&mut state), Some(Decision::ChooseEffectTargets { legal_targets, .. })
        if legal_targets == [Target::Object(dredger)])
    );
    act(
        &mut state,
        Action::ChooseEffectTarget(Target::Object(dredger)),
    );
    settled(&mut state);
    assert_eq!(state.players[0].draws_this_turn, 2);
    assert_eq!(zone(&state, dredger), Zone::Hand);
    assert_eq!(zone(&state, later), Zone::Graveyard);
    assert_eq!(state.players[0].life, 18);
}

#[test]
fn sylvan_library_restores_draw_replacements_and_returns_only_the_drawn_card() {
    for actor in [P0, P1] {
        let opponent = actor.opponent();
        let mut state = islands();
        let sylvan = put(&mut state, actor, "Sylvan Library", Zone::Battlefield);
        put(&mut state, opponent, "Hullbreacher", Zone::Battlefield);

        pass_until(&mut state, |state| {
            state.active_player == actor && state.step == Step::Draw && !state.stack.is_empty()
        });
        let player = &state.players[actor.index()];
        assert_eq!(player.hand.len(), 1);
        assert_eq!(player.draws_this_turn, 1);
        let drawn = player.hand[0];
        let library_before = player.library.len();
        let life_before = player.life;
        let thug = put(&mut state, actor, "Golgari Thug", Zone::Graveyard);
        let treasures_before = controls(&state, opponent, "Treasure Token").len();

        let option = settle(&mut state).expect("Sylvan Library offers two extra draws");
        assert!(matches!(option, Decision::ChooseEffectOption { player, .. } if player == actor));
        act(&mut state, Action::ChooseEffectOption(0));
        let replacement = settle(&mut state).expect("Dredge competes for the first extra draw");
        assert!(matches!(
            &replacement,
            Decision::ChooseEffectTargets {
                player, source, legal_targets, can_finish: true, ..
            } if *player == actor && *source == sylvan && legal_targets.as_slice() == [Target::Object(thug)]
        ));

        let mut restored: GameState =
            serde_json::from_value(serde_json::to_value(&state).unwrap()).unwrap();
        assert_eq!(next(&mut restored), replacement);
        for branch in [&mut state, &mut restored] {
            act(branch, Action::ChooseEffectTarget(Target::Object(thug)));
            let selection = settle(branch).expect("Sylvan Library offers the one card drawn");
            assert!(matches!(
                selection,
                Decision::ChooseEffectTargets {
                    player, legal_targets, can_finish: false, ..
                } if player == actor && legal_targets == [Target::Object(drawn)]
            ));
            act(branch, Action::ChooseEffectTarget(Target::Object(drawn)));
            settle_with(branch, |_, choice| {
                assert!(matches!(
                    choice,
                    Decision::ChooseEffectTargets {
                        can_finish: true,
                        ..
                    }
                ));
                Action::FinishEffectSelection
            });
            let player = &branch.players[actor.index()];
            assert_eq!(player.hand, [thug]);
            assert_eq!(player.library.len(), library_before - 3);
            assert_eq!(player.library[0], drawn);
            assert_eq!(player.draws_this_turn, 1);
            assert_eq!(player.life, life_before);
            assert_eq!(
                controls(branch, opponent, "Treasure Token").len(),
                treasures_before + 1
            );
        }
        assert_eq!(state.state_hash(), restored.state_hash());
    }
}

// ---- Creatures ---------------------------------------------------------------------

#[test]
fn anurid_brushhopper_blinks_until_the_next_end_step() {
    let mut state = islands();
    let hopper = put(&mut state, P0, "Anurid Brushhopper", Zone::Battlefield);
    put(&mut state, P0, "Island", Zone::Hand);
    put(&mut state, P0, "Island", Zone::Hand);
    activate(&mut state, hopper, 0, &[]);
    settle_taking(&mut state);
    assert_eq!(zone(&state, hopper), Zone::Exile);
    pass_until(&mut state, |state| {
        state.step == Step::Cleanup || zone(state, hopper) == Zone::Battlefield
    });
    assert_eq!(zone(&state, hopper), Zone::Battlefield);
    assert_eq!(state.objects.get(hopper).owner, P0);
}

#[test]
fn ball_lightning_is_sacrificed_at_the_end_step() {
    let mut state = islands();
    let ball = put(&mut state, P0, "Ball Lightning", Zone::Battlefield);
    assert!(keyword(&state, ball, Keywords::HASTE));
    pass_until(&mut state, |state| state.step == Step::Cleanup);
    assert_eq!(zone(&state, ball), Zone::Graveyard);
}

#[test]
fn exalted_angel_is_cast_face_down_and_turned_up_for_its_morph_cost() {
    let mut state = islands();
    let angel = put(&mut state, P0, "Exalted Angel", Zone::Hand);
    pool(&mut state, P0, &[], 3);
    act(&mut state, Action::CastSpell(angel));
    settle_with(&mut state, |_, decision| match decision {
        Decision::ChooseCastMode { .. } => Action::ChooseCastMode(CastMode::Alternative),
        other => first_answer(other),
    });
    assert_eq!(zone(&state, angel), Zone::Battlefield);
    assert!(state.objects.get(angel).v4.face_down_v1.is_some());
    assert_eq!(power_toughness(&state, angel), (2, 2));
    assert_eq!(
        state.objects.get(angel).v4.ward_generic,
        0,
        "morph has no ward"
    );
    pool(&mut state, P0, &[ManaColor::W, ManaColor::W], 2);
    assert!(activatable(&mut state, angel, 255));
    act(&mut state, Action::ActivateAbility(angel, 255));
    assert!(state.objects.get(angel).v4.face_down_v1.is_none());
    assert_eq!(power_toughness(&state, angel), (4, 5));
    assert!(keyword(&state, angel, Keywords::FLYING));
}

/// Morph gives a face-down creature no ward (702.37a), so a Lightning Bolt
/// destroys it. Disguise gives ward {2} (702.168a), so the Bolt is countered
/// when its controller can't pay.
#[test]
fn only_disguise_gives_a_face_down_creature_ward() {
    for (name, dies) in [
        ("Exalted Angel", true),
        ("Bane of the Living", true),
        ("Birchlore Rangers", true),
        ("Nantuko Vigilante", true),
        ("Flourishing Bloom-Kin", false),
    ] {
        let mut state = islands();
        let hidden = put(&mut state, P0, name, Zone::Hand);
        pool(&mut state, P0, &[], 3);
        act(&mut state, Action::CastSpell(hidden));
        settle_with(&mut state, |_, decision| match decision {
            Decision::ChooseCastMode { .. } => Action::ChooseCastMode(CastMode::Alternative),
            other => first_answer(other),
        });
        assert_eq!(zone(&state, hidden), Zone::Battlefield, "{name}");
        assert!(state.objects.get(hidden).v4.face_down_v1.is_some());
        let bolt = put(&mut state, P1, "Lightning Bolt", Zone::Hand);
        pass_to(&mut state, P1);
        pool(&mut state, P1, &[ManaColor::R], 0);
        cast(&mut state, bolt, &[Target::Object(hidden)]);
        settle_with(&mut state, |_, decision| first_answer(decision));
        assert_eq!(zone(&state, bolt), Zone::Graveyard, "{name}");
        let expected = if dies {
            Zone::Graveyard
        } else {
            Zone::Battlefield
        };
        assert_eq!(zone(&state, hidden), expected, "{name}");
    }
}

#[test]
fn gempalm_incinerator_cycles_for_damage_per_goblin() {
    let mut state = islands();
    put(&mut state, P0, "Goblin Lackey", Zone::Battlefield);
    put(&mut state, P1, "Goblin Token", Zone::Battlefield);
    let target = put(&mut state, P1, "Exalted Angel", Zone::Battlefield);
    let gempalm = put(&mut state, P0, "Gempalm Incinerator", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::R], 1);
    activate(&mut state, gempalm, 0, &[]);
    settle_with(&mut state, |_, decision| match decision {
        Decision::ChooseTargets { .. } => Action::ChooseTarget(Target::Object(target)),
        Decision::ChooseEffectOption { .. } => Action::ChooseEffectOption(0),
        other => first_answer(other),
    });
    assert_eq!(state.objects.get(target).damage, 2, "two Goblins");
    assert_eq!(state.players[0].hand.len(), 1, "cycling drew");
}

#[test]
fn goblin_goon_needs_more_creatures_to_attack_or_block() {
    let mut state = islands();
    let goon = put(&mut state, P0, "Goblin Goon", Zone::Battlefield);
    put(&mut state, P1, "Llanowar Elves", Zone::Battlefield);
    assert!(!eligible_attackers(&mut state).contains(&goon));
    let mut state = islands();
    let goon = put(&mut state, P0, "Goblin Goon", Zone::Battlefield);
    put(&mut state, P0, "Goblin Token", Zone::Battlefield);
    put(&mut state, P1, "Llanowar Elves", Zone::Battlefield);
    assert!(eligible_attackers(&mut state).contains(&goon));
}

#[test]
fn goblin_lackey_puts_a_goblin_from_hand_when_it_hits() {
    let mut state = islands();
    let lackey = put(&mut state, P0, "Goblin Lackey", Zone::Battlefield);
    let siege = put(&mut state, P0, "Siege-Gang Commander", Zone::Hand);
    attack_with(&mut state, vec![lackey], |_, decision| match decision {
        Decision::ChooseEffectTargets {
            legal_targets,
            selected_count: 0,
            ..
        } if legal_targets.contains(&Target::Object(siege)) => {
            Some(Action::ChooseEffectTarget(Target::Object(siege)))
        }
        _ => None,
    });
    assert_eq!(zone(&state, siege), Zone::Battlefield);
    assert_eq!(
        controls(&state, P0, "Goblin Token").len(),
        3,
        "its entry trigger"
    );
}

#[test]
fn goblin_matron_finds_a_goblin() {
    let mut state = game(&["Island", "Mogg Fanatic", "Island", "Island"]);
    let matron = put(&mut state, P0, "Goblin Matron", Zone::Hand);
    enter(&mut state, matron);
    settle_with(&mut state, |_, decision| match decision {
        // Search.
        Decision::ChooseEffectOption {
            option_count: 2, ..
        } => Action::ChooseEffectOption(1),
        Decision::ChooseEffectTargets {
            legal_targets,
            selected_count: 0,
            ..
        } if !legal_targets.is_empty() => Action::ChooseEffectTarget(legal_targets[0]),
        other => first_answer(other),
    });
    let hand = &state.players[0].hand;
    assert_eq!(hand.len(), 1);
    assert_eq!(name_of(&state, hand[0]), "Mogg Fanatic");

    // Declining searches nothing and does not shuffle.
    let mut state = game(&["Island", "Mogg Fanatic", "Island", "Island"]);
    let before = state.players[0].library.clone();
    let matron = put(&mut state, P0, "Goblin Matron", Zone::Hand);
    enter(&mut state, matron);
    // The first answer declines.
    settle_with(&mut state, |_, decision| first_answer(decision));
    assert!(state.players[0].hand.is_empty());
    assert_eq!(state.players[0].library, before);
}

#[test]
fn goblin_piledriver_grows_per_attacking_goblin_and_resists_blue() {
    let mut state = islands();
    let piledriver = put(&mut state, P0, "Goblin Piledriver", Zone::Battlefield);
    let lackey = put(&mut state, P0, "Goblin Lackey", Zone::Battlefield);
    pass_until(&mut state, |state| state.step == Step::DeclareAttackers);
    act(
        &mut state,
        Action::DeclareAttackers(vec![piledriver, lackey]),
    );
    run_until(
        &mut state,
        |state| state.step == Step::DeclareBlockers || state.step == Step::CombatDamage,
        |_, _| None,
    );
    assert_eq!(power_toughness(&state, piledriver).0, 3);

    // Protection from blue: Ice can't target it.
    let mut state = islands();
    let piledriver = put(&mut state, P1, "Goblin Piledriver", Zone::Battlefield);
    let island = put(&mut state, P1, "Island", Zone::Battlefield);
    let ice = put(&mut state, P0, "Fire // Ice", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::U], 1);
    act(&mut state, Action::CastSpell(ice));
    // Only Ice is affordable, so its half is chosen without asking.
    match next(&mut state) {
        Decision::ChooseTargets { legal_targets, .. } => {
            assert!(!legal_targets.contains(&Target::Object(piledriver)));
            assert!(legal_targets.contains(&Target::Object(island)));
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn goblin_ringleader_takes_the_revealed_goblins() {
    let mut state = game(&["Mogg Fanatic", "Island", "Goblin Lackey", "Island", "Swamp"]);
    let ringleader = put(&mut state, P0, "Goblin Ringleader", Zone::Hand);
    enter(&mut state, ringleader);
    settle_ordering(&mut state);
    let names = state.players[0]
        .hand
        .iter()
        .map(|&card| name_of(&state, card))
        .collect::<Vec<_>>();
    assert_eq!(names.len(), 2);
    assert!(names.contains(&"Mogg Fanatic") && names.contains(&"Goblin Lackey"));
    let library = &state.players[0].library;
    assert_eq!(
        name_of(&state, library[0]),
        "Swamp",
        "the rest went to the bottom"
    );
}

#[test]
fn goblin_sharpshooter_untaps_when_a_creature_dies() {
    let mut state = islands();
    let sharpshooter = put(&mut state, P0, "Goblin Sharpshooter", Zone::Battlefield);
    let elves = put(&mut state, P1, "Llanowar Elves", Zone::Battlefield);
    activate(&mut state, sharpshooter, 0, &[Target::Object(elves)]);
    settled(&mut state);
    assert_eq!(zone(&state, elves), Zone::Graveyard);
    assert!(
        !state.objects.get(sharpshooter).tapped,
        "untapped by the death"
    );
    state.objects.get_mut(sharpshooter).tapped = true;
    pass_until(&mut state, |state| {
        state.active_player == P0 && state.step == Step::Upkeep
    });
    assert!(state.objects.get(sharpshooter).tapped, "doesn't untap");
}

#[test]
fn goblin_vandal_trades_its_damage_for_an_artifact() {
    let mut state = islands();
    let vandal = put(&mut state, P0, "Goblin Vandal", Zone::Battlefield);
    let ring = put(&mut state, P1, "Sol Ring", Zone::Battlefield);
    put(&mut state, P0, "Mountain", Zone::Battlefield);
    // An instant-speed action keeps P0's priority windows open, so the
    // check below runs in the declare blockers step.
    put(&mut state, P0, "Seal of Fire", Zone::Battlefield);
    pass_until(&mut state, |state| state.step == Step::DeclareAttackers);
    act(&mut state, Action::DeclareAttackers(vec![vandal]));
    run_until(
        &mut state,
        |state| zone(state, ring) == Zone::Graveyard,
        |_, decision| match decision {
            Decision::ChooseTargets { .. } => Some(Action::ChooseTarget(Target::Object(ring))),
            _ => None,
        },
    );
    assert_eq!(state.step, Step::DeclareBlockers);
    assert!(statics::assigns_no_combat_damage(&state, vandal));
    attack_finish(&mut state);
    assert_eq!(zone(&state, ring), Zone::Graveyard);
    assert_eq!(state.players[1].life, 20, "it assigned no combat damage");
}

#[test]
fn goblin_warchief_discounts_and_hastes_goblins() {
    let mut state = islands();
    put(&mut state, P0, "Goblin Warchief", Zone::Battlefield);
    let lackey = put(&mut state, P0, "Goblin Lackey", Zone::Hand);
    let elves = put(&mut state, P0, "Llanowar Elves", Zone::Battlefield);
    // Goblin Lackey costs {R}: still {R}. Goblin Matron's {2}{R} costs {1}{R}.
    let matron = put(&mut state, P0, "Goblin Matron", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::R], 1);
    assert!(castable(&mut state, matron));
    cast(&mut state, matron, &[]);
    settle_taking(&mut state);
    assert!(keyword(&state, matron, Keywords::HASTE));
    assert!(!keyword(&state, elves, Keywords::HASTE));
    assert_eq!(zone(&state, lackey), Zone::Hand);
}

#[test]
fn a_later_unable_to_scream_removes_goblin_warchiefs_haste() {
    let mut state = islands();
    put(&mut state, P0, "Goblin Warchief", Zone::Battlefield);
    let lackey = put(&mut state, P0, "Goblin Lackey", Zone::Battlefield);
    assert!(keyword(&state, lackey, Keywords::HASTE));
    let scream = put(&mut state, P0, "Unable to Scream", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::U], 0);
    cast(&mut state, scream, &[Target::Object(lackey)]);
    settled(&mut state);
    assert_eq!(zone(&state, scream), Zone::Battlefield);
    // Still a Goblin ("in addition to its other types"), but the removal is
    // later than the Warchief's grant (613.7).
    assert!(has_subtype(&state, lackey, Subtype::Goblin));
    assert!(!keyword(&state, lackey, Keywords::HASTE));
}

#[test]
fn graveborn_muse_draws_and_drains_per_zombie() {
    let mut state = game(&["Island"; 10]);
    put(&mut state, P0, "Graveborn Muse", Zone::Battlefield);
    put(&mut state, P0, "Withered Wretch", Zone::Battlefield);
    pass_until(&mut state, |state| {
        state.active_player == P0 && state.step == Step::Upkeep && !state.stack.is_empty()
    });
    settled(&mut state);
    assert_eq!(state.players[0].hand.len(), 2);
    assert_eq!(state.players[0].life, 18);
}

#[test]
fn graveborn_muse_restores_competing_draw_replacements_both_seats() {
    for actor in [P0, P1] {
        let opponent = actor.opponent();
        let mut state = islands();
        state.active_player = actor;
        state.priority_player = actor;
        let muse = put(&mut state, actor, "Graveborn Muse", Zone::Battlefield);
        put(&mut state, actor, "Withered Wretch", Zone::Battlefield);
        put(&mut state, opponent, "Hullbreacher", Zone::Battlefield);
        let thug = put(&mut state, actor, "Golgari Thug", Zone::Graveyard);

        pass_until(&mut state, |state| {
            state.active_player == actor && state.step == Step::Upkeep && !state.stack.is_empty()
        });
        let history_start = state.engine.event_history.len();
        let life_before = state.players[actor.index()].life;
        let library_before = state.players[actor.index()].library.len();
        let prompt = settle(&mut state).expect("Dredge competes for Muse's first draw");
        assert!(
            matches!(
                &prompt,
                Decision::ChooseEffectTargets {
                    player, source, legal_targets, can_finish: true, ..
                } if *player == actor && *source == muse && legal_targets.as_slice() == [Target::Object(thug)]
            ),
            "unexpected Muse replacement prompt: {prompt:?}"
        );
        assert_eq!(state.players[actor.index()].life, life_before);
        assert!(controls(&state, opponent, "Treasure Token").is_empty());

        let mut restored: GameState =
            serde_json::from_value(serde_json::to_value(&state).unwrap()).unwrap();
        assert_eq!(next(&mut restored), prompt);
        for branch in [&mut state, &mut restored] {
            act(branch, Action::ChooseEffectTarget(Target::Object(thug)));
            settled(branch);
            assert_eq!(zone(branch, thug), Zone::Hand);
            assert_eq!(
                branch.players[actor.index()].library.len(),
                library_before - 4
            );
            assert_eq!(branch.players[actor.index()].draws_this_turn, 0);
            assert_eq!(controls(branch, opponent, "Treasure Token").len(), 1);
            assert_eq!(branch.players[actor.index()].life, life_before - 2);
            let life_losses: Vec<_> = branch.engine.event_history[history_start..]
                .iter()
                .filter_map(|event| match event {
                    event::CommittedEvent::LifeLoss { player, amount } if *player == actor => {
                        Some(*amount)
                    }
                    _ => None,
                })
                .collect();
            assert_eq!(life_losses, [2]);
        }
        assert_eq!(restored.state_hash(), state.state_hash());
    }
}

#[test]
fn grim_lavamancer_exiles_two_graveyard_cards_to_shoot() {
    let mut state = islands();
    let lavamancer = put(&mut state, P0, "Grim Lavamancer", Zone::Battlefield);
    put(&mut state, P0, "Island", Zone::Graveyard);
    put(&mut state, P0, "Island", Zone::Graveyard);
    pool(&mut state, P0, &[ManaColor::R], 0);
    activate(&mut state, lavamancer, 0, &[Target::Player(P1)]);
    settle_with(&mut state, |_, decision| first_answer(decision));
    assert_eq!(state.players[1].life, 18);
    assert!(state.players[0].graveyard.is_empty());
}

#[test]
fn hypnotic_specter_discards_at_random_when_it_hits() {
    let mut state = islands();
    let specter = put(&mut state, P0, "Hypnotic Specter", Zone::Battlefield);
    let card = put(&mut state, P1, "Island", Zone::Hand);
    attack_with(&mut state, vec![specter], |_, _| None);
    assert_eq!(zone(&state, card), Zone::Graveyard);
    assert_eq!(state.players[1].life, 18);
}

#[test]
fn exalted_angel_gains_life_by_trigger_not_lifelink() {
    let mut state = islands();
    let angel = put(&mut state, P0, "Exalted Angel", Zone::Battlefield);
    let first = put(&mut state, P1, "Llanowar Elves", Zone::Battlefield);
    let second = put(&mut state, P1, "Llanowar Elves", Zone::Battlefield);
    event::propose_and_commit_batch(
        &mut state,
        vec![
            ProposedEvent::damage(angel, Target::Object(first), 2),
            ProposedEvent::damage(angel, Target::Object(second), 2),
        ],
    );
    // No life is gained as the damage is dealt: a trigger gains it.
    assert_eq!(state.players[0].life, 20);
    settled(&mut state);
    assert_eq!(
        state.players[0].life, 24,
        "one trigger for the batch's 4 damage"
    );
}

#[test]
fn jackal_pup_hurts_its_controller_when_dealt_damage() {
    let mut state = islands();
    let pup = put(&mut state, P0, "Jackal Pup", Zone::Battlefield);
    let source = put(&mut state, P1, "Monastery Swiftspear", Zone::Battlefield);
    damage(&mut state, source, pup, 3);
    settled(&mut state);
    assert_eq!(state.players[0].life, 17);
}

#[test]
fn knight_of_stromgald_strikes_first_pumps_and_resists_white() {
    let mut state = islands();
    let knight = put(&mut state, P0, "Knight of Stromgald", Zone::Battlefield);
    pool(
        &mut state,
        P0,
        &[ManaColor::B, ManaColor::B, ManaColor::B],
        0,
    );
    activate(&mut state, knight, 0, &[]);
    settled(&mut state);
    assert!(keyword(&state, knight, Keywords::FIRST_STRIKE));
    activate(&mut state, knight, 1, &[]);
    settled(&mut state);
    assert_eq!(power_toughness(&state, knight), (3, 1));

    let mut state = islands();
    let knight = put(&mut state, P1, "Knight of Stromgald", Zone::Battlefield);
    let plow = put(&mut state, P0, "Swords to Plowshares", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::W], 0);
    assert!(!castable(&mut state, plow), "no white spell can target it");
    assert_eq!(zone(&state, knight), Zone::Battlefield);
}

#[test]
fn mogg_fanatic_sacrifices_to_ping() {
    let mut state = islands();
    let fanatic = put(&mut state, P0, "Mogg Fanatic", Zone::Battlefield);
    activate(&mut state, fanatic, 0, &[Target::Player(P1)]);
    settled(&mut state);
    assert_eq!(zone(&state, fanatic), Zone::Graveyard);
    assert_eq!(state.players[1].life, 19);
}

#[test]
fn mystic_enforcer_grows_and_flies_with_threshold() {
    let mut state = islands();
    let enforcer = put(&mut state, P0, "Mystic Enforcer", Zone::Battlefield);
    assert_eq!(power_toughness(&state, enforcer), (3, 3));
    assert!(!keyword(&state, enforcer, Keywords::FLYING));
    for _ in 0..7 {
        put(&mut state, P0, "Island", Zone::Graveyard);
    }
    assert_eq!(power_toughness(&state, enforcer), (6, 6));
    assert!(keyword(&state, enforcer, Keywords::FLYING));
    let specter = put(&mut state, P1, "Hypnotic Specter", Zone::Battlefield);
    damage(&mut state, specter, enforcer, 3);
    assert_eq!(
        state.objects.get(enforcer).damage,
        0,
        "protection from black"
    );
}

#[test]
fn nantuko_shade_pumps_for_black() {
    let mut state = islands();
    let shade = put(&mut state, P0, "Nantuko Shade", Zone::Battlefield);
    pool(&mut state, P0, &[ManaColor::B, ManaColor::B], 0);
    activate(&mut state, shade, 0, &[]);
    settled(&mut state);
    activate(&mut state, shade, 0, &[]);
    settled(&mut state);
    assert_eq!(power_toughness(&state, shade), (4, 3));
}

#[test]
fn siege_gang_commander_makes_goblins_and_sacrifices_them() {
    let mut state = islands();
    let siege = put(&mut state, P0, "Siege-Gang Commander", Zone::Hand);
    enter(&mut state, siege);
    settled(&mut state);
    let tokens = controls(&state, P0, "Goblin Token");
    assert_eq!(tokens.len(), 3);
    pool(&mut state, P0, &[ManaColor::R], 1);
    activate(&mut state, siege, 0, &[Target::Player(P1)]);
    settle_with(&mut state, |_, decision| match decision {
        Decision::ChooseCostTargets { candidates, .. } => {
            assert!(candidates.contains(&siege), "it is a Goblin itself");
            Action::ChooseCostTarget(tokens[0])
        }
        other => first_answer(other),
    });
    assert_eq!(state.players[1].life, 18);
    assert_eq!(controls(&state, P0, "Goblin Token").len(), 2);
}

#[test]
fn skirk_prospector_sacrifices_a_goblin_for_red() {
    let mut state = islands();
    let prospector = put(&mut state, P0, "Skirk Prospector", Zone::Battlefield);
    state.objects.get_mut(prospector).summoning_sick = true;
    let token = put(&mut state, P0, "Goblin Token", Zone::Battlefield);
    next(&mut state);
    act(
        &mut state,
        Action::ActivateManaAbilityWithCostTarget(prospector, ManaColor::R, token),
    );
    assert_eq!(mana(&state, P0, ManaColor::R), 1);
    assert_eq!(zone(&state, token), Zone::Graveyard);
    next(&mut state);
    act(
        &mut state,
        Action::ActivateManaAbilityWithCostTarget(prospector, ManaColor::R, prospector),
    );
    assert_eq!(mana(&state, P0, ManaColor::R), 2);
    assert_eq!(zone(&state, prospector), Zone::Graveyard);
}

#[test]
fn terravore_counts_land_cards_in_all_graveyards() {
    let mut state = islands();
    let terravore = put(&mut state, P0, "Terravore", Zone::Battlefield);
    put(&mut state, P0, "Forest", Zone::Graveyard);
    put(&mut state, P1, "Wasteland", Zone::Graveyard);
    put(&mut state, P1, "Lightning Bolt", Zone::Graveyard);
    assert_eq!(power_toughness(&state, terravore), (2, 2));
    assert!(keyword(&state, terravore, Keywords::TRAMPLE));
}

#[test]
fn weathered_wayfarer_fetches_a_land_when_behind_on_lands() {
    let mut state = game(&["Island", "Wasteland", "Island"]);
    let wayfarer = put(&mut state, P0, "Weathered Wayfarer", Zone::Battlefield);
    pool(&mut state, P0, &[ManaColor::W], 0);
    assert!(!activatable(&mut state, wayfarer, 0), "not behind on lands");
    put(&mut state, P1, "Island", Zone::Battlefield);
    activate(&mut state, wayfarer, 0, &[]);
    settle_taking(&mut state);
    assert_eq!(state.players[0].hand.len(), 1);
    assert!(def(name_of(&state, state.players[0].hand[0])).is_land);
}

#[test]
fn wild_mongrel_discards_to_grow_and_change_color() {
    let mut state = islands();
    let mongrel = put(&mut state, P0, "Wild Mongrel", Zone::Battlefield);
    put(&mut state, P0, "Island", Zone::Hand);
    activate(&mut state, mongrel, 0, &[]);
    // WUBRG order: blue.
    settle_with(&mut state, |_, decision| match decision {
        Decision::ChooseEffectOption { .. } => Action::ChooseEffectOption(1),
        other => first_answer(other),
    });
    assert_eq!(power_toughness(&state, mongrel), (3, 3));
    let blue = mtg_kernel::card_def::mana_color_mask(ManaColor::U);
    assert_eq!(engine::object_color_mask(&state, mongrel), blue);
}

#[test]
fn wild_mongrels_later_color_overwrites_an_earlier_painters_servant() {
    let mut state = islands();
    let painter = put(&mut state, P1, "Painter's Servant", Zone::Battlefield);
    state.objects.get_mut(painter).v4.chosen_color = Some(ManaColor::R);
    let mongrel = put(&mut state, P0, "Wild Mongrel", Zone::Battlefield);
    let red = mtg_kernel::card_def::mana_color_mask(ManaColor::R);
    assert_ne!(
        engine::object_color_mask(&state, mongrel) & red,
        0,
        "painted"
    );
    put(&mut state, P0, "Island", Zone::Hand);
    activate(&mut state, mongrel, 0, &[]);
    settle_with(&mut state, |_, decision| match decision {
        Decision::ChooseEffectOption { .. } => Action::ChooseEffectOption(1),
        other => first_answer(other),
    });
    let blue = mtg_kernel::card_def::mana_color_mask(ManaColor::U);
    assert_eq!(engine::object_color_mask(&state, mongrel), blue, "613.7");
}

#[test]
fn withered_wretch_exiles_a_graveyard_card() {
    let mut state = islands();
    let wretch = put(&mut state, P0, "Withered Wretch", Zone::Battlefield);
    let card = put(&mut state, P1, "Lightning Bolt", Zone::Graveyard);
    pool(&mut state, P0, &[], 1);
    activate(&mut state, wretch, 0, &[Target::Object(card)]);
    settled(&mut state);
    assert_eq!(zone(&state, card), Zone::Exile);
}
