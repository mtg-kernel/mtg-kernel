//! Eternal wave E5b: native rules tests for the cards that complete Legacy
//! Boros Energy, Eldrazi, Tron, Beanstalk Control and the Azorius, Jeskai
//! and Esper tempo and control lists.
#![cfg(feature = "eternal-fixtures")]

use mtg_kernel::card_def::{
    card_id_by_name, CardCapability, CardDef, CardType, Keywords, Subtype, Supertype, TargetSpec,
    CARD_DEFS,
};
use mtg_kernel::engine::{self, Action, CastMode, Decision};
use mtg_kernel::eternal_cards_v1::energy;
use mtg_kernel::event::{self, CommittedEvent, ProposedEvent};
use mtg_kernel::ids::{ObjectId, PlayerId};
use mtg_kernel::mana::ManaColor;
use mtg_kernel::state::{GameObject, GameState, ObjectStateV4, StackItemKind, Step, Target, Zone};

#[path = "eternal_legacy_e5b_v1/effective_colors.rs"]
mod effective_colors;
#[path = "eternal_legacy_e5b_v1/etali_stifle.rs"]
mod etali_stifle;

const P0: PlayerId = PlayerId::P0;
const P1: PlayerId = PlayerId::P1;

const E5B_CARDS: [&str; 35] = [
    "Plateau",
    "Savannah",
    "Scrubland",
    "Snow-Covered Plains",
    "Arid Mesa",
    "Windswept Heath",
    "Goblin Bombardment",
    "Up the Beanstalk",
    "Stifle",
    "Consign to Memory",
    "Galvanic Discharge",
    "Wrath of the Skies",
    "Terminus",
    "Leyline Binding",
    "Static Prison",
    "Phelia, Exuberant Shepherd",
    "Quantum Riddler",
    "Guide of Souls",
    "Ocelot Pride",
    "Ajani, Nacatl Pariah",
    "Amped Raptor",
    "Phlage, Titan of Fire's Fury",
    "Sand Scout",
    "Voice of Victory",
    "Lazotep Quarry",
    "Thought-Knot Seer",
    "Reality Smasher",
    "It That Heralds the End",
    "Eldrazi Linebreaker",
    "Wastescape Battlemage",
    "Eldrazi Temple",
    "Eye of Ugin",
    "Abundant Countryside",
    "Petrified Hamlet",
    "Eldrazi Confluence",
];

const E5B_TOKENS: [&str; 6] = [
    "Cat Warrior Token",
    "Cat Token",
    "Warrior Token",
    "Sand Warrior Token",
    "Shapeshifter Token",
    "Eldrazi Scion Token",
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
        0x4535_4221_0001,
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

/// A tapped land: on the battlefield but no mana source this turn.
fn put_tapped(state: &mut GameState, player: PlayerId, name: &str) -> ObjectId {
    let land = put(state, player, name, Zone::Battlefield);
    state.objects.get_mut(land).tapped = true;
    land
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

/// The newest stack item, if it is a triggered ability.
fn top_trigger(state: &GameState) -> Option<Target> {
    state
        .stack
        .last()
        .filter(|item| item.kind == StackItemKind::TriggeredAbility)
        .map(|item| Target::StackItem(item.v4.stack_item_id))
}

fn hand_contains(state: &GameState, player: PlayerId, object: ObjectId) -> bool {
    state.players[player.index()].hand.contains(&object)
}

// ---- Characteristics -----------------------------------------------------------

#[test]
fn e5b_cards_are_full_with_their_printed_characteristics() {
    for name in E5B_CARDS {
        assert_eq!(def(name).capability, CardCapability::Full, "{name}");
        assert!(!def(name).is_token, "{name}");
    }
    for name in E5B_TOKENS {
        assert_eq!(def(name).capability, CardCapability::Full, "{name}");
        assert!(def(name).is_token, "{name}");
    }
    for (name, subtypes) in [
        ("Plateau", [Subtype::Mountain, Subtype::Plains]),
        ("Savannah", [Subtype::Forest, Subtype::Plains]),
        ("Scrubland", [Subtype::Plains, Subtype::Swamp]),
    ] {
        assert!(def(name).is_land, "{name}");
        assert_eq!(def(name).subtypes, &subtypes, "{name}");
        assert!(!def(name).enters_battlefield_tapped, "{name}");
    }
    let snow = def("Snow-Covered Plains");
    assert_eq!(snow.subtypes, &[Subtype::Plains]);
    assert!(snow.supertypes.contains(&Supertype::Basic));
    assert!(snow.supertypes.contains(&Supertype::Snow));
    assert_eq!(def("Stifle").target_spec, TargetSpec::StackAbility);
    for fetch in ["Arid Mesa", "Windswept Heath"] {
        assert_eq!(def(fetch).activated_abilities.len(), 1, "{fetch}");
    }
    let ajani = def("Ajani, Nacatl Pariah");
    assert_eq!(ajani.subtypes, &[Subtype::Cat, Subtype::Warrior]);
    assert_eq!(ajani.supertypes, &[Supertype::Legendary]);
    assert_eq!((ajani.power, ajani.toughness), (Some(1), Some(2)));
    let back = ajani.transform_face.as_ref().expect("back face");
    assert_eq!(back.name, "Ajani, Nacatl Avenger");
    assert_eq!(back.types, &[CardType::Planeswalker]);
    assert_eq!(back.subtypes, &[Subtype::Ajani]);
    assert_eq!(ajani.starting_loyalty, Some(3));
    assert_eq!(ajani.activated_abilities.len(), 3);
    assert!(def("Amped Raptor").keywords.has(Keywords::FIRST_STRIKE));
    let ocelot = def("Ocelot Pride");
    assert!(ocelot.keywords.has(Keywords::FIRST_STRIKE) && ocelot.keywords.has(Keywords::LIFELINK));
    assert!(def("Phelia, Exuberant Shepherd")
        .keywords
        .has(Keywords::FLASH));
    assert!(def("Leyline Binding").keywords.has(Keywords::FLASH));
    let riddler = def("Quantum Riddler");
    assert!(riddler.keywords.has(Keywords::FLYING));
    assert_eq!(riddler.subtypes, &[Subtype::Sphinx]);
    assert!(riddler.alt_cost.is_some(), "warp");
    let smasher = def("Reality Smasher");
    assert!(smasher.keywords.has(Keywords::TRAMPLE) && smasher.keywords.has(Keywords::HASTE));
    assert!(smasher.colors.is_empty());
    assert!(def("Eldrazi Linebreaker").keywords.has(Keywords::TRAMPLE));
    assert!(def("Eldrazi Linebreaker").colors.is_empty(), "devoid");
    assert_eq!(def("Thought-Knot Seer").mana_value, 4);
    assert_eq!(def("Thought-Knot Seer").cost.generic, 3);
    assert_eq!(
        def("Voice of Victory").subtypes,
        &[Subtype::Human, Subtype::Bard]
    );
    assert_eq!(
        def("Sand Warrior Token").subtypes,
        &[Subtype::Sand, Subtype::Warrior]
    );
    assert_eq!(
        def("Eldrazi Scion Token").subtypes,
        &[Subtype::Eldrazi, Subtype::Scion]
    );
    assert!(def("Shapeshifter Token").changeling);
    assert!(def("Eldrazi Scion Token").mana_ability_def.is_some());
    for name in ["Bard", "Sphinx", "Sand", "Scion"] {
        let subtype = match name {
            "Bard" => Subtype::Bard,
            "Sphinx" => Subtype::Sphinx,
            "Sand" => Subtype::Sand,
            _ => Subtype::Scion,
        };
        assert!(subtype.is_creature_type(), "{name}");
    }
    assert_eq!(def("Lazotep Quarry").subtypes, &[Subtype::Desert]);
    assert_eq!(def("Lazotep Quarry").additional_mana_abilities.len(), 1);
    assert_eq!(def("Eye of Ugin").supertypes, &[Supertype::Legendary]);
    assert!(def("Phlage, Titan of Fire's Fury").escape.is_some());
    assert!(def("Wastescape Battlemage").kicker_cost.is_some());
    assert!(def("Wastescape Battlemage").alt_cost.is_some());
    let confluence = def("Eldrazi Confluence");
    assert!(confluence.mode2.is_some() && confluence.mode3.is_some());
    assert_eq!(confluence.additional_modes.len(), 7);
    assert_eq!(def("Wrath of the Skies").cost.x_count, 1);
}

// ---- Lands ---------------------------------------------------------------------

#[test]
fn new_duals_and_snow_covered_plains_tap_for_their_colors() {
    for (name, colors) in [
        ("Plateau", vec![ManaColor::R, ManaColor::W]),
        ("Savannah", vec![ManaColor::G, ManaColor::W]),
        ("Scrubland", vec![ManaColor::W, ManaColor::B]),
        ("Snow-Covered Plains", vec![ManaColor::W]),
    ] {
        let single = colors.len() == 1;
        for color in colors {
            let mut state = islands();
            let land = put(&mut state, P0, name, Zone::Battlefield);
            next(&mut state);
            act(
                &mut state,
                if single {
                    Action::ActivateManaAbility(land)
                } else {
                    Action::ActivateManaAbilityChoice(land, color)
                },
            );
            assert_eq!(
                state.players[0].mana_pool[color.pool_index()],
                1,
                "{name} {color:?}"
            );
            assert!(state.objects.get(land).tapped, "{name}");
        }
    }
    let mut state = islands();
    let plateau = put(&mut state, P0, "Plateau", Zone::Battlefield);
    for subtype in [Subtype::Mountain, Subtype::Plains] {
        assert!(engine::has_effective_subtype(&state, plateau, subtype));
    }
}

#[test]
fn arid_mesa_and_windswept_heath_fetch_either_land_type() {
    for (fetch, finds, misses) in [
        ("Arid Mesa", ["Mountain", "Plateau"], "Island"),
        ("Windswept Heath", ["Savannah", "Plains"], "Swamp"),
    ] {
        let mut state = game(&[finds[0], misses, finds[1]]);
        let library = state.players[0].library.clone();
        let land = put(&mut state, P0, fetch, Zone::Battlefield);
        activate(&mut state, land, 0, &[]);
        next(&mut state);
        assert_eq!(zone(&state, land), Zone::Graveyard, "{fetch}");
        assert_eq!(state.players[0].life, 19, "{fetch}");
        match settle(&mut state) {
            Some(Decision::ChooseEffectTargets { legal_targets, .. }) => {
                assert_eq!(legal_targets.len(), 2, "{fetch}");
                assert!(
                    legal_targets.contains(&Target::Object(library[0])),
                    "{fetch}"
                );
                assert!(
                    legal_targets.contains(&Target::Object(library[2])),
                    "{fetch}"
                );
                act(
                    &mut state,
                    Action::ChooseEffectTarget(Target::Object(library[2])),
                );
            }
            other => panic!("{fetch}: expected the search, got {other:?}"),
        }
        settle_first(&mut state);
        assert_eq!(zone(&state, library[2]), Zone::Battlefield, "{fetch}");
        assert!(!state.objects.get(library[2]).tapped, "{fetch}");
    }
}

#[test]
fn abundant_countryside_adds_any_color_only_for_creature_spells_and_makes_shapeshifters() {
    let mut state = islands();
    let countryside = put(&mut state, P0, "Abundant Countryside", Zone::Battlefield);
    let elves = put(&mut state, P0, "Llanowar Elves", Zone::Hand);
    let bolt = put(&mut state, P0, "Lightning Bolt", Zone::Hand);
    assert!(
        castable(&mut state, elves),
        "creature spell mana of any color"
    );
    assert!(!castable(&mut state, bolt), "not for a noncreature spell");
    next(&mut state);
    act(
        &mut state,
        Action::ActivateManaAbilityChoice(countryside, ManaColor::C),
    );
    assert_eq!(state.players[0].mana_pool[ManaColor::C.pool_index()], 1);

    let mut state = islands();
    let countryside = put(&mut state, P0, "Abundant Countryside", Zone::Battlefield);
    pool(&mut state, P0, &[], 6);
    activate(&mut state, countryside, 0, &[]);
    settled(&mut state);
    let tokens = named(&state, P0, "Shapeshifter Token");
    assert_eq!(tokens.len(), 1);
    assert_eq!(power_toughness(&state, tokens[0]), (1, 1));
    for subtype in [Subtype::Cat, Subtype::Eldrazi, Subtype::Warrior] {
        assert!(engine::has_effective_subtype(&state, tokens[0], subtype));
    }
}

#[test]
fn eldrazi_temple_pays_two_for_colorless_eldrazi_spells_only() {
    let mut state = islands();
    let temple = put(&mut state, P0, "Eldrazi Temple", Zone::Battlefield);
    let seer = put(&mut state, P0, "Thought-Knot Seer", Zone::Hand);
    let binding = put(&mut state, P0, "Leyline Binding", Zone::Hand);
    pool(&mut state, P0, &[], 1);
    assert!(!castable(&mut state, seer), "three of {{3}}{{C}}");
    pool(&mut state, P0, &[], 1);
    assert!(
        castable(&mut state, seer),
        "the Temple pays two of {{3}}{{C}}"
    );
    pool(&mut state, P0, &[ManaColor::W], 1);
    assert!(
        !castable(&mut state, binding),
        "the Temple pays one of {{5}}{{W}}"
    );
    let before = state.players[0].mana_pool[ManaColor::C.pool_index()];
    next(&mut state);
    act(&mut state, Action::ActivateManaAbility(temple));
    assert_eq!(
        state.players[0].mana_pool[ManaColor::C.pool_index()],
        before + 1
    );
}

#[test]
fn ordinary_and_wide_ballista_keep_sol_ring_mana_unrestricted_after_a_temple_tap() {
    for (green, x) in [(1, 2), (255, 129)] {
        let mut state = islands();
        let forest = put(&mut state, P0, "Forest", Zone::Battlefield);
        let temple = put(&mut state, P0, "Eldrazi Temple", Zone::Battlefield);
        let ring = put(&mut state, P0, "Sol Ring", Zone::Battlefield);
        let ballista = put(&mut state, P0, "Walking Ballista", Zone::Hand);
        // Ballista is not Eldrazi. Forest and Temple pay one each, then
        // one of Sol Ring's two units pays the last generic.
        state.players[0].mana_pool[ManaColor::G.pool_index()] = green;
        cast(&mut state, ballista, &[]);
        assert!(
            matches!(next(&mut state), Decision::ChooseEffectOption { option_count, .. } if option_count == x + 1)
        );
        act(&mut state, Action::ChooseEffectOption(x));
        assert!(matches!(next(&mut state), Decision::CastSpellOrPass { .. }));
        assert_eq!(state.stack.last().unwrap().v4.x_value, x);
        let record = state
            .eternal_v1
            .as_ref()
            .unwrap()
            .vintage
            .cast_mana
            .iter()
            .find(|record| record.spell.object == ballista)
            .unwrap();
        assert_eq!(record.total, 2 * x);
        for source in [forest, temple, ring] {
            assert!(state.objects.get(source).tapped);
        }
        assert_eq!(state.players[0].mana_pool, [0, 0, 0, 0, 0, 1]);
        assert!(state.players[0].restricted_mana_pool.0.is_empty());
        settled(&mut state);
        assert_eq!(zone(&state, ballista), Zone::Battlefield);
    }
}

#[test]
fn thought_knot_seer_keeps_only_the_last_double_taps_spare_unit() {
    use mtg_kernel::card_def::ManaSpendRestrictionDef;
    for temple_first in [false, true] {
        let mut state = islands();
        let mut names = ["Sol Ring", "Eldrazi Temple"];
        if temple_first {
            names.reverse();
        }
        let [first, last] = names.map(|name| put(&mut state, P0, name, Zone::Battlefield));
        let seer = put(&mut state, P0, "Thought-Knot Seer", Zone::Hand);
        // The first double pays the colorless pip and one generic. The
        // green pays another generic. Only the second double leaves mana.
        pool(&mut state, P0, &[ManaColor::G], 0);
        cast(&mut state, seer, &[]);
        assert!(matches!(next(&mut state), Decision::CastSpellOrPass { .. }));
        assert!(state.objects.get(first).tapped && state.objects.get(last).tapped);
        let seat = &state.players[0];
        assert_eq!(seat.mana_pool, [0, 0, 0, 0, 0, u8::from(temple_first)]);
        assert_eq!(
            seat.restricted_mana_pool.0.len(),
            usize::from(!temple_first)
        );
        if !temple_first {
            let unit = &seat.restricted_mana_pool.0[0];
            assert_eq!(unit.source.object, last);
            assert_eq!(
                unit.source.zone_change_count,
                state.objects.get(last).zone_change_count
            );
            assert_eq!(unit.color, ManaColor::C);
            assert_eq!(
                unit.restriction,
                ManaSpendRestrictionDef::ColorlessEldraziSpellV1
            );
        }
    }
}

#[test]
fn eye_of_ugin_discounts_colorless_eldrazi_and_finds_colorless_creatures() {
    let mut state = game(&["Island", "Reality Smasher", "Lightning Bolt"]);
    let smasher = state.players[0].library[1];
    let eye = put(&mut state, P0, "Eye of Ugin", Zone::Battlefield);
    let seer = put(&mut state, P0, "Thought-Knot Seer", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::C], 1);
    assert!(castable(&mut state, seer), "{{3}}{{C}} less {{2}}");
    state.players[0].mana_pool = [0; 6];
    pool(&mut state, P0, &[], 7);
    activate(&mut state, eye, 0, &[]);
    match settle(&mut state) {
        Some(Decision::ChooseEffectTargets { legal_targets, .. }) => {
            assert_eq!(legal_targets, vec![Target::Object(smasher)]);
            act(
                &mut state,
                Action::ChooseEffectTarget(Target::Object(smasher)),
            );
        }
        other => panic!("expected the search, got {other:?}"),
    }
    settle_first(&mut state);
    assert!(hand_contains(&state, P0, smasher));
    assert!(state.objects.get(eye).tapped);
}

fn paid_eye_search(state: &mut GameState, player: PlayerId) -> ObjectId {
    let eye = put(state, player, "Eye of Ugin", Zone::Battlefield);
    pool(state, player, &[], 7);
    activate(state, eye, 0, &[]);
    assert!(matches!(next(state), Decision::CastSpellOrPass { .. }));
    assert!(state.objects.get(eye).tapped);
    eye
}

#[test]
fn eye_of_ugin_uses_library_colors_at_resolution() {
    use super::eternal_vintage_e4b_v1::library_search_colors;
    library_search_colors::check(
        paid_eye_search,
        library_search_colors::Matches {
            printed: &["Reality Smasher"],
            colorless: &["Reality Smasher", "Wild Mongrel"],
            blue: &[],
        },
    );
}

#[test]
fn eye_of_ugin_offers_each_grist_in_library_order_under_lattice() {
    const GRIST: &str = "Grist, the Hunger Tide";
    let mut state = game(&[GRIST, "Island", "Wild Mongrel", GRIST]);
    // Same-name ties use library position, even when arena IDs run the other way.
    state.players[0].library.swap(0, 3);
    let library = &state.players[0].library;
    let expected = [library[0], library[3], library[2]];
    let lattice = put(&mut state, P1, "Mycosynth Lattice", Zone::Hand);
    event::propose_and_commit(
        &mut state,
        ProposedEvent::zone_change(lattice, Zone::Battlefield),
    );
    settled(&mut state);
    paid_eye_search(&mut state, P0);
    let prompt = settle(&mut state).expect("Eye of Ugin search");
    let Decision::ChooseEffectTargets { legal_targets, .. } = &prompt else {
        panic!("expected a search, got {prompt:?}");
    };
    assert_eq!(*legal_targets, expected.map(Target::Object));
    super::eternal_vintage_e4b_v1::library_search_colors::check_answers(
        &state, P0, &expected, &prompt,
    );
}

#[test]
fn lazotep_quarry_sacrifices_a_creature_for_any_color() {
    let mut state = islands();
    let quarry = put(&mut state, P0, "Lazotep Quarry", Zone::Battlefield);
    let elves = put(&mut state, P0, "Llanowar Elves", Zone::Battlefield);
    next(&mut state);
    act(
        &mut state,
        Action::ActivateManaAbilityWithCostTarget(quarry, ManaColor::R, elves),
    );
    assert_eq!(zone(&state, elves), Zone::Graveyard);
    assert_eq!(state.players[0].mana_pool[ManaColor::R.pool_index()], 1);
    assert!(state.objects.get(quarry).tapped);
}

#[test]
fn lazotep_quarry_makes_a_four_four_black_zombie_copy() {
    let mut state = islands();
    let quarry = put(&mut state, P0, "Lazotep Quarry", Zone::Battlefield);
    let seer = put(&mut state, P0, "Thought-Knot Seer", Zone::Graveyard);
    pool(&mut state, P0, &[], 6);
    activate(&mut state, quarry, 0, &[Target::Object(seer)]);
    settle_first(&mut state);
    assert_eq!(zone(&state, quarry), Zone::Graveyard, "sacrificed a Desert");
    assert_eq!(zone(&state, seer), Zone::Exile);
    assert_eq!(
        state.players[0].mana_pool[ManaColor::C.pool_index()],
        0,
        "X was its mana value 4, plus 2"
    );
    let copies = named(&state, P0, "Thought-Knot Seer");
    assert_eq!(copies.len(), 1);
    let copy = copies[0];
    assert!(state.objects.get(copy).v4.is_token);
    assert_eq!(power_toughness(&state, copy), (4, 4));
    assert!(engine::has_effective_subtype(&state, copy, Subtype::Zombie));
    assert!(!engine::has_effective_subtype(
        &state,
        copy,
        Subtype::Eldrazi
    ));
}

#[test]
fn petrified_hamlet_names_a_land_whose_abilities_stop_and_which_taps_for_colorless() {
    let mut state = islands();
    let mesa = put(&mut state, P1, "Arid Mesa", Zone::Battlefield);
    let hamlet = put(&mut state, P0, "Petrified Hamlet", Zone::Hand);
    next(&mut state);
    act(&mut state, Action::PlayLand(hamlet));
    let options = mtg_kernel::eternal_legacy_e5b_v1::hamlet_name_options();
    let mesa_option = options
        .iter()
        .position(|&card_def| card_def == id("Arid Mesa"))
        .unwrap() as u16;
    settle_with(&mut state, |_, decision| match decision {
        Decision::ChooseEffectOption { option_count, .. } => {
            let menu = mtg_kernel::eternal_legacy_e5b_v1::hamlet_menu();
            assert_eq!(usize::from(option_count), menu.len());
            Action::ChooseEffectOption(mesa_option)
        }
        other => first_answer(other),
    });
    assert_eq!(
        mtg_kernel::eternal_legacy_e5b_v1::hamlet_name(&state, hamlet),
        Some(id("Arid Mesa"))
    );
    state.active_player = P1;
    state.priority_player = P1;
    let (_, abilities) = priority(&mut state);
    assert!(!abilities.contains(&(mesa, 0)), "the fetch is shut off");
    act(&mut state, Action::ActivateManaAbility(mesa));
    assert_eq!(state.players[1].mana_pool[ManaColor::C.pool_index()], 1);
}

// ---- Goblin Bombardment ----------------------------------------------------------

#[test]
fn goblin_bombardment_sacrifices_a_creature_to_deal_one_damage() {
    let mut state = islands();
    let bombardment = put(&mut state, P0, "Goblin Bombardment", Zone::Battlefield);
    assert!(
        !activatable(&mut state, bombardment, 0),
        "no creature to sacrifice"
    );
    let elves = put(&mut state, P0, "Llanowar Elves", Zone::Battlefield);
    act(&mut state, Action::ActivateAbility(bombardment, 0));
    loop {
        match next(&mut state) {
            Decision::ChooseTargets { legal_targets, .. } => {
                assert!(legal_targets.contains(&Target::Player(P1)));
                act(&mut state, Action::ChooseTarget(Target::Player(P1)));
            }
            Decision::ChooseCostTargets { candidates, .. } => {
                assert_eq!(candidates, vec![elves]);
                act(&mut state, Action::ChooseCostTarget(elves));
            }
            _ => break,
        }
    }
    assert_eq!(zone(&state, elves), Zone::Graveyard, "sacrificed as a cost");
    settled(&mut state);
    assert_eq!(state.players[1].life, 19);
    assert_eq!(zone(&state, bombardment), Zone::Battlefield);
}

// ---- Up the Beanstalk -------------------------------------------------------------

#[test]
fn up_the_beanstalk_draws_on_entry_and_for_spells_with_mana_value_five_or_more() {
    let mut state = islands();
    let beanstalk = put(&mut state, P0, "Up the Beanstalk", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::G], 1);
    let hand = state.players[0].hand.len();
    cast(&mut state, beanstalk, &[]);
    settled(&mut state);
    assert_eq!(zone(&state, beanstalk), Zone::Battlefield);
    assert_eq!(state.players[0].hand.len(), hand, "cast one, drew one");

    let hand = state.players[0].hand.len();
    let small = put(&mut state, P0, "Lightning Bolt", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::R], 0);
    cast(&mut state, small, &[Target::Player(P1)]);
    settled(&mut state);
    assert_eq!(
        state.players[0].hand.len(),
        hand,
        "mana value 1 draws nothing"
    );

    let big = put(&mut state, P0, "Gurmag Angler", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::B], 6);
    let hand = state.players[0].hand.len();
    cast(&mut state, big, &[]);
    settle_first(&mut state);
    assert_eq!(state.players[0].hand.len(), hand, "cast one, drew one");
}

// ---- Stifle and Consign to Memory -------------------------------------------------

#[test]
fn stifle_counters_a_triggered_ability() {
    let mut state = islands();
    let beanstalk = put(&mut state, P0, "Up the Beanstalk", Zone::Hand);
    let stifle = put(&mut state, P0, "Stifle", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::G, ManaColor::U], 1);
    cast(&mut state, beanstalk, &[]);
    pass_until(&mut state, |state| top_trigger(state).is_some());
    let trigger = top_trigger(&state).unwrap();
    let hand = state.players[0].hand.len();
    cast(&mut state, stifle, &[trigger]);
    settled(&mut state);
    assert_eq!(zone(&state, stifle), Zone::Graveyard);
    assert_eq!(
        state.players[0].hand.len(),
        hand - 1,
        "the entry draw was countered"
    );
    assert!(state.stack.is_empty());
}

#[test]
fn stifle_counters_an_activated_ability_but_not_a_spell() {
    let mut state = islands();
    let fetch = put(&mut state, P0, "Arid Mesa", Zone::Battlefield);
    let mountain = put(&mut state, P0, "Mountain", Zone::Library);
    let stifle = put(&mut state, P1, "Stifle", Zone::Hand);
    activate(&mut state, fetch, 0, &[]);
    assert!(matches!(
        next(&mut state),
        Decision::CastSpellOrPass { player: P0, .. }
    ));
    act(&mut state, Action::Pass);
    assert!(matches!(
        next(&mut state),
        Decision::CastSpellOrPass { player: P1, .. }
    ));
    let ability = state
        .stack
        .last()
        .map(|item| Target::StackItem(item.v4.stack_item_id))
        .unwrap();
    pool(&mut state, P1, &[ManaColor::U], 0);
    cast(&mut state, stifle, &[ability]);
    settled(&mut state);
    assert_eq!(zone(&state, fetch), Zone::Graveyard, "the cost was paid");
    assert_eq!(
        zone(&state, mountain),
        Zone::Library,
        "the search was countered"
    );

    let mut state = islands();
    let bolt = put(&mut state, P0, "Lightning Bolt", Zone::Hand);
    let stifle = put(&mut state, P0, "Stifle", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::R, ManaColor::U], 0);
    cast(&mut state, bolt, &[Target::Player(P1)]);
    assert!(!castable(&mut state, stifle), "no ability to target");
}

/// Casts Consign to Memory at `target` without replicating it.
fn cast_consign(state: &mut GameState, consign: ObjectId, target: Target) {
    cast(state, consign, &[target]);
    if let Decision::ChooseEffectOption { .. } = next(state) {
        act(state, Action::ChooseEffectOption(0));
    }
}

#[test]
fn consign_to_memory_counters_a_triggered_ability() {
    let mut state = islands();
    let beanstalk = put(&mut state, P0, "Up the Beanstalk", Zone::Hand);
    let consign = put(&mut state, P0, "Consign to Memory", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::G, ManaColor::U], 1);
    cast(&mut state, beanstalk, &[]);
    pass_until(&mut state, |state| top_trigger(state).is_some());
    let trigger = top_trigger(&state).unwrap();
    let hand = state.players[0].hand.len();
    cast_consign(&mut state, consign, trigger);
    settled(&mut state);
    assert_eq!(zone(&state, consign), Zone::Graveyard);
    assert_eq!(state.players[0].hand.len(), hand - 1, "no entry draw");
}

#[test]
fn consign_to_memory_counters_a_colorless_spell_but_not_a_colored_one() {
    let mut state = islands();
    state.priority_player = P1;
    let seer = put(&mut state, P1, "Thought-Knot Seer", Zone::Hand);
    let consign = put(&mut state, P0, "Consign to Memory", Zone::Hand);
    pool(&mut state, P1, &[ManaColor::C], 3);
    state.active_player = P1;
    state.step = Step::Main1;
    cast(&mut state, seer, &[]);
    assert!(matches!(
        next(&mut state),
        Decision::CastSpellOrPass { player: P1, .. }
    ));
    act(&mut state, Action::Pass);
    pool(&mut state, P0, &[ManaColor::U], 0);
    cast_consign(&mut state, consign, Target::Object(seer));
    settle_first(&mut state);
    assert_eq!(zone(&state, seer), Zone::Graveyard, "countered");

    let mut state = islands();
    let bolt = put(&mut state, P0, "Lightning Bolt", Zone::Hand);
    let consign = put(&mut state, P0, "Consign to Memory", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::R, ManaColor::U], 0);
    cast(&mut state, bolt, &[Target::Player(P1)]);
    assert!(
        !castable(&mut state, consign),
        "a red spell is not a target"
    );
}

/// Replicated once, Consign to Memory and its copy both target a colorless
/// spell: the copy counters it and the original then has no legal target.
#[test]
fn replicated_consign_to_memory_counters_a_colorless_spell() {
    let mut state = islands();
    let bauble = put(&mut state, P0, "Vexing Bauble", Zone::Hand);
    let consign = put(&mut state, P0, "Consign to Memory", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::U], 2);
    cast(&mut state, bauble, &[]);
    cast(&mut state, consign, &[Target::Object(bauble)]);
    match next(&mut state) {
        Decision::ChooseEffectOption { option_count, .. } => {
            assert_eq!(option_count, 2, "replicate zero or one time");
            act(&mut state, Action::ChooseEffectOption(1));
        }
        other => panic!("expected the replicate count, got {other:?}"),
    }
    settle_first(&mut state);
    assert_eq!(zone(&state, bauble), Zone::Graveyard, "countered");
    assert_eq!(zone(&state, consign), Zone::Graveyard);
    assert!(state.stack.is_empty());
    assert_eq!(state.players[0].mana_pool, [0; 6], "paid {{U}} and {{1}}");
}

// ---- Energy spells ------------------------------------------------------------------

#[test]
fn galvanic_discharge_gets_three_energy_and_pays_any_amount_as_damage() {
    for (paid, survives) in [(3_u16, false), (1, true)] {
        let mut state = islands();
        let flamebreather = put(&mut state, P1, "Kessig Flamebreather", Zone::Battlefield);
        let discharge = put(&mut state, P0, "Galvanic Discharge", Zone::Hand);
        pool(&mut state, P0, &[ManaColor::R], 0);
        cast(&mut state, discharge, &[Target::Object(flamebreather)]);
        settle_with(&mut state, |_, decision| match decision {
            Decision::ChooseEffectOption { option_count, .. } => {
                assert_eq!(option_count, 4, "pay 0 to 3");
                Action::ChooseEffectOption(paid)
            }
            other => first_answer(other),
        });
        assert_eq!(
            zone(&state, flamebreather) == Zone::Battlefield,
            survives,
            "paid {paid}"
        );
        assert_eq!(energy(&state, P0), 3 - u32::from(paid));
    }
}

#[test]
fn wrath_of_the_skies_destroys_by_mana_value_up_to_the_energy_paid() {
    let mut state = islands();
    let elves = put(&mut state, P1, "Llanowar Elves", Zone::Battlefield);
    let angler = put(&mut state, P1, "Gurmag Angler", Zone::Battlefield);
    let beanstalk = put(&mut state, P1, "Up the Beanstalk", Zone::Battlefield);
    let wrath = put(&mut state, P0, "Wrath of the Skies", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::W, ManaColor::W], 2);
    assert!(castable(&mut state, wrath));
    act(&mut state, Action::CastSpell(wrath));
    // X = 2, then pay both energy.
    settle_with(&mut state, |_, decision| match decision {
        Decision::ChooseEffectOption { option_count, .. } => {
            Action::ChooseEffectOption(option_count - 1)
        }
        other => first_answer(other),
    });
    assert_eq!(zone(&state, elves), Zone::Graveyard);
    assert_eq!(zone(&state, beanstalk), Zone::Graveyard, "an enchantment");
    assert_eq!(zone(&state, angler), Zone::Battlefield, "mana value 7");
    assert_eq!(energy(&state, P0), 0);
}

// ---- Terminus and miracle -----------------------------------------------------------

#[test]
fn terminus_puts_every_creature_on_the_bottom_in_its_owners_order() {
    let mut state = islands();
    let first = put(&mut state, P0, "Llanowar Elves", Zone::Battlefield);
    let second = put(&mut state, P0, "Kessig Flamebreather", Zone::Battlefield);
    let theirs = put(&mut state, P1, "Gurmag Angler", Zone::Battlefield);
    let terminus = put(&mut state, P0, "Terminus", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::W, ManaColor::W], 4);
    cast(&mut state, terminus, &[]);
    let mut order = vec![second, first];
    settle_with(&mut state, |_, decision| match decision {
        Decision::ChooseEffectTargets { legal_targets, .. } => {
            let pick = order.remove(0);
            assert!(legal_targets.contains(&Target::Object(pick)));
            Action::ChooseEffectTarget(Target::Object(pick))
        }
        other => first_answer(other),
    });
    for creature in [first, second, theirs] {
        assert_eq!(zone(&state, creature), Zone::Library);
    }
    let library = &state.players[0].library;
    assert_eq!(&library[library.len() - 2..], &[second, first]);
    assert_eq!(*state.players[1].library.last().unwrap(), theirs);
}

#[test]
fn terminus_miracle_reveals_the_first_draw_and_casts_for_white() {
    let mut state = islands();
    // P0 draws Terminus as the first card of their next turn.
    let terminus = put(&mut state, P0, "Terminus", Zone::Library);
    let plains = put(&mut state, P0, "Plains", Zone::Battlefield);
    let elves = put(&mut state, P1, "Llanowar Elves", Zone::Battlefield);
    run_until(
        &mut state,
        |state| hand_contains(state, P0, terminus),
        |_, _| None,
    );
    // The reveal is offered to P0 before anything else happens.
    let decision = next(&mut state);
    assert!(
        matches!(
            decision,
            Decision::ChooseEffectOption {
                player: P0,
                source,
                option_count: 2,
            } if source == terminus
        ),
        "{decision:?} offers {:?}",
        state.eternal_v1.as_ref().map(|eternal| &eternal.e5b)
    );
    act(&mut state, Action::ChooseEffectOption(1));
    let after = next(&mut state);
    assert!(
        state.stack.iter().any(|item| item.source == terminus),
        "after the reveal: {after:?}
stack {:?}
pending {:?}
e5b {:?}",
        state.stack,
        state.engine.pending_triggers,
        state.eternal_v1.as_ref().map(|eternal| &eternal.e5b)
    );
    // The miracle trigger offers the cast for {W}.
    let mut offered = false;
    settle_with(&mut state, |_, decision| match decision {
        Decision::ChooseEffectOption {
            player,
            option_count,
            ..
        } => {
            assert_eq!((player, option_count), (P0, 2), "cast or decline");
            offered = true;
            Action::ChooseEffectOption(0)
        }
        Decision::ChooseEffectTargets { legal_targets, .. }
            if legal_targets == vec![Target::Object(terminus)] =>
        {
            Action::ChooseEffectTarget(Target::Object(terminus))
        }
        other => first_answer(other),
    });
    assert!(
        offered,
        "no cast offered; Terminus in {:?}, stack {:?}",
        zone(&state, terminus),
        state.stack
    );
    assert_eq!(zone(&state, elves), Zone::Library);
    assert_eq!(zone(&state, terminus), Zone::Graveyard);
    assert!(state.objects.get(plains).tapped, "paid {{W}}");
}

#[test]
fn a_miracle_card_that_is_not_the_first_draw_is_not_offered() {
    let mut state = game(&["Island", "Terminus", "Island"]);
    let terminus = state.players[0].library[1];
    state.active_player = P1;
    state.priority_player = P1;
    event::propose_and_commit(&mut state, ProposedEvent::draw(P0));
    event::propose_and_commit(&mut state, ProposedEvent::draw(P0));
    assert!(hand_contains(&state, P0, terminus));
    settled(&mut state);
}

/// Answers the pending dredge choice by dredging `card`, then returns the
/// next decision.
fn dredge_instead(state: &mut GameState, card: ObjectId) -> Decision {
    match settle(state) {
        Some(Decision::ChooseEffectTargets { legal_targets, .. })
            if legal_targets.contains(&Target::Object(card)) =>
        {
            act(state, Action::ChooseEffectTarget(Target::Object(card)));
        }
        other => panic!("expected a dredge choice, got {other:?}"),
    }
    loop {
        match next(state) {
            Decision::ChooseEffectTargets {
                can_finish: true, ..
            } => act(state, Action::FinishEffectSelection),
            other => return other,
        }
    }
}

#[test]
fn miracle_after_dredge_pauses_before_the_next_draw() {
    let mut state = game(&["Island"]);
    let last = state.players[0].library[0];
    let terminus = put(&mut state, P0, "Terminus", Zone::Library);
    for _ in 0..5 {
        put(&mut state, P0, "Island", Zone::Library);
    }
    let imp = put(&mut state, P0, "Stinkweed Imp", Zone::Graveyard);
    let recall = put(&mut state, P0, "Ancestral Recall", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::U], 0);
    cast(&mut state, recall, &[Target::Player(P0)]);
    // The first draw is dredged (702.52a), so Terminus is the first card
    // drawn and the rest of the draw waits for its reveal (702.94a).
    assert!(matches!(
        dredge_instead(&mut state, imp),
        Decision::ChooseEffectOption {
            player: P0,
            source,
            option_count: 2,
        } if source == terminus
    ));
    assert!(hand_contains(&state, P0, terminus));
    assert!(!hand_contains(&state, P0, last));
    assert_eq!(state.players[0].library, [last]);
    act(&mut state, Action::ChooseEffectOption(0));
    settled(&mut state);
    assert!(hand_contains(&state, P0, last));
    assert_eq!(state.players[0].draws_this_turn, 2);
}

#[test]
fn miracle_pauses_riddler_draws_before_the_next_card() {
    let mut state = game(&["Island"; 3]);
    let second = state.players[0].library[0];
    let terminus = put(&mut state, P0, "Terminus", Zone::Library);
    put(&mut state, P0, "Quantum Riddler", Zone::Battlefield);
    let recall = put(&mut state, P0, "Ancestral Recall", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::U], 0);
    cast(&mut state, recall, &[Target::Player(P0)]);
    assert!(matches!(
        settle(&mut state),
        Some(Decision::ChooseEffectOption {
            player: P0,
            source,
            option_count: 2,
        }) if source == terminus
    ));
    assert!(hand_contains(&state, P0, terminus));
    assert!(!hand_contains(&state, P0, second));
    assert_eq!(state.players[0].draws_this_turn, 1);
    assert_eq!(state.players[0].library.len(), 3);
    act(&mut state, Action::ChooseEffectOption(0));
    settled(&mut state);
    assert_eq!(state.players[0].draws_this_turn, 4);
    assert_eq!(state.players[0].hand.len(), 4);
    assert!(state.players[0].library.is_empty());
}

#[test]
fn miracle_pauses_fixed_riddler_draw_before_hullbreacher_replacements() {
    let mut state = game(&["Island"; 3]);
    state.step = Step::Upkeep;
    let terminus = put(&mut state, P0, "Terminus", Zone::Library);
    put(&mut state, P0, "Quantum Riddler", Zone::Battlefield);
    put(
        &mut state,
        P0,
        "Jace, Wielder of Mysteries",
        Zone::Battlefield,
    );
    put(&mut state, P1, "Hullbreacher", Zone::Battlefield);
    let recall = put(&mut state, P0, "Ancestral Recall", Zone::Hand);
    pass_until(&mut state, |state| state.step == Step::Draw);
    assert_eq!(state.players[0].draws_this_turn, 0);
    pool(&mut state, P0, &[ManaColor::U], 0);
    cast(&mut state, recall, &[Target::Player(P0)]);

    // The starting player skips the turn-based draw. Hullbreacher exempts
    // Recall's first draw, then replaces the three remaining attempts.
    assert!(matches!(
        settle(&mut state),
        Some(Decision::ChooseEffectOption {
            player: P0,
            source,
            option_count: 2,
        }) if source == terminus
    ));
    assert_eq!(state.players[0].hand, [terminus]);
    assert_eq!(state.players[0].library.len(), 3);
    assert!(!state.objects.iter().any(|(_, object)| {
        object.zone == Zone::Battlefield && object.name == "Treasure Token"
    }));

    act(&mut state, Action::ChooseEffectOption(0));
    settled(&mut state);
    assert_eq!(state.players[0].hand, [terminus]);
    assert_eq!(state.players[0].library.len(), 3);
    assert_eq!(
        state
            .objects
            .iter()
            .filter(|(_, object)| {
                object.zone == Zone::Battlefield && object.name == "Treasure Token"
            })
            .count(),
        3
    );
}

#[test]
fn miracle_pauses_owned_riddler_draws_after_a_dredge() {
    // Riddler fixes four attempts (121.2b) and a dredger makes the draw an
    // owned instruction. The first attempt is dredged; Terminus is the
    // second attempt and the first card drawn this turn.
    let mut state = game(&["Island"; 3]);
    let terminus = put(&mut state, P0, "Terminus", Zone::Library);
    for _ in 0..3 {
        put(&mut state, P0, "Island", Zone::Library);
    }
    let after = state.players[0].library[4];
    let shell = put(&mut state, P0, "Shambling Shell", Zone::Graveyard);
    put(&mut state, P0, "Quantum Riddler", Zone::Battlefield);
    let recall = put(&mut state, P0, "Ancestral Recall", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::U], 0);
    cast(&mut state, recall, &[Target::Player(P0)]);
    assert!(matches!(
        dredge_instead(&mut state, shell),
        Decision::ChooseEffectOption {
            player: P0,
            source,
            option_count: 2,
        } if source == terminus
    ));
    assert!(hand_contains(&state, P0, shell));
    assert!(hand_contains(&state, P0, terminus));
    assert!(!hand_contains(&state, P0, after));
    assert_eq!(state.players[0].draws_this_turn, 1);
    assert_eq!(state.players[0].library.len(), 3);
    act(&mut state, Action::ChooseEffectOption(0));
    settled(&mut state);
    assert!(hand_contains(&state, P0, after));
    assert_eq!(state.players[0].draws_this_turn, 3);
    assert_eq!(state.players[0].library.len(), 1);
}

#[test]
fn miracle_pauses_riddler_turn_draw_before_extra_card() {
    let mut state = game(&["Island"; 4]);
    state.active_player = P1;
    state.priority_player = P1;
    let second = state.players[0].library[0];
    let terminus = put(&mut state, P0, "Terminus", Zone::Library);
    put(&mut state, P0, "Quantum Riddler", Zone::Battlefield);
    pass_until(&mut state, |state| {
        state.active_player == P0 && state.step == Step::Draw
    });
    assert!(matches!(
        next(&mut state),
        Decision::ChooseEffectOption {
            player: P0,
            source,
            option_count: 2,
        } if source == terminus
    ));
    assert!(hand_contains(&state, P0, terminus));
    assert!(!hand_contains(&state, P0, second));
    assert_eq!(state.players[0].draws_this_turn, 1);
    act(&mut state, Action::ChooseEffectOption(0));
    settled(&mut state);
    assert!(hand_contains(&state, P0, second));
    assert_eq!(state.players[0].draws_this_turn, 2);
}

#[test]
fn miracle_pauses_echo_of_eons_draws_for_each_drawer_without_a_dredger() {
    // Every card either player owns is Terminus, so whatever the shuffles
    // put on top, each drawer's first draw is a miracle card. Each reveal
    // comes before that drawer's next card (702.94a).
    let mut state = game(&["Terminus"; 12]);
    let echo = put(&mut state, P0, "Echo of Eons", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::U, ManaColor::U], 4);
    cast(&mut state, echo, &[]);
    for drawer in [P0, P1] {
        match settle(&mut state) {
            Some(Decision::ChooseEffectOption {
                player,
                source,
                option_count: 2,
            }) if player == drawer => assert!(hand_contains(&state, drawer, source)),
            other => panic!("expected {drawer:?}'s reveal, got {other:?}"),
        }
        assert_eq!(state.players[drawer.index()].hand.len(), 1);
        assert_eq!(state.players[drawer.index()].draws_this_turn, 1);
        let other_drew = if drawer == P0 { 0 } else { 7 };
        assert_eq!(
            state.players[drawer.opponent().index()].hand.len(),
            other_drew
        );
        act(&mut state, Action::ChooseEffectOption(0));
    }
    settled(&mut state);
    assert_eq!(state.players[0].hand.len(), 7);
    assert_eq!(state.players[1].hand.len(), 7);
    assert_eq!(zone(&state, echo), Zone::Graveyard);
}

#[test]
fn miracle_pauses_paradoxical_outcome_draws_without_a_dredger() {
    let mut state = game(&["Island"; 3]);
    let second = state.players[0].library[0];
    let terminus = put(&mut state, P0, "Terminus", Zone::Library);
    let first_elf = put(&mut state, P0, "Llanowar Elves", Zone::Battlefield);
    let second_elf = put(&mut state, P0, "Llanowar Elves", Zone::Battlefield);
    let outcome = put(&mut state, P0, "Paradoxical Outcome", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::U], 3);
    act(&mut state, Action::CastSpell(outcome));
    choose_target(&mut state, Target::Object(first_elf));
    choose_target(&mut state, Target::Object(second_elf));
    assert!(matches!(
        next(&mut state),
        Decision::ChooseTargets {
            can_finish: true,
            ..
        }
    ));
    act(&mut state, Action::FinishEffectSelection);
    // Two returned cards: two draws, the first a miracle card.
    assert!(matches!(
        settle(&mut state),
        Some(Decision::ChooseEffectOption {
            player: P0,
            source,
            option_count: 2,
        }) if source == terminus
    ));
    assert!(hand_contains(&state, P0, first_elf));
    assert!(hand_contains(&state, P0, second_elf));
    assert!(hand_contains(&state, P0, terminus));
    assert!(!hand_contains(&state, P0, second));
    assert_eq!(state.players[0].draws_this_turn, 1);
    act(&mut state, Action::ChooseEffectOption(0));
    settled(&mut state);
    assert!(hand_contains(&state, P0, second));
    assert_eq!(state.players[0].draws_this_turn, 2);
}

fn draw_step_game(library: &[&str], riddlers: usize, hand: &[&str], dredgers: usize) -> GameState {
    let mut state = game(library);
    state.active_player = P1;
    state.priority_player = P1;
    for _ in 0..riddlers {
        put(&mut state, P0, "Quantum Riddler", Zone::Battlefield);
    }
    for card in hand {
        put(&mut state, P0, card, Zone::Hand);
    }
    for _ in 0..dredgers {
        put(&mut state, P0, "Shambling Shell", Zone::Graveyard);
    }
    pass_until(&mut state, |state| {
        state.active_player == P0 && state.step == Step::Draw
    });
    state
}

fn restored(state: &GameState) -> GameState {
    serde_json::from_slice(&serde_json::to_vec(state).unwrap()).unwrap()
}

fn with_miracle_remaining(mut state: GameState, remaining: Option<u32>) -> GameState {
    state.eternal_v1.as_mut().unwrap().e7b.draw_step_remaining =
        mtg_kernel::eternal_vintage_e7b_v1::OptionalRemainingV1(remaining);
    state
}

fn without_owned_draws(mut state: GameState) -> GameState {
    state
        .engine
        .event_history
        .retain(|entry| !matches!(entry, CommittedEvent::EternalOwnedDrawV1 { .. }));
    state
}

fn draw_step_journals(state: &GameState, variant: &str) -> Vec<serde_json::Value> {
    state
        .engine
        .event_history
        .iter()
        .filter_map(|entry| match entry {
            CommittedEvent::EternalOwnedDrawV1 { journal } => {
                Some(serde_json::to_value(journal).unwrap())
            }
            _ => None,
        })
        .filter(|journal| journal.get(variant).is_some())
        .collect()
}

fn assert_unowned_draw_bytes_and_hash(state: &GameState) {
    assert!(!state
        .engine
        .event_history
        .iter()
        .any(|entry| matches!(entry, CommittedEvent::EternalOwnedDrawV1 { .. })));
    let bytes = serde_json::to_vec(state).unwrap();
    let restored: GameState = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(restored.state_hash(), state.state_hash());
    assert_eq!(serde_json::to_vec(&restored).unwrap(), bytes);
}

fn assert_miracle_wait_rejected(forged: &GameState) {
    let mut stepping = restored(forged);
    assert!(engine::step(&mut stepping, Action::ChooseEffectOption(0)).is_err());
    let mut advancing = restored(forged);
    assert!(matches!(
        engine::advance_until_decision(&mut advancing),
        Decision::Halted { .. }
    ));
}

fn replay_miracle_wait(state: &GameState, card: ObjectId, remaining: u32) -> GameState {
    let mut forged = state.clone();
    let link = mtg_kernel::state::ObjectLinkV4 {
        object: card,
        zone_change_count: state.objects.get(card).zone_change_count,
    };
    forged.eternal_v1.as_mut().unwrap().e5b.miracle_offers = vec![link];
    with_miracle_remaining(forged, Some(remaining))
}

fn hand_named(state: &GameState, player: PlayerId, name: &str) -> ObjectId {
    state.players[player.index()]
        .hand
        .iter()
        .copied()
        .find(|&card| state.objects.get(card).name == name)
        .unwrap_or_else(|| panic!("expected {name} in {player:?}'s hand"))
}

#[test]
fn a_restored_draw_step_wait_needs_its_reveal_and_the_riddler_draws_it_names() {
    for riddlers in 0..=2 {
        // Two cards in hand mean no Riddler adjustment. Zero-Riddler games
        // write no owned-draw journal; >=1 Riddler games record remaining == 0.
        let mut state = draw_step_game(
            &["Terminus", "Island", "Island"],
            riddlers,
            &["Island", "Island"],
            0,
        );
        let terminus = hand_named(&state, P0, "Terminus");
        assert!(matches!(
            next(&mut state),
            Decision::ChooseEffectOption {
                player: P0,
                source,
                option_count: 2,
            } if source == terminus
        ));
        assert_eq!(state.players[0].draws_this_turn, 1);
        if riddlers == 0 {
            assert_unowned_draw_bytes_and_hash(&state);
        } else {
            let receipts = draw_step_journals(&state, "DrawStepMiracleV1");
            assert_eq!(receipts.len(), 1);
            assert_eq!(
                receipts[0]["DrawStepMiracleV1"]["remaining"].as_u64(),
                Some(0)
            );
        }

        let extra = with_miracle_remaining(state.clone(), Some(1));
        assert_miracle_wait_rejected(&extra);
        act(&mut state, Action::ChooseEffectOption(0));
        settled(&mut state);
        assert_eq!(state.players[0].hand.len(), 3);

        let unrevealed = with_miracle_remaining(state.clone(), Some(1));
        assert!(engine::step(&mut restored(&unrevealed), Action::Pass).is_err());
        assert_miracle_wait_rejected(&unrevealed);
    }
}

#[test]
fn a_restored_miracle_wait_keeps_the_last_draw_after_dredge_with_two_riddlers() {
    let mut state = draw_step_game(
        &["Island", "Island", "Island", "Terminus", "Island", "Island"],
        2,
        &[],
        1,
    );
    let miracle = state.players[0].library[3];
    let later = state.players[0].library[4];
    let dredger = state.players[0].graveyard[0];
    assert!(matches!(
        next(&mut state),
        Decision::ChooseEffectOption { player: P0, source, option_count: 2 } if source == dredger
    ));
    act(&mut state, Action::ChooseEffectOption(1));
    assert!(matches!(
        next(&mut state),
        Decision::ChooseEffectOption { player: P0, source, option_count: 2 } if source == miracle
    ));
    assert_eq!(state.players[0].hand.len(), 2);
    assert_eq!(state.players[0].draws_this_turn, 1);
    assert_eq!(zone(&state, later), Zone::Library);
    let receipts = draw_step_journals(&state, "DrawStepMiracleV1");
    assert_eq!(receipts.len(), 1);
    assert_eq!(
        receipts[0]["DrawStepMiracleV1"]["remaining"].as_u64(),
        Some(1)
    );

    assert_miracle_wait_rejected(&with_miracle_remaining(state.clone(), Some(2)));
    assert_miracle_wait_rejected(&with_miracle_remaining(state.clone(), None));

    let legacy = without_owned_draws(state.clone());
    assert_miracle_wait_rejected(&legacy);
    let mut forged_legacy = with_miracle_remaining(legacy, Some(2));
    forged_legacy
        .eternal_v1
        .as_mut()
        .unwrap()
        .e7b
        .dredge_deferring = true;
    assert_miracle_wait_rejected(&forged_legacy);

    let mut current = restored(&state);
    act(&mut current, Action::ChooseEffectOption(0));
    settled(&mut current);
    assert_eq!(current.players[0].draws_this_turn, 2);
    assert_eq!(zone(&current, later), Zone::Hand);
}

#[test]
fn miracle_draw_step_wait_cannot_be_replayed_after_resumption() {
    let mut state = draw_step_game(
        &["Terminus", "Island", "Island", "Island", "Island"],
        2,
        &["Island"],
        0,
    );
    let terminus = hand_named(&state, P0, "Terminus");
    assert!(matches!(
        next(&mut state),
        Decision::ChooseEffectOption { player: P0, source, .. } if source == terminus
    ));
    // Clearing both the offer and the remaining count must not drop the
    // mandatory draws recorded in the unresumed DrawStepMiracleV1 receipt.
    let mut cleared = with_miracle_remaining(state.clone(), None);
    cleared
        .eternal_v1
        .as_mut()
        .unwrap()
        .e5b
        .miracle_offers
        .clear();
    assert!(engine::step(&mut restored(&cleared), Action::Pass).is_err());
    assert!(matches!(
        engine::advance_until_decision(&mut restored(&cleared)),
        Decision::Halted { .. }
    ));

    // Duplicate DrawStepMiracleV1 receipts for the same draw are rejected.
    let mut dup = state.clone();
    let receipt = dup
        .engine
        .event_history
        .iter()
        .find(|entry| matches!(entry, CommittedEvent::EternalOwnedDrawV1 { .. }))
        .cloned()
        .unwrap();
    let _ = dup.engine.event_history.push(receipt);
    assert_miracle_wait_rejected(&dup);

    act(&mut state, Action::ChooseEffectOption(0));
    settled(&mut state);
    assert_eq!(state.players[0].draws_this_turn, 3);
    assert_eq!(state.players[0].hand.len(), 4);
    assert_eq!(
        draw_step_journals(&state, "DrawStepMiracleResumedV1").len(),
        1
    );

    let replay = replay_miracle_wait(&state, terminus, 2);
    assert_miracle_wait_rejected(&replay);
}

#[test]
fn miracle_draw_step_wait_cannot_be_replayed_after_resumed_dredges() {
    let mut state = draw_step_game(
        &[
            "Terminus", "Island", "Island", "Island", "Island", "Island", "Island", "Island",
        ],
        2,
        &["Island"],
        2,
    );
    let terminus = state.players[0].library[0];
    assert!(matches!(
        next(&mut state),
        Decision::ChooseEffectOption { player: P0, source, .. }
            if state.objects.get(source).name == "Shambling Shell"
    ));
    act(&mut state, Action::ChooseEffectOption(0));
    assert!(matches!(
        next(&mut state),
        Decision::ChooseEffectOption { player: P0, source, .. } if source == terminus
    ));
    act(&mut state, Action::ChooseEffectOption(0));
    for _ in 0..2 {
        assert!(matches!(
            next(&mut state),
            Decision::ChooseEffectOption { player: P0, source, .. }
                if state.objects.get(source).name == "Shambling Shell"
        ));
        act(&mut state, Action::ChooseEffectOption(1));
    }
    settled(&mut state);
    assert_eq!(state.players[0].draws_this_turn, 1);
    assert_eq!(state.players[0].hand.len(), 4);
    assert_eq!(
        draw_step_journals(&state, "DrawStepMiracleResumedV1").len(),
        1
    );

    let replay = replay_miracle_wait(&state, terminus, 2);
    assert_miracle_wait_rejected(&replay);
}

#[test]
fn miracle_draw_step_wait_rejects_a_simultaneous_dredge_choice() {
    let mut state = draw_step_game(
        &["Terminus", "Island", "Island"],
        2,
        &["Island", "Island"],
        1,
    );
    let terminus = state.players[0].library[0];
    assert!(matches!(
        next(&mut state),
        Decision::ChooseEffectOption { player: P0, source, .. }
            if state.objects.get(source).name == "Shambling Shell"
    ));
    act(&mut state, Action::ChooseEffectOption(0));
    assert!(matches!(
        next(&mut state),
        Decision::ChooseEffectOption { player: P0, source, .. } if source == terminus
    ));
    let receipts = draw_step_journals(&state, "DrawStepMiracleV1");
    assert_eq!(receipts.len(), 1);
    assert_eq!(
        receipts[0]["DrawStepMiracleV1"]["remaining"].as_u64(),
        Some(0)
    );

    let mut forged = with_miracle_remaining(state, Some(5));
    forged.eternal_v1.as_mut().unwrap().e7b.dredge_draw = Some(P0);
    assert_miracle_wait_rejected(&forged);

    // Without a Miracle offer, a forged draw_step_remaining on a single-draw
    // Dredge choice (no Riddler, or 1 Riddler with 2 cards in hand) is rejected,
    // and clearing the genuine Some(2) on an empty-hand 1-Riddler Dredge choice
    // is also rejected.
    let mut no_riddler = draw_step_game(&["Island", "Island", "Island", "Island"], 0, &[], 1);
    assert!(matches!(
        next(&mut no_riddler),
        Decision::ChooseEffectOption { player: P0, source, .. }
            if no_riddler.objects.get(source).name == "Shambling Shell"
    ));
    assert_miracle_wait_rejected(&with_miracle_remaining(no_riddler, Some(3)));

    let mut two_in_hand = draw_step_game(
        &["Island", "Island", "Island", "Island"],
        1,
        &["Island", "Island"],
        1,
    );
    assert!(matches!(
        next(&mut two_in_hand),
        Decision::ChooseEffectOption { player: P0, source, .. }
            if two_in_hand.objects.get(source).name == "Shambling Shell"
    ));
    assert_miracle_wait_rejected(&with_miracle_remaining(two_in_hand, Some(2)));

    let mut empty_hand = draw_step_game(&["Island", "Island", "Island", "Island"], 1, &[], 1);
    assert!(matches!(
        next(&mut empty_hand),
        Decision::ChooseEffectOption { player: P0, source, .. }
            if empty_hand.objects.get(source).name == "Shambling Shell"
    ));
    assert_miracle_wait_rejected(&with_miracle_remaining(empty_hand, None));
}

#[test]
fn single_riddler_miracle_receipt_rejects_a_forged_draw_after_dredge() {
    let mut state = draw_step_game(
        &["Island", "Island", "Island", "Terminus", "Island"],
        1,
        &[],
        1,
    );
    let terminus = state.players[0].library[3];
    let later = state.players[0].library[4];
    assert!(matches!(
        next(&mut state),
        Decision::ChooseEffectOption { player: P0, source, .. }
            if state.objects.get(source).name == "Shambling Shell"
    ));
    act(&mut state, Action::ChooseEffectOption(1));
    assert!(matches!(
        next(&mut state),
        Decision::ChooseEffectOption { player: P0, source, .. } if source == terminus
    ));
    assert_eq!(state.players[0].hand.len(), 2);
    let receipts = draw_step_journals(&state, "DrawStepMiracleV1");
    assert_eq!(receipts.len(), 1);
    assert_eq!(
        receipts[0]["DrawStepMiracleV1"]["remaining"].as_u64(),
        Some(0)
    );

    assert_miracle_wait_rejected(&with_miracle_remaining(state.clone(), Some(1)));
    let mut current = restored(&state);
    act(&mut current, Action::ChooseEffectOption(0));
    settled(&mut current);
    assert_eq!(current.players[0].draws_this_turn, 1);
    assert_eq!(zone(&current, later), Zone::Library);
    assert_eq!(
        draw_step_journals(&current, "DrawStepMiracleResumedV1").len(),
        1
    );

    // Re-offering a zero-remaining Miracle after declining is rejected both in
    // the draw step and after advancing to the first main phase.
    let mut reoffered = current.clone();
    let link = mtg_kernel::state::ObjectLinkV4 {
        object: terminus,
        zone_change_count: current.objects.get(terminus).zone_change_count,
    };
    reoffered.eternal_v1.as_mut().unwrap().e5b.miracle_offers = vec![link];
    assert_miracle_wait_rejected(&reoffered);

    pass_until(&mut current, |s| {
        s.active_player == P0 && s.step == Step::Main1
    });
    let mut main_reoffered = current.clone();
    main_reoffered
        .eternal_v1
        .as_mut()
        .unwrap()
        .e5b
        .miracle_offers = vec![link];
    assert_miracle_wait_rejected(&main_reoffered);
}

#[test]
fn single_riddler_miracle_wait_restores_and_rejects_missing_or_changed_counts() {
    let mut state = draw_step_game(&["Terminus", "Island", "Island"], 1, &[], 0);
    let terminus = hand_named(&state, P0, "Terminus");
    let second = state.players[0].library[0];
    assert!(matches!(
        next(&mut state),
        Decision::ChooseEffectOption { player: P0, source, .. } if source == terminus
    ));
    assert_eq!(state.players[0].hand, [terminus]);
    assert_eq!(zone(&state, second), Zone::Library);
    let receipts = draw_step_journals(&state, "DrawStepMiracleV1");
    assert_eq!(receipts.len(), 1);
    assert_eq!(
        receipts[0]["DrawStepMiracleV1"]["remaining"].as_u64(),
        Some(1)
    );

    for remaining in [None, Some(0), Some(2)] {
        assert_miracle_wait_rejected(&with_miracle_remaining(state.clone(), remaining));
    }

    let legacy = without_owned_draws(state.clone());
    // Deleting draw_step_remaining on a legacy first-attempt Riddler wait is
    // also rejected so mandatory draws cannot be dropped.
    assert_miracle_wait_rejected(&with_miracle_remaining(legacy.clone(), None));
    assert_miracle_wait_rejected(&with_miracle_remaining(legacy.clone(), Some(2)));
    for saved in [&state, &legacy] {
        let mut current = restored(saved);
        act(&mut current, Action::ChooseEffectOption(0));
        settled(&mut current);
        assert_eq!(current.players[0].draws_this_turn, 2);
        assert_eq!(zone(&current, second), Zone::Hand);
        assert_eq!(
            draw_step_journals(&current, "DrawStepMiracleResumedV1").len(),
            1
        );
    }
}

#[test]
fn miracle_draw_step_zero_receipt_survives_two_dredges_and_rejects_legacy_inflation() {
    let mut state = draw_step_game(
        &[
            "Island", "Island", "Island", "Island", "Island", "Island", "Terminus", "Island",
        ],
        2,
        &[],
        2,
    );
    let terminus = state.players[0].library[6];
    let later = state.players[0].library[7];
    for _ in 0..2 {
        assert!(matches!(
            next(&mut state),
            Decision::ChooseEffectOption { player: P0, source, .. }
                if state.objects.get(source).name == "Shambling Shell"
        ));
        act(&mut state, Action::ChooseEffectOption(1));
    }
    assert!(matches!(
        next(&mut state),
        Decision::ChooseEffectOption { player: P0, source, .. } if source == terminus
    ));
    assert_eq!(state.players[0].hand.len(), 3);
    assert_eq!(state.players[0].draws_this_turn, 1);
    let receipts = draw_step_journals(&state, "DrawStepMiracleV1");
    assert_eq!(receipts.len(), 1);
    assert_eq!(
        receipts[0]["DrawStepMiracleV1"]["remaining"].as_u64(),
        Some(0)
    );
    assert_miracle_wait_rejected(&with_miracle_remaining(state.clone(), Some(1)));

    let mut legacy = with_miracle_remaining(without_owned_draws(state.clone()), Some(1));
    legacy.eternal_v1.as_mut().unwrap().e7b.dredge_deferring = true;
    assert_miracle_wait_rejected(&legacy);

    let mut current = restored(&state);
    act(&mut current, Action::ChooseEffectOption(0));
    settled(&mut current);
    assert_eq!(current.players[0].draws_this_turn, 1);
    assert_eq!(zone(&current, later), Zone::Library);
}

#[test]
fn legacy_miracle_wait_rejects_an_upkeep_graveyard_return() {
    let mut state = game(&["Terminus", "Island", "Island"]);
    state.active_player = P1;
    state.priority_player = P1;
    let terminus = state.players[0].library[0];
    let shell = put(&mut state, P0, "Shambling Shell", Zone::Graveyard);
    put(&mut state, P0, "Island", Zone::Hand);
    for _ in 0..2 {
        put(&mut state, P0, "Quantum Riddler", Zone::Battlefield);
    }
    pass_until(&mut state, |state| {
        state.active_player == P0 && state.step == Step::Upkeep
    });
    event::propose_and_commit(
        &mut state,
        ProposedEvent::zone_change_preserving_known_identity(shell, Zone::Hand),
    );
    assert_eq!(state.players[0].hand.len(), 2);
    pass_until(&mut state, |state| {
        state.active_player == P0 && state.step == Step::Draw
    });
    assert!(matches!(
        next(&mut state),
        Decision::ChooseEffectOption { player: P0, source, .. } if source == terminus
    ));
    assert_eq!(state.players[0].hand.len(), 3);

    let mut legacy = with_miracle_remaining(without_owned_draws(state), Some(1));
    legacy.eternal_v1.as_mut().unwrap().e7b.dredge_deferring = true;
    assert_miracle_wait_rejected(&legacy);
}

#[test]
fn miracle_wait_rejects_a_cycling_draw_after_turn_based_dredge() {
    let mut state = draw_step_game(
        &["Island", "Island", "Island", "Terminus", "Island"],
        2,
        &["Island", "Street Wraith"],
        1,
    );
    let terminus = state.players[0].library[3];
    let wraith = state.players[0]
        .hand
        .iter()
        .copied()
        .find(|&card| state.objects.get(card).name == "Street Wraith")
        .unwrap();
    assert!(matches!(
        next(&mut state),
        Decision::ChooseEffectOption { player: P0, source, .. }
            if state.objects.get(source).name == "Shambling Shell"
    ));
    act(&mut state, Action::ChooseEffectOption(1));
    assert_eq!(state.players[0].draws_this_turn, 0);
    assert_eq!(state.players[0].hand.len(), 3);
    activate(&mut state, wraith, 0, &[]);
    assert!(matches!(
        settle(&mut state),
        Some(Decision::ChooseEffectOption { player: P0, source, .. }) if source == terminus
    ));
    assert_eq!(state.players[0].draws_this_turn, 1);
    assert_eq!(state.players[0].hand.len(), 3);

    let mut forged = with_miracle_remaining(without_owned_draws(state), Some(1));
    forged.stack.clear();
    forged.engine.pending_effect = None;
    forged.eternal_v1.as_mut().unwrap().e7b.dredge_deferring = true;
    let mut forged_value = serde_json::to_value(&forged).unwrap();
    forged_value
        .as_object_mut()
        .unwrap()
        .remove("eternal_owned_draw_progress_v1");
    let forged: GameState = serde_json::from_value(forged_value).unwrap();
    assert_miracle_wait_rejected(&forged);
}

#[test]
fn non_miracle_riddler_draws_write_no_owned_draw_journal() {
    let state = draw_step_game(&["Island", "Island", "Island"], 1, &[], 0);
    assert_eq!(state.players[0].draws_this_turn, 2);
    assert_eq!(state.players[0].hand.len(), 2);
    assert_unowned_draw_bytes_and_hash(&state);

    // A Riddler+Dredge game without Miracle keeps draw_step_remaining == None
    // on its final dredge attempt and emits no EternalOwnedDrawV1 entries.
    let mut dredged = draw_step_game(
        &[
            "Island", "Island", "Island", "Island", "Island", "Island", "Island",
        ],
        1,
        &[],
        2,
    );
    assert!(matches!(
        next(&mut dredged),
        Decision::ChooseEffectOption { player: P0, source, .. }
            if dredged.objects.get(source).name == "Shambling Shell"
    ));
    act(&mut dredged, Action::ChooseEffectOption(1));
    assert!(matches!(
        next(&mut dredged),
        Decision::ChooseEffectOption { player: P0, source, .. }
            if dredged.objects.get(source).name == "Shambling Shell"
    ));
    assert_eq!(
        dredged
            .eternal_v1
            .as_ref()
            .unwrap()
            .e7b
            .draw_step_remaining
            .0,
        None
    );
    assert_unowned_draw_bytes_and_hash(&dredged);
}

// ---- Leyline Binding and Static Prison ---------------------------------------------

#[test]
fn leyline_binding_costs_one_less_per_basic_land_type_and_exiles_until_it_leaves() {
    let mut state = islands();
    put_tapped(&mut state, P0, "Plateau");
    put_tapped(&mut state, P0, "Tundra");
    let binding = put(&mut state, P0, "Leyline Binding", Zone::Hand);
    let angler = put(&mut state, P1, "Gurmag Angler", Zone::Battlefield);
    pool(&mut state, P0, &[ManaColor::W], 1);
    assert!(!castable(&mut state, binding), "three types: {{2}}{{W}}");
    pool(&mut state, P0, &[], 1);
    cast(&mut state, binding, &[]);
    settle_with(&mut state, |_, decision| match decision {
        Decision::ChooseTargets { legal_targets, .. } => {
            assert!(legal_targets.contains(&Target::Object(angler)));
            Action::ChooseTarget(Target::Object(angler))
        }
        other => first_answer(other),
    });
    assert_eq!(zone(&state, angler), Zone::Exile);
    event::propose_and_commit(
        &mut state,
        ProposedEvent::zone_change(binding, Zone::Graveyard),
    );
    settled(&mut state);
    assert_eq!(zone(&state, angler), Zone::Battlefield, "returned");
}

#[test]
fn leyline_binding_has_flash() {
    let mut state = islands();
    state.active_player = P1;
    let binding = put(&mut state, P0, "Leyline Binding", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::W], 5);
    assert!(castable(&mut state, binding));
}

#[test]
fn static_prison_exiles_gets_energy_and_is_kept_by_paying_energy() {
    let mut state = islands();
    let prison = put(&mut state, P0, "Static Prison", Zone::Hand);
    let angler = put(&mut state, P1, "Gurmag Angler", Zone::Battlefield);
    pool(&mut state, P0, &[ManaColor::W], 0);
    cast(&mut state, prison, &[]);
    settle_with(&mut state, |_, decision| match decision {
        Decision::ChooseTargets { .. } => Action::ChooseTarget(Target::Object(angler)),
        other => first_answer(other),
    });
    assert_eq!(zone(&state, angler), Zone::Exile);
    assert_eq!(energy(&state, P0), 2);
    // P0's next first main phase: pay {E} (option 0).
    let turn = state.turn;
    run_until(
        &mut state,
        |state| {
            state.turn > turn
                && state.active_player == P0
                && state.step == Step::Main1
                && state.stack.is_empty()
                && state.engine.pending_triggers.is_empty()
                && state.engine.pending_effect.is_none()
        },
        |_, decision| match decision {
            Decision::ChooseEffectOption { .. } => Some(Action::ChooseEffectOption(0)),
            _ => None,
        },
    );
    assert_eq!(energy(&state, P0), 1);
    assert_eq!(zone(&state, prison), Zone::Battlefield);
    // Next time, decline: the Prison is sacrificed and the creature returns.
    let turn = state.turn;
    run_until(
        &mut state,
        |state| {
            state.turn > turn
                && state.active_player == P0
                && state.step == Step::Main1
                && state.stack.is_empty()
                && state.engine.pending_triggers.is_empty()
                && state.engine.pending_effect.is_none()
        },
        |_, decision| match decision {
            Decision::ChooseEffectOption { .. } => Some(Action::ChooseEffectOption(1)),
            _ => None,
        },
    );
    assert_eq!(zone(&state, prison), Zone::Graveyard);
    assert_eq!(zone(&state, angler), Zone::Battlefield);
    assert_eq!(energy(&state, P0), 1);
}

// ---- Creatures ----------------------------------------------------------------------

#[test]
fn thought_knot_seer_exiles_a_nonland_card_and_its_leaving_draws_the_opponent_a_card() {
    let mut state = islands();
    let bolt = put(&mut state, P1, "Lightning Bolt", Zone::Hand);
    let island = put(&mut state, P1, "Island", Zone::Hand);
    let seer = put(&mut state, P0, "Thought-Knot Seer", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::C], 3);
    cast(&mut state, seer, &[]);
    settle_with(&mut state, |_, decision| match decision {
        Decision::ChooseTargets { legal_targets, .. } => {
            assert_eq!(legal_targets, vec![Target::Player(P1)]);
            Action::ChooseTarget(Target::Player(P1))
        }
        other => first_answer(other),
    });
    assert_eq!(zone(&state, bolt), Zone::Exile);
    assert!(hand_contains(&state, P1, island), "lands stay");
    let hand = state.players[1].hand.len();
    event::propose_and_commit(
        &mut state,
        ProposedEvent::zone_change(seer, Zone::Graveyard),
    );
    settle_first(&mut state);
    assert_eq!(state.players[1].hand.len(), hand + 1);
}

/// P1 casts Lightning Bolt at `target` and both pass so its triggers
/// resolve.
fn opponent_bolts(state: &mut GameState, target: Target) -> ObjectId {
    state.priority_player = P1;
    let bolt = put(state, P1, "Lightning Bolt", Zone::Hand);
    pool(state, P1, &[ManaColor::R], 0);
    cast(state, bolt, &[target]);
    bolt
}

#[test]
fn reality_smasher_counters_a_targeting_spell_unless_its_controller_discards() {
    // Discard: the spell resolves.
    let mut state = islands();
    let smasher = put(&mut state, P0, "Reality Smasher", Zone::Battlefield);
    let spare = put(&mut state, P1, "Island", Zone::Hand);
    let bolt = opponent_bolts(&mut state, Target::Object(smasher));
    settle_with(&mut state, |_, decision| match decision {
        Decision::ChooseEffectTargets {
            player,
            legal_targets,
            ..
        } => {
            assert_eq!(player, P1);
            assert!(legal_targets.contains(&Target::Object(spare)));
            Action::ChooseEffectTarget(Target::Object(spare))
        }
        other => first_answer(other),
    });
    assert_eq!(zone(&state, spare), Zone::Graveyard, "discarded");
    assert_eq!(zone(&state, bolt), Zone::Graveyard);
    assert_eq!(state.objects.get(smasher).damage, 3, "the bolt resolved");

    // No discard: countered.
    let mut state = islands();
    let smasher = put(&mut state, P0, "Reality Smasher", Zone::Battlefield);
    put(&mut state, P1, "Island", Zone::Hand);
    let bolt = opponent_bolts(&mut state, Target::Object(smasher));
    settle_first(&mut state);
    assert_eq!(zone(&state, bolt), Zone::Graveyard);
    assert_eq!(state.objects.get(smasher).damage, 0, "countered");

    // Empty hand: countered.
    let mut state = islands();
    let smasher = put(&mut state, P0, "Reality Smasher", Zone::Battlefield);
    opponent_bolts(&mut state, Target::Object(smasher));
    settle_first(&mut state);
    assert_eq!(state.objects.get(smasher).damage, 0);
}

#[test]
fn it_that_heralds_the_end_pumps_other_colorless_creatures_and_discounts_big_colorless_spells() {
    let mut state = islands();
    let herald = put(&mut state, P0, "It That Heralds the End", Zone::Battlefield);
    let seer = put(&mut state, P0, "Thought-Knot Seer", Zone::Battlefield);
    let elves = put(&mut state, P0, "Llanowar Elves", Zone::Battlefield);
    assert_eq!(power_toughness(&state, seer), (5, 5));
    assert_eq!(power_toughness(&state, elves), (1, 1));
    assert_eq!(power_toughness(&state, herald), (2, 2), "other creatures");
    let emrakul = put(&mut state, P0, "Emrakul, the Aeons Torn", Zone::Hand);
    pool(&mut state, P0, &[], 14);
    assert!(castable(&mut state, emrakul), "{{15}} less {{1}}");
}

#[test]
fn herald_prices_both_ballista_symbols_and_skips_only_unpayable_x_after_reload() {
    for caster in [P0, P1] {
        for (heralds, mana, values) in [
            (1, 7, &[(0, 7), (1, 5), (2, 3), (3, 1), (4, 0)][..]),
            (3, 5, &[(0, 5), (1, 3), (2, 1), (4, 0)][..]),
            (3, 4, &[(0, 4), (1, 2), (2, 0)][..]),
        ] {
            let mut state = herald_game(caster, heralds);
            put(
                &mut state,
                caster.opponent(),
                "It That Heralds the End",
                Zone::Battlefield,
            );
            let spell = put(&mut state, caster, "Walking Ballista", Zone::Hand);
            pool(&mut state, caster, &[], mana);
            cast(&mut state, spell, &[]);
            check_x_menu(&mut state, caster, spell, values.len());
            let mut invalid = restored(&state);
            check_x_menu(&mut invalid, caster, spell, values.len());
            assert!(engine::step(
                &mut invalid,
                Action::ChooseEffectOption(values.len() as u16)
            )
            .is_err());
            for (index, &(x, left)) in values.iter().enumerate() {
                let mut game = restored(&state);
                assert_eq!(game.state_hash(), state.state_hash());
                act(&mut game, Action::ChooseEffectOption(index as u16));
                if mana == 5 && x == 4 {
                    let mut forged = game.clone();
                    forged.engine.pending_cast.as_mut().unwrap().x_value = Some(3);
                    assert_x_restore_halts(&forged);
                    game = restored(&game);
                }
                check_stack_x(&mut game, spell, x, 2 * x);
                assert_eq!(
                    game.players[caster.index()].mana_pool[ManaColor::C.pool_index()],
                    left
                );
                settled(&mut game);
                assert_eq!(zone(&game, spell), Zone::Battlefield);
                assert_eq!(game.objects.get(spell).counters.plus1_plus1, i32::from(x));
            }
        }
    }
}

fn herald_game(caster: PlayerId, count: usize) -> GameState {
    let mut state = islands();
    state.active_player = caster;
    state.priority_player = caster;
    for _ in 0..count {
        put(
            &mut state,
            caster,
            "It That Heralds the End",
            Zone::Battlefield,
        );
    }
    state
}

fn check_x_menu(state: &mut GameState, caster: PlayerId, spell: ObjectId, count: usize) {
    assert!(matches!(
        next(state), Decision::ChooseEffectOption { player, source, option_count }
            if player == caster && source == spell && usize::from(option_count) == count
    ));
}

fn check_stack_x(state: &mut GameState, spell: ObjectId, x: u16, value: u16) {
    assert!(matches!(next(state), Decision::CastSpellOrPass { .. }));
    let item = state.stack.last().unwrap();
    assert_eq!(item.source, spell);
    assert_eq!(item.v4.x_value, x);
    assert_eq!(engine::object_mana_value(state, spell), value);
}

fn assert_x_restore_halts(forged: &GameState) {
    assert!(matches!(
        engine::advance_until_decision(&mut restored(forged)),
        Decision::Halted { .. }
    ));
}

#[test]
fn herald_public_escape_options_match_the_ballista_x_announced_after_reload() {
    for caster in [P0, P1] {
        let mut state = herald_game(caster, 3);
        put(&mut state, caster, "Underworld Breach", Zone::Battlefield);
        let spell = put(&mut state, caster, "Walking Ballista", Zone::Graveyard);
        let fuel = ["Island", "Forest", "Ponder", "Swamp"]
            .map(|name| put(&mut state, caster, name, Zone::Graveyard));
        pool(&mut state, caster, &[], 5);
        cast(&mut state, spell, &[]);
        for &card in &fuel[..3] {
            assert!(matches!(
                next(&mut state), Decision::ChooseCostTargets { candidates, .. } if candidates.contains(&card)
            ));
            act(&mut state, Action::ChooseCostTarget(card));
        }
        check_x_menu(&mut state, caster, spell, 4);
        let mut replay = restored(&state);
        let mut public = replay.clone();
        mtg_kernel::rl::enable_public_shroud_v1(&mut public);
        let surface = mtg_kernel::policy_surface_v5::PolicySurfaceV5::new();
        let observation =
            mtg_kernel::rl::observe_policy_v5(&public, &surface, caster, 0, 0, 0, 1).unwrap();
        let view = serde_json::to_value(observation).unwrap();
        assert_eq!(
            view["projection"]["staged_escape"]["stage"]["x_options"],
            serde_json::json!([0, 1, 2, 4])
        );
        act(&mut replay, Action::ChooseEffectOption(3));
        check_stack_x(&mut replay, spell, 4, 8);
        assert_eq!(replay.players[caster.index()].mana_pool, [0; 6]);
        assert!(fuel[..3]
            .iter()
            .all(|&card| zone(&replay, card) == Zone::Exile));
        assert_eq!(zone(&replay, fuel[3]), Zone::Graveyard);
        settled(&mut replay);
        assert_eq!(replay.objects.get(spell).counters.plus1_plus1, 4);
    }
}

#[test]
fn herald_can_make_only_the_discounted_x_payable_after_a_tax() {
    for caster in [P0, P1] {
        let mut state = herald_game(caster, 8);
        put(
            &mut state,
            caster.opponent(),
            "Sphere of Resistance",
            Zone::Battlefield,
        );
        let spell = put(&mut state, caster, "Stonecoil Serpent", Zone::Hand);
        // X=0 costs one. Only X=7 costs zero, so the engine chooses it directly.
        cast(&mut state, spell, &[]);
        check_stack_x(&mut state, spell, 7, 7);
        settled(&mut state);
        assert_eq!(state.objects.get(spell).counters.plus1_plus1, 7);
    }
}

#[test]
fn herald_prices_debt_by_its_color_and_preserves_both_payable_ranges() {
    for caster in [P0, P1] {
        for lattice in [false, true] {
            let mut state = herald_game(caster, 3);
            if lattice {
                put(&mut state, caster, "Mycosynth Lattice", Zone::Battlefield);
            }
            let spell = put(&mut state, caster, "Debt to the Deathless", Zone::Hand);
            pool(
                &mut state,
                caster,
                &[ManaColor::W, ManaColor::W, ManaColor::B, ManaColor::B],
                1,
            );
            cast(&mut state, spell, &[]);
            // X=2 costs six. Colorless X=3 and X=4 cost four and five.
            let values: &[u16] = if lattice { &[0, 1, 3, 4] } else { &[0, 1] };
            check_x_menu(&mut state, caster, spell, values.len());
            for (index, &x) in values.iter().enumerate() {
                let mut game = restored(&state);
                act(&mut game, Action::ChooseEffectOption(index as u16));
                check_stack_x(&mut game, spell, x, 4 + x);
                assert_eq!(engine::object_color_mask(&game, spell) == 0, lattice);
                let spent = 4 + x - if lattice && x >= 3 { 3 } else { 0 };
                assert_eq!(
                    game.players[caster.index()]
                        .mana_pool
                        .iter()
                        .copied()
                        .sum::<u8>(),
                    (5 - spent) as u8
                );
                settled(&mut game);
                let drain = 2 * i32::from(x);
                assert_eq!(game.players[caster.index()].life, 20 + drain);
                assert_eq!(game.players[caster.opponent().index()].life, 20 - drain);
            }
        }
    }
}

// March is the wide-X spell registered alongside Herald in the Popular build.
#[cfg(feature = "popular-202612-fixtures")]
#[test]
fn herald_preserves_the_gap_and_wide_announcements_for_march() {
    for caster in [P0, P1] {
        for (generic, options, index, x, left) in
            [(4, 7, 5, 6, 1), (4, 7, 6, 7, 0), (253, 257, 256, 256, 0)]
        {
            let mut state = herald_game(caster, 3);
            put(&mut state, caster, "Mycosynth Lattice", Zone::Battlefield);
            let petal = put(
                &mut state,
                caster.opponent(),
                "Lotus Petal",
                Zone::Battlefield,
            );
            let spell = put(
                &mut state,
                caster,
                "March of Otherworldly Light",
                Zone::Hand,
            );
            pool(&mut state, caster, &[ManaColor::W], generic);
            cast(&mut state, spell, &[Target::Object(petal)]);
            // With five mana X=5 fails, then X=6 and X=7 fit again.
            // With 254 mana the range is continuous and reaches X=256.
            check_x_menu(&mut state, caster, spell, options);
            let mut replay = restored(&state);
            act(&mut replay, Action::ChooseEffectOption(index));
            let mut game = restored(&replay);
            check_stack_x(&mut game, spell, x, x + 1);
            assert_eq!(
                game.players[caster.index()]
                    .mana_pool
                    .iter()
                    .copied()
                    .sum::<u8>(),
                left
            );
            settled(&mut game);
            assert_eq!(zone(&game, petal), Zone::Exile);
        }
    }
}

#[test]
fn herald_keeps_a_dominate_target_when_only_a_larger_x_is_payable() {
    for caster in [P0, P1] {
        let mut state = herald_game(caster, 3);
        put(&mut state, caster, "Mycosynth Lattice", Zone::Battlefield);
        let target = put(
            &mut state,
            caster.opponent(),
            "Hypnotic Specter",
            Zone::Battlefield,
        );
        let spell = put(&mut state, caster, "Dominate", Zone::Hand);
        // The Specter requires at least X=3. That costs six, but X=4 costs four.
        pool(&mut state, caster, &[ManaColor::U; 2], 2);
        cast(&mut state, spell, &[Target::Object(target)]);
        check_stack_x(&mut state, spell, 4, 7);
        assert_eq!(state.players[caster.index()].mana_pool, [0; 6]);
        settled(&mut state);
        assert_eq!(state.objects.get(target).controller, caster);
    }
}

#[test]
fn herald_allows_exile_prefixes_across_a_gap_but_only_payable_counts_can_finish() {
    for caster in [P0, P1] {
        for available in [5, 6] {
            let mut state = herald_game(caster, 3);
            put(&mut state, caster, "Mycosynth Lattice", Zone::Battlefield);
            let spell = put(&mut state, caster, "Skeletal Scrying", Zone::Hand);
            let cards = (0..available)
                .map(|_| put(&mut state, caster, "Swamp", Zone::Graveyard))
                .collect::<Vec<_>>();
            pool(&mut state, caster, &[ManaColor::B], 3);
            cast(&mut state, spell, &[]);
            // X=4 and 5 cost too much. Only six cards can bridge the gap.
            let x = if available == 6 { 6 } else { 3 };
            for (chosen, &card) in cards.iter().take(x).enumerate() {
                let Decision::ChooseEffectTargets {
                    legal_targets,
                    selected_count,
                    can_finish,
                    ..
                } = next(&mut state)
                else {
                    panic!("missing Scrying choice after {chosen} cards");
                };
                assert_eq!(usize::from(selected_count), chosen);
                assert_eq!(can_finish, chosen <= 3);
                assert!(legal_targets.contains(&Target::Object(card)));
                if chosen == 3 {
                    // Either three or six is affordable, but only three
                    // cards have actually been selected in this save.
                    let mut stopped = state.clone();
                    act(&mut stopped, Action::FinishEffectSelection);
                    let mut forged = stopped.clone();
                    forged.engine.pending_cast.as_mut().unwrap().x_value = Some(6);
                    assert_x_restore_halts(&forged);
                    let mut replay = restored(&stopped);
                    check_stack_x(&mut replay, spell, 3, 4);
                    assert_eq!(zone(&replay, card), Zone::Graveyard);
                }
                if !can_finish {
                    state = restored(&state);
                    let mut invalid = state.clone();
                    let _ = next(&mut invalid);
                    assert!(engine::step(&mut invalid, Action::FinishEffectSelection).is_err());
                    let mut forged = state.clone();
                    forged
                        .engine
                        .pending_cast
                        .as_mut()
                        .unwrap()
                        .escape_exile_finished_v1 = true;
                    assert_x_restore_halts(&forged);
                }
                act(&mut state, Action::ChooseEffectTarget(Target::Object(card)));
            }
            check_stack_x(&mut state, spell, x as u16, x as u16 + 1);
            assert_eq!(state.players[caster.index()].mana_pool, [0; 6]);
            assert_eq!(
                cards
                    .iter()
                    .filter(|&&card| zone(&state, card) == Zone::Exile)
                    .count(),
                x
            );
            settled(&mut state);
            assert_eq!(state.players[caster.index()].hand.len(), x);
            assert_eq!(state.players[caster.index()].life, 20 - x as i32);
        }
    }
}

#[test]
fn flash_of_insight_restore_binds_x_to_the_selected_blue_cards() {
    for caster in [P0, P1] {
        let mut state = herald_game(caster, 0);
        let spell = put(&mut state, caster, "Flash of Insight", Zone::Graveyard);
        let first = put(&mut state, caster, "Ponder", Zone::Graveyard);
        let second = put(&mut state, caster, "Brainstorm", Zone::Graveyard);
        pool(&mut state, caster, &[ManaColor::U], 1);
        cast(&mut state, spell, &[]);
        act(
            &mut state,
            Action::ChooseEffectTarget(Target::Object(first)),
        );
        act(&mut state, Action::FinishEffectSelection);
        let mut forged = state.clone();
        forged.engine.pending_cast.as_mut().unwrap().x_value = Some(2);
        assert_x_restore_halts(&forged);
        let mut replay = restored(&state);
        check_stack_x(&mut replay, spell, 1, 3);
        assert_eq!(zone(&replay, first), Zone::Exile);
        assert_eq!(zone(&replay, second), Zone::Graveyard);
    }
}

#[test]
fn herald_requires_enough_graveyard_cards_for_a_discount_only_scrying_offer() {
    for caster in [P0, P1] {
        let mut state = herald_game(caster, 7);
        put(&mut state, caster, "Mycosynth Lattice", Zone::Battlefield);
        put(
            &mut state,
            caster.opponent(),
            "Sphere of Resistance",
            Zone::Battlefield,
        );
        let spell = put(&mut state, caster, "Skeletal Scrying", Zone::Hand);
        pool(&mut state, caster, &[ManaColor::B], 0);
        for _ in 0..5 {
            put(&mut state, caster, "Swamp", Zone::Graveyard);
        }
        // Even X=0 is taxed. Only X=6 can be paid with the one black mana.
        assert!(!castable(&mut state, spell));
        put(&mut state, caster, "Swamp", Zone::Graveyard);
        cast(&mut state, spell, &[]);
        for _ in 0..6 {
            let Decision::ChooseEffectTargets {
                legal_targets,
                can_finish,
                ..
            } = next(&mut state)
            else {
                panic!("expected to choose another graveyard card");
            };
            assert!(!can_finish);
            act(&mut state, Action::ChooseEffectTarget(legal_targets[0]));
        }
        check_stack_x(&mut state, spell, 6, 7);
        assert_eq!(state.players[caster.index()].mana_pool, [0; 6]);
    }
}

#[test]
fn herald_does_not_count_life_x_toward_toxic_deluges_mana_value() {
    for caster in [P0, P1] {
        let mut state = herald_game(caster, 3);
        put(&mut state, caster, "Mycosynth Lattice", Zone::Battlefield);
        let spell = put(&mut state, caster, "Toxic Deluge", Zone::Hand);
        pool(&mut state, caster, &[ManaColor::B], 1);
        assert!(!castable(&mut state, spell));
        pool(&mut state, caster, &[], 1);
        cast(&mut state, spell, &[]);
        check_x_menu(&mut state, caster, spell, 21);
        act(&mut state, Action::ChooseEffectOption(7));
        check_stack_x(&mut state, spell, 7, 3);
        assert_eq!(state.players[caster.index()].mana_pool, [0; 6]);
        assert_eq!(state.players[caster.index()].life, 13);
    }
}

#[test]
fn eldrazi_linebreaker_gives_haste_and_plus_x_at_the_beginning_of_combat() {
    let mut state = islands();
    put(&mut state, P0, "Eldrazi Linebreaker", Zone::Battlefield);
    put(&mut state, P0, "Thought-Knot Seer", Zone::Battlefield);
    let elves = put(&mut state, P0, "Llanowar Elves", Zone::Battlefield);
    run_until(
        &mut state,
        |state| state.step == Step::DeclareAttackers,
        |_, decision| match decision {
            Decision::ChooseTargets { legal_targets, .. } => {
                assert!(legal_targets.contains(&Target::Object(elves)));
                Some(Action::ChooseTarget(Target::Object(elves)))
            }
            _ => None,
        },
    );
    assert_eq!(power_toughness(&state, elves), (3, 1), "two Eldrazi");
    assert!(engine::has_effective_keyword(
        &state,
        elves,
        Keywords::HASTE
    ));
}

#[test]
fn wastescape_battlemage_green_kicker_exiles_an_artifact_or_enchantment() {
    wastescape(true, false);
}

#[test]
fn wastescape_battlemage_blue_kicker_bounces_a_creature() {
    wastescape(false, true);
}

#[test]
fn wastescape_battlemage_takes_both_kickers() {
    wastescape(true, true);
}

/// Casts Wastescape Battlemage with the chosen kickers against an opposing
/// enchantment and creature.
fn wastescape(kick_green: bool, kick_blue: bool) {
    let mut state = islands();
    let beanstalk = put(&mut state, P1, "Up the Beanstalk", Zone::Battlefield);
    let angler = put(&mut state, P1, "Gurmag Angler", Zone::Battlefield);
    let mage = put(&mut state, P0, "Wastescape Battlemage", Zone::Hand);
    pool(
        &mut state,
        P0,
        &[ManaColor::C, ManaColor::G, ManaColor::U],
        2,
    );
    cast(&mut state, mage, &[]);
    settle_with(&mut state, |_, decision| match decision {
        Decision::ChooseCastMode { .. } => Action::ChooseCastMode(if kick_blue {
            CastMode::Alternative
        } else {
            CastMode::Normal
        }),
        Decision::ChooseKicker { .. } => Action::ChooseKicker(kick_green),
        Decision::ChooseTargets { legal_targets, .. } => {
            if legal_targets.contains(&Target::Object(beanstalk)) {
                Action::ChooseTarget(Target::Object(beanstalk))
            } else {
                Action::ChooseTarget(Target::Object(angler))
            }
        }
        other => first_answer(other),
    });
    assert_eq!(zone(&state, mage), Zone::Battlefield);
    assert_eq!(
        zone(&state, beanstalk) == Zone::Exile,
        kick_green,
        "{kick_green} {kick_blue}"
    );
    assert_eq!(
        zone(&state, angler) == Zone::Hand,
        kick_blue,
        "{kick_green} {kick_blue}"
    );
}

#[test]
fn ajani_makes_a_cat_warrior_and_transforms_when_another_cat_dies() {
    let mut state = islands();
    let ajani = put(&mut state, P0, "Ajani, Nacatl Pariah", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::W], 1);
    cast(&mut state, ajani, &[]);
    settled(&mut state);
    let cats = named(&state, P0, "Cat Warrior Token");
    assert_eq!(cats.len(), 1);
    assert_eq!(power_toughness(&state, cats[0]), (2, 1));
    event::propose_and_commit(
        &mut state,
        ProposedEvent::zone_change(cats[0], Zone::Graveyard),
    );
    settle_with(&mut state, |_, decision| match decision {
        Decision::ChooseEffectOption { option_count, .. } => {
            assert_eq!(option_count, 2, "may");
            Action::ChooseEffectOption(0)
        }
        other => first_answer(other),
    });
    let live = state.objects.get(ajani);
    assert_eq!(live.zone, Zone::Battlefield);
    assert_eq!(live.v4.face_index, 1);
    assert!(engine::object_has_type(
        &state,
        ajani,
        CardType::Planeswalker
    ));
    assert_eq!(mtg_kernel::planeswalker_v1::loyalty(&state, ajani), Some(3));
}

/// Ajani, Nacatl Avenger on P0's battlefield.
fn avenger(state: &mut GameState) -> ObjectId {
    let ajani = put(state, P0, "Ajani, Nacatl Pariah", Zone::Battlefield);
    event::propose_and_commit(state, ProposedEvent::zone_change(ajani, Zone::Exile));
    event::propose_and_commit(
        state,
        ProposedEvent::transformed_battlefield_return(ajani, 1, P0),
    );
    settled(state);
    assert_eq!(state.objects.get(ajani).v4.face_index, 1);
    ajani
}

#[test]
fn ajani_nacatl_avenger_plus_two_and_zero() {
    let mut state = islands();
    let ajani = avenger(&mut state);
    let ocelot = put(&mut state, P0, "Ocelot Pride", Zone::Battlefield);
    let elves = put(&mut state, P0, "Llanowar Elves", Zone::Battlefield);
    activate(&mut state, ajani, 0, &[]);
    settled(&mut state);
    assert_eq!(state.objects.get(ocelot).counters.plus1_plus1, 1, "a Cat");
    assert_eq!(state.objects.get(elves).counters.plus1_plus1, 0);
    assert_eq!(mtg_kernel::planeswalker_v1::loyalty(&state, ajani), Some(5));

    // 0 without another red permanent: only the token.
    let mut state = islands();
    let ajani = avenger(&mut state);
    activate(&mut state, ajani, 1, &[]);
    settled(&mut state);
    assert_eq!(named(&state, P0, "Cat Warrior Token").len(), 1);
    assert_eq!(state.players[1].life, 20);

    // With a red permanent: damage equal to the number of creatures.
    let mut state = islands();
    let ajani = avenger(&mut state);
    put(&mut state, P0, "Amped Raptor", Zone::Battlefield);
    activate(&mut state, ajani, 1, &[]);
    settle_with(&mut state, |_, decision| match decision {
        Decision::ChooseTargets { legal_targets, .. } => {
            assert!(legal_targets.contains(&Target::Player(P1)));
            Action::ChooseTarget(Target::Player(P1))
        }
        other => first_answer(other),
    });
    assert_eq!(state.players[1].life, 18, "Raptor and the new Cat Warrior");
}

#[test]
fn ajani_nacatl_avenger_minus_four_keeps_one_permanent_of_each_type() {
    let mut state = islands();
    let ajani = avenger(&mut state);
    for _ in 0..2 {
        activate(&mut state, ajani, 0, &[]);
        settled(&mut state);
        state
            .objects
            .get_mut(ajani)
            .v4
            .ability_uses_this_turn
            .clear();
    }
    let elves = put(&mut state, P1, "Llanowar Elves", Zone::Battlefield);
    let angler = put(&mut state, P1, "Gurmag Angler", Zone::Battlefield);
    let beanstalk = put(&mut state, P1, "Up the Beanstalk", Zone::Battlefield);
    let island = put(&mut state, P1, "Island", Zone::Battlefield);
    activate(&mut state, ajani, 2, &[]);
    settle_with(&mut state, |_, decision| match decision {
        Decision::ChooseEffectTargets {
            player,
            legal_targets,
            ..
        } => {
            assert_eq!(player, P1);
            if legal_targets.contains(&Target::Object(angler)) {
                Action::ChooseEffectTarget(Target::Object(angler))
            } else {
                Action::ChooseEffectTarget(legal_targets[0])
            }
        }
        other => first_answer(other),
    });
    assert_eq!(zone(&state, angler), Zone::Battlefield, "kept creature");
    assert_eq!(
        zone(&state, beanstalk),
        Zone::Battlefield,
        "kept enchantment"
    );
    assert_eq!(zone(&state, elves), Zone::Graveyard);
    assert_eq!(zone(&state, island), Zone::Battlefield, "lands stay");
}

#[test]
fn amped_raptor_gets_energy_and_casts_the_exiled_card_for_energy() {
    let mut state = game(&["Island", "Lightning Bolt", "Island"]);
    let bolt = state.players[0].library[1];
    let raptor = put(&mut state, P0, "Amped Raptor", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::R], 1);
    cast(&mut state, raptor, &[]);
    settle_with(&mut state, |_, decision| match decision {
        Decision::ChooseEffectOption { option_count, .. } => {
            assert_eq!(option_count, 2, "cast or decline");
            Action::ChooseEffectOption(0)
        }
        Decision::ChooseEffectTargets { legal_targets, .. }
            if legal_targets == vec![Target::Object(bolt)] =>
        {
            Action::ChooseEffectTarget(Target::Object(bolt))
        }
        Decision::ChooseTargets { .. } => Action::ChooseTarget(Target::Player(P1)),
        other => first_answer(other),
    });
    assert_eq!(state.players[1].life, 17, "the Bolt was cast");
    assert_eq!(zone(&state, bolt), Zone::Graveyard);
    assert_eq!(energy(&state, P0), 1, "two, less its mana value");
    assert_eq!(state.exile.len(), 1, "the Island stays exiled");
}

#[test]
fn amped_raptor_put_onto_the_battlefield_only_gets_energy() {
    let mut state = game(&["Lightning Bolt", "Island"]);
    let bolt = state.players[0].library[0];
    let raptor = put(&mut state, P0, "Amped Raptor", Zone::Hand);
    event::propose_and_commit(
        &mut state,
        ProposedEvent::zone_change(raptor, Zone::Battlefield),
    );
    settled(&mut state);
    assert_eq!(energy(&state, P0), 2);
    assert_eq!(zone(&state, bolt), Zone::Library, "not cast from hand");
}

#[test]
fn guide_of_souls_gains_life_and_energy_and_makes_an_angel() {
    let mut state = islands();
    let guide = put(&mut state, P0, "Guide of Souls", Zone::Battlefield);
    let elves = put(&mut state, P0, "Llanowar Elves", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::G], 0);
    cast(&mut state, elves, &[]);
    settled(&mut state);
    assert_eq!(state.players[0].life, 21);
    assert_eq!(energy(&state, P0), 1);
    event::propose_and_commit(
        &mut state,
        ProposedEvent::zone_change(guide, Zone::Graveyard),
    );
    let guide = put(&mut state, P0, "Guide of Souls", Zone::Battlefield);
    let angler = put(&mut state, P0, "Gurmag Angler", Zone::Battlefield);
    pool(&mut state, P0, &[], 0);
    // Two more energy from a token and a creature entering.
    for name in ["Kessig Flamebreather", "Llanowar Elves"] {
        let creature = put(&mut state, P0, name, Zone::Hand);
        event::propose_and_commit(
            &mut state,
            ProposedEvent::zone_change(creature, Zone::Battlefield),
        );
        settled(&mut state);
    }
    assert_eq!(energy(&state, P0), 3);
    attack_with(&mut state, vec![angler], |_, decision| match decision {
        Decision::ChooseEffectOption { .. } => Some(Action::ChooseEffectOption(0)),
        Decision::ChooseTargets { .. } => Some(Action::ChooseTarget(Target::Object(angler))),
        _ => None,
    });
    assert_eq!(energy(&state, P0), 0);
    assert_eq!(state.objects.get(angler).counters.plus1_plus1, 2);
    assert!(engine::has_effective_keyword(
        &state,
        angler,
        Keywords::FLYING
    ));
    assert!(engine::has_effective_subtype(
        &state,
        angler,
        Subtype::Angel
    ));
    assert_eq!(zone(&state, guide), Zone::Battlefield);
}

#[test]
fn guide_of_souls_targets_before_priority_after_paying_energy() {
    let mut state = islands();
    let guide = put(&mut state, P0, "Guide of Souls", Zone::Battlefield);
    let angler = put(&mut state, P0, "Gurmag Angler", Zone::Battlefield);
    let stifle = put(&mut state, P1, "Stifle", Zone::Hand);
    put(&mut state, P1, "Island", Zone::Battlefield);
    state.eternal_v1.get_or_insert_with(Default::default).energy[0] = 3;
    pass_until(&mut state, |state| state.step == Step::DeclareAttackers);
    act(&mut state, Action::DeclareAttackers(vec![angler]));
    assert_eq!(
        settle(&mut state),
        Some(Decision::ChooseEffectOption {
            player: P0,
            source: guide,
            option_count: 2,
        })
    );

    let mut declined = restored(&state);
    act(&mut declined, Action::ChooseEffectOption(1));
    assert!(matches!(
        next(&mut declined),
        Decision::CastSpellOrPass { player: P0, .. }
    ));
    assert_eq!(energy(&declined, P0), 3);
    assert!(declined.stack.is_empty());
    assert!(declined.engine.pending_triggers.is_empty());

    act(&mut state, Action::ChooseEffectOption(0));
    // Do not pass priority or declare blockers to make the target prompt appear.
    let target = Target::Object(angler);
    let prompt = Decision::ChooseTargets {
        player: P0,
        spell: guide,
        remaining: 1,
        legal_targets: vec![target],
        can_finish: false,
    };
    assert_eq!(next(&mut state), prompt);
    assert_eq!(energy(&state, P0), 0);
    let mut replay = restored(&state);
    assert_eq!(next(&mut replay), prompt);

    // The opponent can counter the new ability after its target is chosen.
    // Countering it does not refund the energy or grant any upgrades.
    let mut countered = restored(&state);
    act(&mut countered, Action::ChooseTarget(target));
    assert!(matches!(
        next(&mut countered),
        Decision::CastSpellOrPass { player: P0, .. }
    ));
    let ability = top_trigger(&countered).unwrap();
    act(&mut countered, Action::Pass);
    assert!(matches!(
        next(&mut countered),
        Decision::CastSpellOrPass { player: P1, .. }
    ));
    cast(&mut countered, stifle, &[ability]);
    settled(&mut countered);
    assert_eq!(countered.step, Step::DeclareAttackers);
    assert_eq!(zone(&countered, stifle), Zone::Graveyard);
    assert_eq!(energy(&countered, P0), 0);
    assert_eq!(countered.objects.get(angler).counters.plus1_plus1, 0);
    assert!(!engine::has_effective_keyword(
        &countered,
        angler,
        Keywords::FLYING
    ));
    assert!(!engine::has_effective_subtype(
        &countered,
        angler,
        Subtype::Angel
    ));

    for game in [&mut state, &mut replay] {
        act(game, Action::ChooseTarget(target));
        assert!(matches!(
            next(game),
            Decision::CastSpellOrPass { player: P0, .. }
        ));
        assert_eq!(game.step, Step::DeclareAttackers);
        assert_eq!(game.stack.len(), 1);
        let trigger = game.stack.last().unwrap();
        assert_eq!(trigger.kind, StackItemKind::TriggeredAbility);
        assert_eq!(trigger.source, guide);
        assert_eq!(trigger.targets, vec![target]);
        assert_eq!(game.objects.get(angler).counters.plus1_plus1, 0);
        settled(game);
        assert_eq!(game.step, Step::DeclareAttackers);
        assert_eq!(game.objects.get(angler).counters.plus1_plus1, 2);
        assert!(engine::has_effective_keyword(
            game,
            angler,
            Keywords::FLYING
        ));
        assert!(engine::has_effective_subtype(game, angler, Subtype::Angel));
    }
    assert_eq!(state.state_hash(), replay.state_hash());
}

#[test]
fn ocelot_pride_makes_a_cat_after_life_gain_and_copies_tokens_with_the_citys_blessing() {
    let mut state = islands();
    put(&mut state, P0, "Ocelot Pride", Zone::Battlefield);
    run_until(&mut state, |state| state.step == Step::Main2, |_, _| None);
    run_until(&mut state, |state| state.active_player == P1, |_, _| None);
    assert!(named(&state, P0, "Cat Token").is_empty(), "no life gained");

    let mut state = islands();
    put(&mut state, P0, "Ocelot Pride", Zone::Battlefield);
    event::propose_and_commit(&mut state, ProposedEvent::life_gain(P0, 1));
    run_until(&mut state, |state| state.active_player == P1, |_, _| None);
    assert_eq!(named(&state, P0, "Cat Token").len(), 1);

    // With ten permanents: the city's blessing copies this turn's tokens.
    let mut state = islands();
    put(&mut state, P0, "Ocelot Pride", Zone::Battlefield);
    for _ in 0..9 {
        put(&mut state, P0, "Island", Zone::Battlefield);
    }
    event::propose_and_commit(
        &mut state,
        ProposedEvent::create_token(id("Cat Warrior Token"), P0),
    );
    event::propose_and_commit(&mut state, ProposedEvent::life_gain(P0, 1));
    run_until(&mut state, |state| state.active_player == P1, |_, _| None);
    assert_eq!(named(&state, P0, "Cat Warrior Token").len(), 2);
    assert_eq!(named(&state, P0, "Cat Token").len(), 2);
}

#[test]
fn phelia_exiles_a_permanent_that_returns_at_the_end_step() {
    // An opponent's creature returns under its owner's control.
    let mut state = islands();
    let phelia = put(
        &mut state,
        P0,
        "Phelia, Exuberant Shepherd",
        Zone::Battlefield,
    );
    let angler = put(&mut state, P1, "Gurmag Angler", Zone::Battlefield);
    attack_with(&mut state, vec![phelia], |_, decision| match decision {
        Decision::ChooseTargets { legal_targets, .. } => {
            assert!(!legal_targets.contains(&Target::Object(phelia)), "other");
            Some(Action::ChooseTarget(Target::Object(angler)))
        }
        _ => None,
    });
    assert_eq!(zone(&state, angler), Zone::Exile);
    run_until(&mut state, |state| state.active_player == P1, |_, _| None);
    assert_eq!(zone(&state, angler), Zone::Battlefield);
    assert_eq!(state.objects.get(angler).controller, P1);
    assert_eq!(state.objects.get(phelia).counters.plus1_plus1, 0);

    // One of P0's returns under P0's control: Phelia gets a counter.
    let mut state = islands();
    let phelia = put(
        &mut state,
        P0,
        "Phelia, Exuberant Shepherd",
        Zone::Battlefield,
    );
    let beanstalk = put(&mut state, P0, "Up the Beanstalk", Zone::Battlefield);
    attack_with(&mut state, vec![phelia], |_, decision| match decision {
        Decision::ChooseTargets { .. } => Some(Action::ChooseTarget(Target::Object(beanstalk))),
        _ => None,
    });
    run_until(&mut state, |state| state.active_player == P1, |_, _| None);
    assert_eq!(zone(&state, beanstalk), Zone::Battlefield);
    assert_eq!(state.objects.get(phelia).counters.plus1_plus1, 1);
}

#[test]
fn phlage_is_sacrificed_unless_it_escaped_and_deals_three_on_entry_and_attack() {
    let mut state = islands();
    let phlage = put(&mut state, P0, "Phlage, Titan of Fire's Fury", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::R, ManaColor::W], 1);
    cast(&mut state, phlage, &[]);
    settle_with(&mut state, |_, decision| match decision {
        Decision::ChooseTargets { .. } => Action::ChooseTarget(Target::Player(P1)),
        other => first_answer(other),
    });
    assert_eq!(zone(&state, phlage), Zone::Graveyard, "sacrificed");
    assert_eq!(state.players[1].life, 17);
    assert_eq!(state.players[0].life, 23);

    // Escaped: it stays, and attacking deals 3 more.
    for _ in 0..5 {
        put(&mut state, P0, "Island", Zone::Graveyard);
    }
    pool(
        &mut state,
        P0,
        &[ManaColor::R, ManaColor::R, ManaColor::W, ManaColor::W],
        0,
    );
    cast(&mut state, phlage, &[]);
    settle_with(&mut state, |_, decision| match decision {
        Decision::ChooseTargets { .. } => Action::ChooseTarget(Target::Player(P1)),
        other => first_answer(other),
    });
    assert_eq!(zone(&state, phlage), Zone::Battlefield, "escaped");
    assert_eq!(state.players[1].life, 14);
    state.objects.get_mut(phlage).summoning_sick = false;
    attack_with(&mut state, vec![phlage], |_, decision| match decision {
        Decision::ChooseTargets { .. } => Some(Action::ChooseTarget(Target::Player(P1))),
        _ => None,
    });
    assert_eq!(state.players[1].life, 14 - 3 - 6, "trigger and combat");
}

#[test]
fn quantum_riddler_draws_one_more_while_its_controller_holds_one_card_or_none() {
    let mut state = islands();
    let riddler = put(&mut state, P0, "Quantum Riddler", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::U, ManaColor::U], 3);
    cast(&mut state, riddler, &[]);
    settle_first(&mut state);
    assert_eq!(state.players[0].hand.len(), 2, "draw one, plus one");
    // Two cards in hand: no extra card.
    event::propose_and_commit(&mut state, ProposedEvent::draw(P0));
    assert_eq!(state.players[0].hand.len(), 3);
    // The opponent draws normally.
    event::propose_and_commit(&mut state, ProposedEvent::draw(P1));
    assert_eq!(state.players[1].hand.len(), 1);
}

fn cast_jace_for_riddler(state: &mut GameState, drawer: PlayerId) {
    let jace = put(state, drawer, "Jace, Wielder of Mysteries", Zone::Hand);
    pool(
        state,
        drawer,
        &[ManaColor::U, ManaColor::U, ManaColor::U],
        1,
    );
    cast(state, jace, &[]);
    settled(state);
    assert_eq!(zone(state, jace), Zone::Battlefield);
    assert_eq!(state.players[drawer.index()].mana_pool, [0; 6]);
}

fn cast_riddler_with_warp(state: &mut GameState, drawer: PlayerId) -> ObjectId {
    let riddler = put(state, drawer, "Quantum Riddler", Zone::Hand);
    pool(state, drawer, &[ManaColor::U], 1);
    cast(state, riddler, &[]);
    riddler
}

fn riddler_draws_since(state: &GameState, start: usize, drawer: PlayerId) -> Vec<Option<ObjectId>> {
    state.engine.event_history[start..]
        .iter()
        .filter_map(|event| match event {
            CommittedEvent::Draw { player, object } if *player == drawer => Some(*object),
            _ => None,
        })
        .collect()
}

#[test]
fn quantum_riddler_stops_extra_draws_on_an_initial_jace_win_both_seats() {
    for drawer in [P0, P1] {
        for jace in [true, false] {
            let mut state = game(&[]);
            state.active_player = drawer;
            state.priority_player = drawer;
            if jace {
                cast_jace_for_riddler(&mut state, drawer);
            }

            let start = state.engine.event_history.len();
            let riddler = cast_riddler_with_warp(&mut state, drawer);
            let winner = if jace { drawer } else { drawer.opponent() };
            assert_eq!(
                settle(&mut state),
                Some(Decision::GameOver {
                    winner: Some(winner)
                })
            );
            assert_eq!(zone(&state, riddler), Zone::Battlefield);
            assert_eq!(state.players[drawer.index()].mana_pool, [0; 6]);
            assert_eq!(
                riddler_draws_since(&state, start, drawer),
                vec![None; if jace { 1 } else { 2 }]
            );
        }
    }
}

#[test]
fn quantum_riddler_stops_remaining_extra_draws_when_an_extra_wins_both_seats() {
    for drawer in [P0, P1] {
        let mut state = game(&["Island"; 3]);
        state.active_player = drawer;
        state.priority_player = drawer;
        cast_jace_for_riddler(&mut state, drawer);

        let first = cast_riddler_with_warp(&mut state, drawer);
        settled(&mut state);
        assert_eq!(zone(&state, first), Zone::Battlefield);
        assert_eq!(state.players[drawer.index()].hand.len(), 2);
        let island = state.players[drawer.index()].hand[0];
        act(&mut state, Action::PlayLand(island));
        settled(&mut state);
        assert_eq!(state.players[drawer.index()].hand.len(), 1);
        assert_eq!(state.players[drawer.index()].library.len(), 1);
        let last = state.players[drawer.index()].library[0];

        let start = state.engine.event_history.len();
        let second = cast_riddler_with_warp(&mut state, drawer);
        assert_eq!(
            settle(&mut state),
            Some(Decision::GameOver {
                winner: Some(drawer)
            })
        );
        assert_eq!(zone(&state, first), Zone::Battlefield);
        assert_eq!(zone(&state, second), Zone::Battlefield);
        assert_eq!(state.players[drawer.index()].mana_pool, [0; 6]);
        assert_eq!(
            riddler_draws_since(&state, start, drawer),
            vec![Some(last), None]
        );
    }
}

#[test]
fn quantum_riddler_turn_draw_offers_jace_or_hullbreacher_after_the_exempt_draw_both_seats() {
    for drawer in [P0, P1] {
        let opponent = drawer.opponent();
        let mut state = game(&["Island"; 3]);
        state.active_player = drawer;
        state.priority_player = drawer;
        cast_jace_for_riddler(&mut state, drawer);

        let riddler = put(&mut state, drawer, "Quantum Riddler", Zone::Hand);
        pool(&mut state, drawer, &[ManaColor::U, ManaColor::U], 3);
        cast(&mut state, riddler, &[]);
        assert!(
            matches!(next(&mut state), Decision::ChooseCastMode { spell, .. } if spell == riddler)
        );
        act(&mut state, Action::ChooseCastMode(CastMode::Normal));
        settled(&mut state);
        assert_eq!(state.players[drawer.index()].hand.len(), 2);
        let island = state.players[drawer.index()].hand[0];
        act(&mut state, Action::PlayLand(island));
        settled(&mut state);
        let [last_card] = state.players[drawer.index()].library.as_slice() else {
            panic!("Riddler's entry should leave one card in the library");
        };
        let last_card = *last_card;

        pass_until(&mut state, |s| {
            s.active_player == opponent && s.step == Step::Main1
        });
        let hullbreacher = put(&mut state, opponent, "Hullbreacher", Zone::Hand);
        pool(&mut state, opponent, &[ManaColor::U], 2);
        cast(&mut state, hullbreacher, &[]);
        settled(&mut state);
        assert_eq!(zone(&state, hullbreacher), Zone::Battlefield);
        let start = state.engine.event_history.len();
        pass_until(&mut state, |s| {
            s.active_player == drawer && s.step == Step::Draw
        });
        let decision = next(&mut state);
        assert_eq!(
            riddler_draws_since(&state, start, drawer),
            [Some(last_card)]
        );
        assert!(state.players[drawer.index()].library.is_empty());
        assert!(state.players[drawer.index()].hand.contains(&last_card));
        assert!(
            named(&state, opponent, "Treasure Token").is_empty(),
            "the extra draw needs its player's choice before Hullbreacher creates a Treasure"
        );

        let actions = match &decision {
            Decision::ChooseEffectOption {
                player,
                option_count: 2,
                ..
            } if *player == drawer => {
                vec![Action::ChooseEffectOption(0), Action::ChooseEffectOption(1)]
            }
            Decision::ChooseEffectTargets {
                player,
                legal_targets,
                can_finish,
                ..
            } if *player == drawer => legal_targets
                .iter()
                .cloned()
                .map(Action::ChooseEffectTarget)
                .chain(can_finish.then_some(Action::FinishEffectSelection))
                .collect(),
            _ => panic!("expected the drawer's replacement choice, got {decision:?}"),
        };
        assert_eq!(actions.len(), 2);
        let saved = serde_json::to_vec(&state).unwrap();
        let mut outcomes = Vec::new();
        for action in actions {
            let mut original = state.clone();
            let mut restored: GameState = serde_json::from_slice(&saved).unwrap();
            for branch in [&mut original, &mut restored] {
                assert_eq!(next(branch), decision);
                act(branch, action.clone());
            }
            let after = next(&mut original);
            assert_eq!(next(&mut restored), after);
            assert_eq!(restored.state_hash(), original.state_hash());
            let won = match after {
                Decision::GameOver { winner: Some(p) } if p == drawer => true,
                Decision::CastSpellOrPass { .. } => false,
                other => panic!("unexpected outcome of the chosen replacement: {other:?}"),
            };
            outcomes.push((won, named(&original, opponent, "Treasure Token").len()));
        }
        outcomes.sort_unstable();
        assert_eq!(outcomes, [(false, 1), (true, 0)]);
    }
}

// ---- Activated draws with Quantum Riddler (#1504) ------------------------------

const ISSUE1504_JACE: &str = "Jace, Wielder of Mysteries";

/// `drawer`'s first main phase with `riddlers` Quantum Riddlers and `hand`
/// Islands in hand. When `contested`, `drawer` has cast Jace, Wielder of
/// Mysteries and the opponent has Hullbreacher.
fn issue1504_game(
    drawer: PlayerId,
    library: &[&str],
    riddlers: usize,
    hand: usize,
    contested: bool,
) -> GameState {
    let mut state = game(library);
    state.active_player = drawer;
    state.priority_player = drawer;
    if contested {
        cast_jace_for_riddler(&mut state, drawer);
        put(
            &mut state,
            drawer.opponent(),
            "Hullbreacher",
            Zone::Battlefield,
        );
    }
    for _ in 0..riddlers {
        put(&mut state, drawer, "Quantum Riddler", Zone::Battlefield);
    }
    for _ in 0..hand {
        put(&mut state, drawer, "Island", Zone::Hand);
    }
    state
}

/// How many cards `name`'s draw prints.
fn issue1504_printed(name: &str) -> usize {
    match name {
        "Griselbrand" => 7,
        "Ancestral Recall" => 3,
        _ => 1,
    }
}

/// Pays for `name`'s draw and leaves it on the stack.
fn issue1504_draw(state: &mut GameState, drawer: PlayerId, name: &str) -> ObjectId {
    let from = match name {
        "Mind Stone" | "Griselbrand" => Zone::Battlefield,
        _ => Zone::Hand,
    };
    let source = put(state, drawer, name, from);
    match name {
        "Mind Stone" => {
            pool(state, drawer, &[], 1);
            activate(state, source, 0, &[]);
        }
        "Griselbrand" | "Street Wraith" => activate(state, source, 0, &[]),
        "Ancestral Recall" => {
            pool(state, drawer, &[ManaColor::U], 0);
            cast(state, source, &[Target::Player(drawer)]);
        }
        "Baleful Strix" => {
            pool(state, drawer, &[ManaColor::U, ManaColor::B], 0);
            cast(state, source, &[]);
        }
        other => panic!("no draw for {other}"),
    }
    // Costs are paid on the way to the next decision.
    priority(state);
    assert_eq!(state.players[drawer.index()].mana_pool, [0; 6]);
    let paid = match name {
        "Griselbrand" => 7,
        "Street Wraith" => 2,
        _ => 0,
    };
    assert_eq!(state.players[drawer.index()].life, 20 - paid);
    source
}

/// Answers one replacement prompt of `source`'s draw for each of `answers`:
/// `true` takes the replacement of `offered`, `false` declines it. A second
/// game reloads before and after every answer and must agree throughout.
/// Returns the next decision that is not a pass, if any.
fn issue1504_answer(
    state: &mut GameState,
    drawer: PlayerId,
    source: ObjectId,
    offered: ObjectId,
    answers: &[bool],
) -> Option<Decision> {
    let mut reloaded = restored(state);
    for (at, &take) in answers.iter().enumerate() {
        let prompt = settle(state);
        assert!(
            matches!(
                &prompt,
                Some(Decision::ChooseEffectTargets {
                    player,
                    source: from,
                    min_targets: 0,
                    max_targets: 1,
                    legal_targets,
                    can_finish: true,
                    ..
                }) if *player == drawer
                    && *from == source
                    && legal_targets.as_slice() == [Target::Object(offered)]
            ),
            "choice {at} of {answers:?}: {prompt:?}"
        );
        assert_eq!(settle(&mut reloaded), prompt);
        reloaded = restored(&reloaded);
        let answer = if take {
            Action::ChooseEffectTarget(Target::Object(offered))
        } else {
            Action::FinishEffectSelection
        };
        act(state, answer.clone());
        act(&mut reloaded, answer);
        reloaded = restored(&reloaded);
    }
    let end = settle(state);
    assert_eq!(settle(&mut reloaded), end);
    assert_eq!(reloaded.state_hash(), state.state_hash());
    end
}

/// Plays out `source`'s draw of `attempts` cards from an empty library: Jace wins at the first draw, at the last draw, or never, and
/// Hullbreacher makes a Treasure for every other draw.
fn issue1504_contested_outcomes(
    base: &GameState,
    drawer: PlayerId,
    source: ObjectId,
    attempts: usize,
) {
    let opponent = drawer.opponent();
    let jace = named(base, drawer, ISSUE1504_JACE)[0];
    let hand = base.players[drawer.index()].hand.len();
    let start = base.engine.event_history.len();
    for win_at in [Some(0), Some(attempts - 1), None] {
        let mut state = base.clone();
        let mut answers = vec![false; win_at.unwrap_or(attempts)];
        if win_at.is_some() {
            answers.push(true);
        }
        let end = issue1504_answer(&mut state, drawer, source, jace, &answers);
        let won = win_at.is_some();
        assert_eq!(
            end,
            won.then_some(Decision::GameOver {
                winner: Some(drawer)
            }),
            "{answers:?}"
        );
        assert_eq!(
            named(&state, opponent, "Treasure Token").len(),
            win_at.unwrap_or(attempts),
            "{answers:?}"
        );
        assert!(named(&state, drawer, "Treasure Token").is_empty());
        assert_eq!(
            riddler_draws_since(&state, start, drawer),
            vec![None; usize::from(won)]
        );
        let seat = &state.players[drawer.index()];
        assert_eq!(seat.hand.len(), hand);
        assert!(seat.library.is_empty());
        assert!(!seat.drew_from_empty);
    }
}

fn issue1504_contested_draws(drawer: PlayerId, name: &str, riddlers: usize, hand: usize) {
    let mut state = issue1504_game(drawer, &[], riddlers, hand, true);
    let source = issue1504_draw(&mut state, drawer, name);
    if matches!(name, "Mind Stone" | "Street Wraith") {
        assert_eq!(zone(&state, source), Zone::Graveyard, "a paid cost");
    }
    let extra = if hand <= 1 { riddlers } else { 0 };
    issue1504_contested_outcomes(&state, drawer, source, issue1504_printed(name) + extra);
}

/// `name`'s draw with Shambling Shell in the graveyard. Only the last of
/// `answers` may dredge it, after which nothing replaces a draw by choice.
fn issue1504_dredge_draws(
    drawer: PlayerId,
    name: &str,
    riddlers: usize,
    hullbreacher: bool,
    answers: &[bool],
) {
    let opponent = drawer.opponent();
    let mut state = issue1504_game(drawer, &["Island"; 14], riddlers, 0, false);
    if hullbreacher {
        put(&mut state, opponent, "Hullbreacher", Zone::Battlefield);
    }
    let shell = put(&mut state, drawer, "Shambling Shell", Zone::Graveyard);
    let library = state.players[drawer.index()].library.clone();
    let start = state.engine.event_history.len();
    let source = issue1504_draw(&mut state, drawer, name);
    assert_eq!(
        issue1504_answer(&mut state, drawer, source, shell, answers),
        None
    );

    let (mut top, mut treasures) = (0, 0);
    let (mut milled, mut drawn) = (Vec::new(), Vec::new());
    for attempt in 0..issue1504_printed(name) + riddlers {
        if answers.get(attempt) == Some(&true) {
            milled.extend_from_slice(&library[top..top + 3]);
            top += 3;
        } else if hullbreacher {
            treasures += 1;
        } else {
            drawn.push(library[top]);
            top += 1;
        }
    }
    let dredged = !milled.is_empty();
    let context = format!("{name}, {riddlers} Riddlers, {answers:?}");
    let seat = &state.players[drawer.index()];
    assert_eq!(seat.library, library[top..], "{context}");
    assert_eq!(
        seat.hand.len(),
        drawn.len() + usize::from(dredged),
        "{context}"
    );
    assert!(drawn.iter().all(|card| seat.hand.contains(card)));
    assert!(milled
        .iter()
        .all(|&card| zone(&state, card) == Zone::Graveyard));
    assert_eq!(
        zone(&state, shell),
        if dredged { Zone::Hand } else { Zone::Graveyard },
        "{context}"
    );
    assert_eq!(
        named(&state, opponent, "Treasure Token").len(),
        treasures,
        "{context}"
    );
    let drawn: Vec<_> = drawn.into_iter().map(Some).collect();
    assert_eq!(
        riddler_draws_since(&state, start, drawer),
        drawn,
        "{context}"
    );
}

#[test]
fn issue1504_mind_stone_offers_jace_for_each_draw_both_seats() {
    for drawer in [P0, P1] {
        issue1504_contested_draws(drawer, "Mind Stone", 1, 0);
        issue1504_contested_draws(drawer, "Mind Stone", 1, 1);
    }
}

#[test]
fn issue1504_mind_stone_offers_dredge_for_each_draw_both_seats() {
    for drawer in [P0, P1] {
        for hullbreacher in [false, true] {
            for answers in [&[true][..], &[false, true], &[false, false]] {
                issue1504_dredge_draws(drawer, "Mind Stone", 1, hullbreacher, answers);
            }
        }
    }
}

#[test]
fn issue1504_two_riddlers_give_mind_stone_three_draws_both_seats() {
    for drawer in [P0, P1] {
        issue1504_contested_draws(drawer, "Mind Stone", 2, 0);
        for answers in [&[true][..], &[false, false, true], &[false; 3]] {
            issue1504_dredge_draws(drawer, "Mind Stone", 2, false, answers);
        }
    }
}

#[test]
fn issue1504_cycling_offers_each_replacement_both_seats() {
    for drawer in [P0, P1] {
        issue1504_contested_draws(drawer, "Street Wraith", 1, 0);
        for hullbreacher in [false, true] {
            for answers in [&[true][..], &[false, true], &[false, false]] {
                issue1504_dredge_draws(drawer, "Street Wraith", 1, hullbreacher, answers);
            }
        }
    }
}

#[test]
fn issue1504_griselbrand_offers_each_replacement_both_seats() {
    for drawer in [P0, P1] {
        issue1504_contested_draws(drawer, "Griselbrand", 1, 0);
        for answers in [&[true][..], &[false, false, false, true], &[false; 8]] {
            issue1504_dredge_draws(drawer, "Griselbrand", 1, false, answers);
        }
    }
}

/// Agatha's Soul Cauldron gives a creature the exiled Griselbrand's draw,
/// which offers the same choices as Griselbrand's own.
#[test]
fn issue1504_a_borrowed_griselbrand_draw_offers_each_replacement_both_seats() {
    for drawer in [P0, P1] {
        let mut state = issue1504_game(drawer, &[], 1, 0, true);
        let cauldron = put(
            &mut state,
            drawer,
            "Agatha's Soul Cauldron",
            Zone::Battlefield,
        );
        let borrower = put(&mut state, drawer, "Baleful Strix", Zone::Battlefield);
        let griselbrand = put(
            &mut state,
            drawer.opponent(),
            "Griselbrand",
            Zone::Graveyard,
        );
        activate(&mut state, cauldron, 0, &[Target::Object(griselbrand)]);
        assert!(settle(&mut state).is_some(), "the counter needs a target");
        choose_target(&mut state, Target::Object(borrower));
        settled(&mut state);
        assert_eq!(zone(&state, griselbrand), Zone::Exile);

        let (source, index) = priority(&mut state)
            .1
            .into_iter()
            .find(|&(source, _)| source == borrower)
            .expect("the borrowed draw");
        activate(&mut state, source, index, &[]);
        priority(&mut state);
        assert_eq!(state.players[drawer.index()].life, 13);
        issue1504_contested_outcomes(&state, drawer, borrower, 8);
    }
}

/// Hullbreacher replaces every draw while cards remain, so nothing is
/// offered. Riddler adds one card to the seven, not one to each of them, and
/// every draw leaves its record.
#[test]
fn issue1504_griselbrand_adds_riddlers_card_once_when_nothing_is_offered_both_seats() {
    for drawer in [P0, P1] {
        for hand in [0, 1] {
            let mut state = issue1504_game(drawer, &["Island"; 3], 1, hand, true);
            let start = state.engine.event_history.len();
            issue1504_draw(&mut state, drawer, "Griselbrand");
            settled(&mut state);
            assert_eq!(
                named(&state, drawer.opponent(), "Treasure Token").len(),
                8,
                "seven printed draws and one from Quantum Riddler"
            );
            assert!(riddler_draws_since(&state, start, drawer).is_empty());
            assert_eq!(state.players[drawer.index()].hand.len(), hand);
            assert_eq!(state.players[drawer.index()].library.len(), 3);
            assert_eq!(draw_step_journals(&state, "StartedWithRiddlerV1").len(), 1);
            assert_eq!(draw_step_journals(&state, "Completed").len(), 8);
        }
    }
}

/// `drawer`'s draw step after both of its turn draws were dredged and both
/// dredge cards discarded to Zombie Infestation. The hand is empty, no card
/// was drawn this turn, and the library is `left`. Returns Mind Stone too.
fn issue1504_after_dredged_turn_draws(
    drawer: PlayerId,
    left: &[&str],
) -> (GameState, ObjectId, Vec<ObjectId>) {
    let opponent = drawer.opponent();
    let mut library = vec!["Island"; 6];
    library.extend_from_slice(left);
    let mut state = issue1504_game(drawer, &library, 1, 0, true);
    let left = state.players[drawer.index()].library[6..].to_vec();
    let infestation = put(&mut state, drawer, "Zombie Infestation", Zone::Battlefield);
    let stone = put(&mut state, drawer, "Mind Stone", Zone::Battlefield);
    let shells = [0, 1].map(|_| put(&mut state, drawer, "Shambling Shell", Zone::Graveyard));
    pass_until(&mut state, |state| {
        state.active_player == opponent && state.step == Step::Main1
    });
    pass_until(&mut state, |state| {
        state.active_player == drawer && state.step == Step::Draw
    });
    for _ in shells {
        let prompt = next(&mut state);
        assert!(
            matches!(
                prompt,
                Decision::ChooseEffectOption { player, source, .. }
                    if player == drawer && shells.contains(&source)
            ),
            "{prompt:?}"
        );
        act(&mut state, Action::ChooseEffectOption(1));
    }
    assert!(shells
        .iter()
        .all(|&shell| hand_contains(&state, drawer, shell)));
    activate(&mut state, infestation, 0, &[]);
    settle_first(&mut state);
    assert_eq!(state.step, Step::Draw);
    let seat = &state.players[drawer.index()];
    assert!(seat.hand.is_empty());
    assert_eq!(seat.library, left);
    assert_eq!(seat.draws_this_turn, 0);
    assert!(named(&state, opponent, "Treasure Token").is_empty());
    pool(&mut state, drawer, &[], 1);
    (state, stone, left)
}

/// Hullbreacher lets the first card drawn in a draw step through. Here that
/// is Mind Stone's, and the last in the library, so Riddler's draw is the
/// first that Jace and Hullbreacher can both replace.
#[test]
fn issue1504_an_exempt_draw_leaves_the_next_for_jace_or_hullbreacher_both_seats() {
    for drawer in [P0, P1] {
        let (base, stone, left) = issue1504_after_dredged_turn_draws(drawer, &["Island"]);
        let jace = named(&base, drawer, ISSUE1504_JACE)[0];
        for win in [true, false] {
            let mut state = base.clone();
            let start = state.engine.event_history.len();
            activate(&mut state, stone, 0, &[]);
            assert_eq!(
                issue1504_answer(&mut state, drawer, stone, jace, &[win]),
                win.then_some(Decision::GameOver {
                    winner: Some(drawer)
                })
            );
            let mut draws = vec![Some(left[0])];
            if win {
                draws.push(None);
            }
            assert_eq!(riddler_draws_since(&state, start, drawer), draws);
            assert_eq!(
                named(&state, drawer.opponent(), "Treasure Token").len(),
                usize::from(!win)
            );
            assert_eq!(state.players[drawer.index()].hand, left);
            assert!(state.players[drawer.index()].library.is_empty());
            assert_eq!(zone(&state, stone), Zone::Graveyard);
        }
    }
}

/// The exempt draw is a miracle card. Its reveal is offered before Riddler's
/// draw, and a revealed Terminus is cast once Mind Stone has finished.
#[test]
fn issue1504_a_miracle_stops_mind_stone_before_riddlers_draw_both_seats() {
    for drawer in [P0, P1] {
        let opponent = drawer.opponent();
        let (mut state, stone, left) =
            issue1504_after_dredged_turn_draws(drawer, &["Terminus", "Island"]);
        activate(&mut state, stone, 0, &[]);
        let plains = put(&mut state, drawer, "Plains", Zone::Battlefield);
        let prompt = settle(&mut state);
        assert!(
            matches!(
                prompt,
                Some(Decision::ChooseEffectOption {
                    player,
                    source,
                    option_count: 2,
                }) if player == drawer && source == left[0]
            ),
            "{prompt:?}"
        );
        assert!(named(&state, opponent, "Treasure Token").is_empty());
        let mut reloaded = restored(&state);
        assert_eq!(settle(&mut reloaded), prompt);
        let riddler = named(&state, drawer, "Quantum Riddler")[0];
        let hullbreacher = named(&state, opponent, "Hullbreacher")[0];
        for reveal in [false, true] {
            let mut played = state.clone();
            let mut loaded = reloaded.clone();
            for branch in [&mut played, &mut loaded] {
                act(branch, Action::ChooseEffectOption(u16::from(reveal)));
                let after = next(branch);
                // Riddler's draw comes before the miracle trigger resolves.
                assert_eq!(
                    branch.stack.iter().any(|item| {
                        item.source == left[0] && item.kind == StackItemKind::TriggeredAbility
                    }),
                    reveal,
                    "{after:?}"
                );
                assert_eq!(named(branch, opponent, "Treasure Token").len(), 1);
                assert_eq!(branch.players[drawer.index()].hand, left[..1]);
                assert_eq!(branch.players[drawer.index()].library, left[1..]);
                if !reveal {
                    settled(branch);
                    assert_eq!(branch.players[drawer.index()].hand, left[..1]);
                    assert!(!branch.objects.get(plains).tapped);
                    continue;
                }
                let mut offered = false;
                settle_with(branch, |_, decision| match decision {
                    Decision::ChooseEffectOption {
                        player,
                        option_count,
                        ..
                    } => {
                        assert_eq!((player, option_count), (drawer, 2), "cast or decline");
                        offered = true;
                        Action::ChooseEffectOption(0)
                    }
                    Decision::ChooseEffectTargets { legal_targets, .. }
                        if legal_targets == [Target::Object(left[0])] =>
                    {
                        Action::ChooseEffectTarget(Target::Object(left[0]))
                    }
                    other => first_answer(other),
                });
                assert!(offered, "Terminus is offered for its miracle cost");
                assert!(branch.objects.get(plains).tapped, "paid {{W}}");
                assert_eq!(zone(branch, left[0]), Zone::Graveyard);
                assert_eq!(zone(branch, riddler), Zone::Library);
                assert_eq!(zone(branch, hullbreacher), Zone::Library);
                assert_eq!(named(branch, opponent, "Treasure Token").len(), 1);
                assert!(branch.players[drawer.index()].hand.is_empty());
                assert_eq!(branch.players[drawer.index()].library[0], left[1]);
            }
            assert_eq!(loaded.state_hash(), played.state_hash());
        }
    }
}

/// Sets a saved draw's staged attempt back from the second to the first.
/// Returns how many places name it.
fn issue1504_rewind_attempt(saved: &mut serde_json::Value) -> usize {
    match saved {
        serde_json::Value::Array(values) => values.iter_mut().map(issue1504_rewind_attempt).sum(),
        serde_json::Value::Object(fields) => fields
            .iter_mut()
            .map(|(name, value)| {
                if name == "OwnedDrawCompletedV1" {
                    assert_eq!(value["ordinal"], 1);
                    value["ordinal"] = serde_json::json!(0);
                    1
                } else {
                    issue1504_rewind_attempt(value)
                }
            })
            .sum(),
        _ => 0,
    }
}

/// Riddler's one extra card is fixed when Mind Stone's draw begins. At the
/// second offer the first attempt has already put a card into the hand, from
/// the library or by dredge. A save that changes the bonus there, or that
/// forgets the first attempt, is refused. The save as written finishes with
/// the same cards.
#[test]
fn issue1504_a_changed_save_is_refused_at_the_second_offer_both_seats() {
    for drawer in [P0, P1] {
        for hand in [0, 1] {
            for dredge_first in [false, true] {
                let mut state = issue1504_game(drawer, &["Island"; 14], 1, hand, false);
                let shells =
                    [0, 1].map(|_| put(&mut state, drawer, "Shambling Shell", Zone::Graveyard));
                let library = state.players[drawer.index()].library.clone();
                let start = state.engine.event_history.len();
                let source = issue1504_draw(&mut state, drawer, "Mind Stone");
                let context = format!("{drawer:?}, {hand} in hand, dredge first: {dredge_first}");
                let offer = |state: &mut GameState| match settle(state) {
                    Some(Decision::ChooseEffectTargets {
                        player,
                        source: from,
                        legal_targets,
                        can_finish: true,
                        ..
                    }) if player == drawer && from == source => legal_targets,
                    other => panic!("no dredge offered, {context}: {other:?}"),
                };
                let both = shells.map(Target::Object);
                assert_eq!(offer(&mut state), both, "{context}");
                let (first, second) = if dredge_first {
                    (Action::ChooseEffectTarget(both[0]), &both[1..])
                } else {
                    (Action::FinishEffectSelection, &both[..])
                };
                act(&mut state, first);
                assert_eq!(offer(&mut state), second, "{context}");
                assert_eq!(state.players[drawer.index()].hand.len(), hand + 1);

                let saved = serde_json::to_value(&state).unwrap();
                let progress = &saved["eternal_owned_draw_progress_v1"];
                assert_eq!(progress["completed"], 1, "{context}");
                let started_at = progress["started_at"].as_u64().unwrap() as usize;
                let mut changed = saved.clone();
                let started = &mut changed["engine"]["event_history"][started_at]
                    ["EternalOwnedDrawV1"]["journal"]["StartedWithRiddlerV1"];
                assert_eq!(started["extra"], 1, "{context}");
                started["extra"] = serde_json::json!(2);
                let changed: GameState = serde_json::from_value(changed).unwrap();
                assert_eq!(
                    mtg_kernel::effect::validate_pending_effect_choice(&changed),
                    Err("Eternal draw changed its original Riddler adjustment".to_string()),
                    "{context}"
                );

                // The card stays in the hand, but the first attempt's record
                // is gone and the draw is back at that attempt.
                let mut rewound = saved.clone();
                rewound["eternal_owned_draw_progress_v1"]["completed"] = serde_json::json!(0);
                let named = issue1504_rewind_attempt(&mut rewound["engine"]["pending_effect"]);
                assert_eq!(named, 2, "the frame and the choice, {context}");
                let history = rewound["engine"]["event_history"].as_array_mut().unwrap();
                let rows = history.len();
                history.retain(|row| row["EternalOwnedDrawV1"]["journal"]["Completed"].is_null());
                assert_eq!(history.len(), rows - 1, "{context}");
                let rewound: GameState = serde_json::from_value(rewound).unwrap();
                assert_eq!(
                    mtg_kernel::effect::validate_pending_effect_choice(&rewound),
                    Err("Eternal draw lost a completed attempt".to_string()),
                    "{context}"
                );

                let mut loaded: GameState = serde_json::from_value(saved).unwrap();
                assert_eq!(
                    mtg_kernel::effect::validate_pending_effect_choice(&loaded),
                    Ok(()),
                    "{context}"
                );
                assert_eq!(offer(&mut loaded), second, "{context}");
                // The first Shell's dredge mills three cards.
                let (drawn, top) = if dredge_first {
                    (&library[3..4], 4)
                } else {
                    (&library[..2], 2)
                };
                let drawn: Vec<_> = drawn.iter().copied().map(Some).collect();
                for branch in [&mut state, &mut loaded] {
                    act(branch, Action::FinishEffectSelection);
                    settled(branch);
                    assert_eq!(
                        riddler_draws_since(branch, start, drawer),
                        drawn,
                        "{context}"
                    );
                    let seat = &branch.players[drawer.index()];
                    assert_eq!(seat.hand.len(), hand + 2, "{context}");
                    assert_eq!(seat.hand.contains(&shells[0]), dredge_first, "{context}");
                    assert_eq!(seat.library, library[top..], "{context}");
                    assert_eq!(zone(branch, shells[1]), Zone::Graveyard, "{context}");
                }
                assert_eq!(loaded.state_hash(), state.state_hash(), "{context}");
            }
        }
    }
}

/// Riddler adds nothing here, so Griselbrand's draw keeps no started
/// instruction. A save from the middle of it still finishes the same way.
#[test]
fn issue1504_a_save_partway_through_an_older_draw_finishes_the_same_way_both_seats() {
    for drawer in [P0, P1] {
        for (riddlers, hand) in [(0, 0), (1, 2)] {
            let mut state = issue1504_game(drawer, &["Island"; 20], riddlers, hand, false);
            let shell = put(&mut state, drawer, "Shambling Shell", Zone::Graveyard);
            let library = state.players[drawer.index()].library.clone();
            let source = issue1504_draw(&mut state, drawer, "Griselbrand");
            let prompt = issue1504_answer(&mut state, drawer, source, shell, &[false; 3]);
            assert!(prompt.is_some(), "the fourth of seven draws");
            let saved = serde_json::to_value(&state).unwrap();
            assert!(saved["eternal_owned_draw_progress_v1"].is_null());
            assert!(draw_step_journals(&state, "Started").is_empty());
            assert!(draw_step_journals(&state, "StartedWithRiddlerV1").is_empty());
            for answers in [&[true][..], &[false; 4]] {
                let mut played = state.clone();
                let mut loaded: GameState = serde_json::from_value(saved.clone()).unwrap();
                assert_eq!(settle(&mut loaded), prompt);
                let dredged = answers[0];
                for branch in [&mut played, &mut loaded] {
                    assert_eq!(
                        issue1504_answer(branch, drawer, source, shell, answers),
                        None
                    );
                    let top = if dredged { 9 } else { 7 };
                    let seat = &branch.players[drawer.index()];
                    assert_eq!(seat.library, library[top..]);
                    assert_eq!(seat.hand.len(), hand + 7);
                    assert_eq!(seat.hand.contains(&shell), dredged);
                }
                assert_eq!(loaded.state_hash(), played.state_hash());
            }
        }
    }
}

/// The positions #1504 must leave alone.
#[test]
fn issue1504_draws_that_already_worked_are_unchanged_both_seats() {
    for drawer in [P0, P1] {
        // Two cards in hand, or no Riddler: one draw.
        issue1504_contested_draws(drawer, "Mind Stone", 1, 2);
        issue1504_contested_draws(drawer, "Mind Stone", 0, 0);
        issue1504_dredge_draws(drawer, "Mind Stone", 0, false, &[true]);
        issue1504_dredge_draws(drawer, "Mind Stone", 0, false, &[false]);
        // A spell and a triggered ability.
        for name in ["Ancestral Recall", "Baleful Strix"] {
            issue1504_contested_draws(drawer, name, 1, 0);
            issue1504_dredge_draws(drawer, name, 1, false, &[false, true]);
        }

        // Nothing replaces the draws, so they leave no draw records.
        let mut state = issue1504_game(drawer, &["Island"; 5], 1, 0, false);
        issue1504_draw(&mut state, drawer, "Mind Stone");
        settled(&mut state);
        assert_eq!(state.players[drawer.index()].hand.len(), 2);
        assert_eq!(state.players[drawer.index()].library.len(), 3);
        assert_unowned_draw_bytes_and_hash(&state);

        // Hullbreacher replaces both draws and Jace cannot, so nothing is
        // offered and the draw keeps its one attempt record.
        let mut state = issue1504_game(drawer, &["Island"; 5], 1, 0, true);
        issue1504_draw(&mut state, drawer, "Mind Stone");
        settled(&mut state);
        assert_eq!(named(&state, drawer.opponent(), "Treasure Token").len(), 2);
        assert_eq!(state.players[drawer.index()].library.len(), 5);
        assert_eq!(draw_step_journals(&state, "DrawAttemptV1").len(), 1);
        assert!(draw_step_journals(&state, "StartedWithRiddlerV1").is_empty());
        assert!(draw_step_journals(&state, "Completed").is_empty());
    }
}

#[test]
fn quantum_riddler_warps_and_is_exiled_at_the_end_step() {
    let mut state = islands();
    let riddler = put(&mut state, P0, "Quantum Riddler", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::U], 1);
    cast(&mut state, riddler, &[]);
    settle_first(&mut state);
    assert_eq!(zone(&state, riddler), Zone::Battlefield, "warped");
    run_until(&mut state, |state| state.active_player == P1, |_, _| None);
    assert_eq!(zone(&state, riddler), Zone::Exile);
}

#[test]
fn sand_scout_fetches_a_desert_and_makes_one_sand_warrior_each_turn() {
    let mut state = game(&["Lazotep Quarry", "Island"]);
    let quarry = state.players[0].library[0];
    put(&mut state, P1, "Island", Zone::Battlefield);
    let scout = put(&mut state, P0, "Sand Scout", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::W], 1);
    cast(&mut state, scout, &[]);
    settle_with(&mut state, |_, decision| match decision {
        Decision::ChooseEffectTargets { legal_targets, .. } => {
            assert_eq!(legal_targets, vec![Target::Object(quarry)]);
            Action::ChooseEffectTarget(Target::Object(quarry))
        }
        other => first_answer(other),
    });
    assert_eq!(zone(&state, quarry), Zone::Battlefield);
    assert!(state.objects.get(quarry).tapped);

    for _ in 0..2 {
        let fetch = put(&mut state, P0, "Arid Mesa", Zone::Battlefield);
        activate(&mut state, fetch, 0, &[]);
        settle_first(&mut state);
    }
    assert_eq!(
        named(&state, P0, "Sand Warrior Token").len(),
        1,
        "only once each turn"
    );
}

#[test]
fn sand_scout_triggers_again_in_its_controllers_turn_after_the_opponents_turn_of_the_round() {
    let mut state = islands();
    let scout = put(&mut state, P1, "Sand Scout", Zone::Battlefield);
    // P1 cracks a fetchland in P0's turn: one Sand Warrior.
    run_until(&mut state, |state| state.priority_player == P1, |_, _| None);
    assert_eq!(state.active_player, P0);
    let fetch = put(&mut state, P1, "Arid Mesa", Zone::Battlefield);
    activate(&mut state, fetch, 0, &[]);
    settle_first(&mut state);
    assert_eq!(named(&state, P1, "Sand Warrior Token").len(), 1);

    // P1's own turn of the same round is another turn: one more.
    let turn = state.turn;
    run_until(
        &mut state,
        |state| state.active_player == P1 && state.step == Step::Main1,
        |_, _| None,
    );
    assert_eq!(state.turn, turn, "the same round");
    assert_eq!(zone(&state, scout), Zone::Battlefield);
    let fetch = put(&mut state, P1, "Arid Mesa", Zone::Battlefield);
    activate(&mut state, fetch, 0, &[]);
    settle_first(&mut state);
    assert_eq!(
        named(&state, P1, "Sand Warrior Token").len(),
        2,
        "once each turn, not once each round"
    );
}

#[test]
fn voice_of_victory_mobilizes_and_stops_opponents_spells_on_its_controllers_turn() {
    let mut state = islands();
    let voice = put(&mut state, P0, "Voice of Victory", Zone::Battlefield);
    let bolt = put(&mut state, P1, "Lightning Bolt", Zone::Hand);
    pool(&mut state, P1, &[ManaColor::R], 0);
    state.priority_player = P1;
    assert!(!castable(&mut state, bolt), "P0's turn");
    state.priority_player = P0;
    attack_with(&mut state, vec![voice], |_, _| None);
    let warriors = named(&state, P0, "Warrior Token");
    assert_eq!(warriors.len(), 2);
    assert_eq!(state.players[1].life, 17, "1 + 1 + 1");
    run_until(&mut state, |state| state.active_player == P1, |_, _| None);
    assert!(named(&state, P0, "Warrior Token").is_empty(), "sacrificed");
}

// ---- Eldrazi Confluence ---------------------------------------------------------------

#[test]
fn eldrazi_confluence_resolves_three_chosen_modes() {
    let mut state = islands();
    let elves = put(&mut state, P1, "Llanowar Elves", Zone::Battlefield);
    let beanstalk = put(&mut state, P1, "Up the Beanstalk", Zone::Battlefield);
    let angler = put(&mut state, P0, "Gurmag Angler", Zone::Battlefield);
    let confluence = put(&mut state, P0, "Eldrazi Confluence", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::C, ManaColor::C], 2);
    act(&mut state, Action::CastSpell(confluence));
    let mut targets = vec![Target::Object(angler), Target::Object(beanstalk)];
    settle_with(&mut state, |_, decision| match decision {
        // [+3/-3, flicker, Scion]
        Decision::ChooseSpellMode { legal_modes, .. } => {
            assert!(legal_modes.contains(&4));
            Action::ChooseSpellMode(4)
        }
        Decision::ChooseTargets { .. } => Action::ChooseTarget(targets.remove(0)),
        other => first_answer(other),
    });
    assert_eq!(power_toughness(&state, angler), (8, 2));
    assert_eq!(zone(&state, beanstalk), Zone::Battlefield);
    assert!(state.objects.get(beanstalk).tapped, "returned tapped");
    assert_eq!(state.objects.get(beanstalk).controller, P1);
    assert_eq!(named(&state, P0, "Eldrazi Scion Token").len(), 1);
    assert_eq!(zone(&state, elves), Zone::Battlefield);
}

// ---- Regressions found by the catalog games -------------------------------------------

#[test]
fn force_of_will_pitched_against_brain_freeze_counters_it() {
    let mut state = islands();
    state.priority_player = P1;
    let freeze = put(&mut state, P1, "Brain Freeze", Zone::Hand);
    pool(&mut state, P1, &[ManaColor::U], 1);
    cast(&mut state, freeze, &[Target::Player(P0)]);
    let force = put(&mut state, P0, "Force of Will", Zone::Hand);
    let pitch = put(&mut state, P0, "Stifle", Zone::Hand);
    run_until(&mut state, |state| state.priority_player == P0, |_, _| None);
    act(&mut state, Action::CastSpell(force));
    settle_with(&mut state, |_, decision| match decision {
        Decision::ChooseCastMode { .. } => Action::ChooseCastMode(CastMode::Alternative),
        Decision::ChooseTargets { legal_targets, .. } => {
            assert!(legal_targets.contains(&Target::Object(freeze)));
            Action::ChooseTarget(Target::Object(freeze))
        }
        Decision::ChooseCostTargets { candidates, .. } => {
            assert!(candidates.contains(&pitch));
            Action::ChooseCostTarget(pitch)
        }
        other => first_answer(other),
    });
    assert_eq!(zone(&state, freeze), Zone::Graveyard);
    assert_eq!(zone(&state, pitch), Zone::Exile);
    assert_eq!(state.players[0].library.len(), 20, "nothing milled");
}

#[test]
fn vexing_bauble_counters_a_pitched_force_of_will() {
    let mut state = islands();
    put(&mut state, P1, "Vexing Bauble", Zone::Battlefield);
    let bolt = opponent_bolts(&mut state, Target::Player(P0));
    let force = put(&mut state, P0, "Force of Will", Zone::Hand);
    let pitch = put(&mut state, P0, "Stifle", Zone::Hand);
    run_until(&mut state, |state| state.priority_player == P0, |_, _| None);
    act(&mut state, Action::CastSpell(force));
    settle_with(&mut state, |_, decision| match decision {
        Decision::ChooseCastMode { .. } => Action::ChooseCastMode(CastMode::Alternative),
        Decision::ChooseTargets { legal_targets, .. } => {
            if legal_targets.contains(&Target::Object(bolt)) {
                Action::ChooseTarget(Target::Object(bolt))
            } else {
                Action::ChooseTarget(legal_targets[0])
            }
        }
        Decision::ChooseCostTargets { candidates, .. } => {
            assert!(candidates.contains(&pitch));
            Action::ChooseCostTarget(pitch)
        }
        other => first_answer(other),
    });
    assert_eq!(zone(&state, force), Zone::Graveyard);
    assert_eq!(state.players[0].life, 20 - 1 - 3, "the Bolt resolved");
}

#[test]
fn counterspell_counters_brain_freeze() {
    let mut state = islands();
    state.priority_player = P1;
    let freeze = put(&mut state, P1, "Brain Freeze", Zone::Hand);
    pool(&mut state, P1, &[ManaColor::U], 1);
    cast(&mut state, freeze, &[Target::Player(P0)]);
    let counterspell = put(&mut state, P0, "Counterspell", Zone::Hand);
    run_until(&mut state, |state| state.priority_player == P0, |_, _| None);
    pool(&mut state, P0, &[ManaColor::U, ManaColor::U], 0);
    cast(&mut state, counterspell, &[Target::Object(freeze)]);
    settle_first(&mut state);
    assert_eq!(zone(&state, freeze), Zone::Graveyard);
    assert_eq!(state.players[0].library.len(), 20, "nothing milled");
}

// ---- What a departing permanent was (#1823) -------------------------------------------

/// The same game after it was saved and loaded.
fn reload(state: &GameState) -> GameState {
    let restored: GameState = serde_json::from_slice(&serde_json::to_vec(state).unwrap()).unwrap();
    assert_eq!(state.state_hash(), restored.state_hash());
    restored
}

/// `player`'s `name`, returned to the battlefield with its back face up.
fn returned_transformed(state: &mut GameState, player: PlayerId, name: &str) -> ObjectId {
    let object = put(state, player, name, Zone::Battlefield);
    event::propose_and_commit(state, ProposedEvent::zone_change(object, Zone::Exile));
    event::propose_and_commit(
        state,
        ProposedEvent::transformed_battlefield_return(object, 1, player),
    );
    settled(state);
    assert_eq!(state.objects.get(object).v4.face_index, 1);
    object
}

/// The opponent of `player` casts Sheoldred's Edict with `mode`, and `player`
/// sacrifices `victim`. Returns how often `ajani` asked, declining each time.
/// With `saved`, the game is saved and loaded at every decision.
fn edict_asks_ajani(
    state: &mut GameState,
    player: PlayerId,
    mode: u8,
    victim: ObjectId,
    ajani: ObjectId,
    saved: bool,
) -> usize {
    let caster = player.opponent();
    run_until(state, |state| state.priority_player == caster, |_, _| None);
    let edict = put(state, caster, "Sheoldred's Edict", Zone::Hand);
    pool(state, caster, &[ManaColor::B], 1);
    cast(state, edict, &[]);
    let mut asked = 0;
    for _ in 0..200 {
        if saved {
            *state = reload(state);
        }
        let action = match next(state) {
            Decision::ChooseSpellMode { legal_modes, .. } => {
                assert!(legal_modes.contains(&mode));
                Action::ChooseSpellMode(mode)
            }
            Decision::ChooseEffectTargets {
                player: chooser,
                legal_targets,
                ..
            } => {
                assert_eq!(chooser, player);
                assert!(legal_targets.contains(&Target::Object(victim)));
                Action::ChooseEffectTarget(Target::Object(victim))
            }
            Decision::ChooseEffectOption {
                source,
                option_count,
                ..
            } => {
                assert_eq!((source, option_count), (ajani, 2));
                asked += 1;
                Action::ChooseEffectOption(1)
            }
            Decision::CastSpellOrPass { .. }
                if state.stack.is_empty() && state.engine.pending_triggers.is_empty() =>
            {
                assert_eq!(zone(state, edict), Zone::Graveyard);
                assert_ne!(zone(state, victim), Zone::Battlefield);
                let live = state.objects.get(ajani);
                assert_eq!((live.zone, live.v4.face_index), (Zone::Battlefield, 0));
                return asked;
            }
            Decision::CastSpellOrPass { .. } => Action::Pass,
            other => panic!("unexpected {other:?}"),
        };
        act(state, action);
    }
    panic!("the Edict never resolved");
}

/// A game in `player`'s first main phase.
fn islands_for(player: PlayerId) -> GameState {
    let mut state = islands();
    state.active_player = player;
    state.priority_player = player;
    state
}

/// `player` has Ajani, Nacatl Avenger, a second Ajani, Nacatl Pariah and a Cat
/// Warrior.
fn two_ajanis_and_a_cat(player: PlayerId) -> (GameState, ObjectId, ObjectId, ObjectId) {
    let mut state = islands_for(player);
    let avenger = returned_transformed(&mut state, player, "Ajani, Nacatl Pariah");
    let ajani = put(
        &mut state,
        player,
        "Ajani, Nacatl Pariah",
        Zone::Battlefield,
    );
    event::propose_and_commit(
        &mut state,
        ProposedEvent::create_token(id("Cat Warrior Token"), player),
    );
    let cat = named(&state, player, "Cat Warrior Token")[0];
    (state, avenger, ajani, cat)
}

/// Ajani, Nacatl Avenger is a planeswalker, not a Cat creature. The Cat Warrior
/// beside it still makes the second Ajani ask, once.
#[test]
fn issue1823_ajani_does_not_ask_when_a_planeswalker_that_was_a_cat_dies() {
    for player in [P0, P1] {
        for saved in [false, true] {
            let (mut state, avenger, ajani, cat) = two_ajanis_and_a_cat(player);
            let asked = edict_asks_ajani(&mut state, player, 2, avenger, ajani, saved);
            assert_eq!(asked, 0, "{player:?}, saved {saved}");
            assert_eq!(zone(&state, avenger), Zone::Graveyard);
            assert_eq!(zone(&state, cat), Zone::Battlefield);

            let asked = edict_asks_ajani(&mut state, player, 1, cat, ajani, saved);
            assert_eq!(asked, 1, "{player:?}, saved {saved}");
        }
    }
}

/// Both leave in one batch, in either order, and Ajani asks once.
///
/// This is a guard: it also passed before #1823. The Cat alone makes Ajani ask, and
/// he asks once for a batch, so it can't tell whether the planeswalker counted.
/// `issue1823_ajani_does_not_ask_when_a_planeswalker_that_was_a_cat_dies` tells that.
#[test]
fn issue1823_ajani_asks_once_when_the_planeswalker_and_a_cat_die_together() {
    for player in [P0, P1] {
        for (cat_first, saved) in [(false, false), (true, false), (false, true), (true, true)] {
            let (mut state, avenger, ajani, cat) = two_ajanis_and_a_cat(player);
            next(&mut state);
            let mut dying = vec![
                ProposedEvent::zone_change(avenger, Zone::Graveyard),
                ProposedEvent::zone_change(cat, Zone::Graveyard),
            ];
            if cat_first {
                dying.reverse();
            }
            event::propose_and_commit_batch(&mut state, dying);
            let asked = issue1823_asks(&mut state, ajani, saved);
            assert_eq!(asked, 1, "{player:?}, cat first {cat_first}, saved {saved}");
            assert_eq!(zone(&state, avenger), Zone::Graveyard);
            assert_eq!(state.objects.get(ajani).v4.face_index, 0);
        }
    }
}

#[test]
fn issue1823_ajani_asks_for_an_ordinary_cat_and_not_for_another_creature() {
    for player in [P0, P1] {
        for saved in [false, true] {
            let mut state = islands_for(player);
            let pride = put(&mut state, player, "Ocelot Pride", Zone::Battlefield);
            let elves = put(&mut state, player, "Llanowar Elves", Zone::Battlefield);
            let ajani = put(
                &mut state,
                player,
                "Ajani, Nacatl Pariah",
                Zone::Battlefield,
            );
            let asked = edict_asks_ajani(&mut state, player, 0, elves, ajani, saved);
            assert_eq!(asked, 0, "{player:?}, saved {saved}");
            let asked = edict_asks_ajani(&mut state, player, 0, pride, ajani, saved);
            assert_eq!(asked, 1, "{player:?}, saved {saved}");
        }
    }
}

/// Lion Sash is a Cat creature card, but no creature while it is attached. So
/// Ajani doesn't ask when the attached Sash dies, and asks for one that isn't
/// attached.
#[test]
fn issue1823_ajani_does_not_ask_when_an_attached_lion_sash_dies() {
    for player in [P0, P1] {
        for attached in [true, false] {
            for saved in [false, true] {
                let context = format!("{player:?}, attached {attached}, saved {saved}");
                let mut state = islands_for(player);
                let sash = put(&mut state, player, "Lion Sash", Zone::Battlefield);
                let host = put(&mut state, player, "Llanowar Elves", Zone::Battlefield);
                let ajani = put(
                    &mut state,
                    player,
                    "Ajani, Nacatl Pariah",
                    Zone::Battlefield,
                );
                if attached {
                    pool(&mut state, player, &[], 2);
                    activate(&mut state, sash, 1, &[Target::Object(host)]);
                    settled(&mut state);
                }
                assert_eq!(
                    engine::object_has_type(&state, sash, CardType::Creature),
                    !attached,
                    "{context}"
                );
                // No creature has left yet, so the game has no record of any. That
                // must not make the attached Sash count.
                assert!(state.creature_stats_lki_v1.is_none(), "{context}");
                event::propose_and_commit(
                    &mut state,
                    ProposedEvent::zone_change(sash, Zone::Graveyard),
                );
                if saved {
                    state = reload(&state);
                }
                let mut asked = 0;
                settle_with(&mut state, |_, decision| match decision {
                    Decision::ChooseEffectOption { source, .. } => {
                        assert_eq!(source, ajani);
                        asked += 1;
                        Action::ChooseEffectOption(1)
                    }
                    other => panic!("unexpected {other:?}"),
                });
                assert_eq!(asked, usize::from(!attached), "{context}");
                assert_eq!(zone(&state, sash), Zone::Graveyard, "{context}");
            }
        }
    }
}

/// Plays on until nothing waits and returns how often `ajani` asked, declining
/// each time. With `saved`, the game is saved and loaded before every decision.
fn issue1823_asks(state: &mut GameState, ajani: ObjectId, saved: bool) -> usize {
    let mut asked = 0;
    for _ in 0..200 {
        if saved {
            *state = reload(state);
        }
        let action = match next(state) {
            Decision::ChooseEffectOption {
                source,
                option_count,
                ..
            } => {
                assert_eq!((source, option_count), (ajani, 2));
                asked += 1;
                Action::ChooseEffectOption(1)
            }
            Decision::CastSpellOrPass { .. }
                if state.stack.is_empty() && state.engine.pending_triggers.is_empty() =>
            {
                return asked;
            }
            Decision::CastSpellOrPass { .. } => Action::Pass,
            other => panic!("unexpected {other:?}"),
        };
        act(state, action);
    }
    panic!("the game never settled");
}

/// `player` has Ajani and attaches Lion Sash to `host`. Returns Ajani, the Sash
/// and the host.
fn issue1823_attached_sash(
    state: &mut GameState,
    player: PlayerId,
    host: &str,
) -> (ObjectId, ObjectId, ObjectId) {
    let host = put(state, player, host, Zone::Battlefield);
    let sash = put(state, player, "Lion Sash", Zone::Battlefield);
    let ajani = put(state, player, "Ajani, Nacatl Pariah", Zone::Battlefield);
    pool(state, player, &[], 2);
    activate(state, sash, 1, &[Target::Object(host)]);
    settled(state);
    assert!(!engine::object_has_type(state, sash, CardType::Creature));
    (ajani, sash, host)
}

/// The opponent of `player` casts Force of Vigor at both `targets`, and it waits.
fn issue1823_force_of_vigor(state: &mut GameState, player: PlayerId, targets: [ObjectId; 2]) {
    let caster = player.opponent();
    run_until(state, |state| state.priority_player == caster, |_, _| None);
    let force = put(state, caster, "Force of Vigor", Zone::Hand);
    pool(state, caster, &[ManaColor::G, ManaColor::G], 2);
    cast(state, force, &targets.map(Target::Object));
}

/// The opponent's overloaded Vandalblast destroys Lion Sash and the creature it is
/// attached to in one batch. The Sash was attached right before both left, so it
/// was no Cat creature (603.10a), whichever of them moves first.
///
/// Force of Vigor and the cost of Bolas's Citadel move their permanents one by one.
/// If the host goes first there, Ajani still asks, as before.
#[test]
fn issue1823_ajani_does_not_ask_when_lion_sash_dies_with_its_host() {
    for player in [P0, P1] {
        for host_first in [true, false] {
            for saved in [false, true] {
                let context = format!("{player:?}, host first {host_first}, saved {saved}");
                let mut state = islands_for(player);
                let (ajani, sash, host) =
                    issue1823_attached_sash(&mut state, player, "Myr Enforcer");
                if !host_first {
                    let battlefield = &mut state.players[player.index()].battlefield;
                    battlefield.retain(|&card| card != host);
                    battlefield.push(host);
                }
                // The overloaded form is a sorcery.
                let caster = player.opponent();
                run_until(
                    &mut state,
                    |state| {
                        state.active_player == caster
                            && state.priority_player == caster
                            && state.step == Step::Main1
                            && state.stack.is_empty()
                    },
                    |_, _| None,
                );
                let blast = put(&mut state, caster, "Vandalblast", Zone::Hand);
                pool(&mut state, caster, &[ManaColor::R], 4);
                act(&mut state, Action::CastSpell(blast));
                match next(&mut state) {
                    Decision::ChooseSpellMode { legal_modes, .. } => {
                        assert!(legal_modes.contains(&1), "{context}");
                        act(&mut state, Action::ChooseSpellMode(1));
                    }
                    other => panic!("{context}: {other:?}"),
                }
                assert!(!engine::object_has_type(&state, sash, CardType::Creature));
                assert_eq!(issue1823_asks(&mut state, ajani, saved), 0, "{context}");
                for card in [sash, host] {
                    assert_eq!(zone(&state, card), Zone::Graveyard, "{context}");
                }
            }
        }
    }
}

/// `crew` crews `vehicle`: crew 5, the ability that Swift Reconfiguration grants.
fn issue1823_crew(state: &mut GameState, vehicle: ObjectId, crew: ObjectId) {
    assert!(!engine::object_has_type(state, vehicle, CardType::Creature));
    activate(state, vehicle, 253, &[]);
    settle_with(state, |_, decision| match decision {
        Decision::ChooseEffectTargets { legal_targets, .. }
            if legal_targets.contains(&Target::Object(crew)) =>
        {
            Action::ChooseEffectTarget(Target::Object(crew))
        }
        Decision::ChooseEffectTargets {
            can_finish: true, ..
        } => Action::FinishEffectSelection,
        other => panic!("unexpected {other:?}"),
    });
    assert!(engine::object_has_type(state, vehicle, CardType::Creature));
}

/// Swift Reconfiguration on another creature, which is crewed, says nothing about
/// Lion Sash or Ajani, Nacatl Avenger. They don't count, whether the Aura or its
/// host leaves at the same moment.
#[test]
fn issue1823_ajani_ignores_swift_reconfiguration_on_another_permanent() {
    for player in [P0, P1] {
        for aura_leaves in [true, false] {
            for reversed in [false, true] {
                for saved in [false, true] {
                    let context =
                        format!("{player:?}, aura {aura_leaves}, {reversed}, saved {saved}");
                    let mut state = islands_for(player);
                    let avenger = returned_transformed(&mut state, player, "Ajani, Nacatl Pariah");
                    let angler = put(&mut state, player, "Gurmag Angler", Zone::Battlefield);
                    let (ajani, sash, _) =
                        issue1823_attached_sash(&mut state, player, "Llanowar Elves");
                    let swift = put(&mut state, player, "Swift Reconfiguration", Zone::Hand);
                    pool(&mut state, player, &[ManaColor::W], 0);
                    cast(&mut state, swift, &[Target::Object(angler)]);
                    settled(&mut state);
                    let crew = put(&mut state, player, "Gurmag Angler", Zone::Battlefield);
                    issue1823_crew(&mut state, angler, crew);
                    let mut leaving = if aura_leaves {
                        [sash, swift]
                    } else {
                        [avenger, angler]
                    };
                    if reversed {
                        leaving.reverse();
                    }
                    if aura_leaves {
                        issue1823_force_of_vigor(&mut state, player, leaving);
                    } else {
                        let moves = leaving
                            .map(|card| ProposedEvent::zone_change(card, Zone::Graveyard))
                            .to_vec();
                        event::propose_and_commit_batch(&mut state, moves);
                    }
                    assert_eq!(issue1823_asks(&mut state, ajani, saved), 0, "{context}");
                    for card in leaving {
                        assert_eq!(zone(&state, card), Zone::Graveyard, "{context}");
                    }
                    assert_eq!(zone(&state, swift), Zone::Graveyard, "{context}");
                }
            }
        }
    }
}

/// A Cat with Swift Reconfiguration that is crewed is a creature, but if it
/// leaves alone the game doesn't record that (#1848). So Ajani asks for it, as
/// before.
#[test]
fn issue1823_ajani_still_asks_for_a_crewed_cat_under_swift_reconfiguration() {
    for player in [P0, P1] {
        for saved in [false, true] {
            let mut state = islands_for(player);
            let pride = put(&mut state, player, "Ocelot Pride", Zone::Battlefield);
            let angler = put(&mut state, player, "Gurmag Angler", Zone::Battlefield);
            let ajani = put(
                &mut state,
                player,
                "Ajani, Nacatl Pariah",
                Zone::Battlefield,
            );
            let swift = put(&mut state, player, "Swift Reconfiguration", Zone::Hand);
            pool(&mut state, player, &[ManaColor::W], 0);
            cast(&mut state, swift, &[Target::Object(pride)]);
            settled(&mut state);
            assert!(!engine::object_has_type(&state, pride, CardType::Creature));
            issue1823_crew(&mut state, pride, angler);
            event::propose_and_commit(
                &mut state,
                ProposedEvent::zone_change(pride, Zone::Graveyard),
            );
            if saved {
                state = reload(&state);
            }
            let mut asked = 0;
            settle_with(&mut state, |_, decision| match decision {
                Decision::ChooseEffectOption { source, .. } => {
                    assert_eq!(source, ajani);
                    asked += 1;
                    Action::ChooseEffectOption(1)
                }
                other => panic!("unexpected {other:?}"),
            });
            assert_eq!(asked, 1, "{player:?}, saved {saved}");
        }
    }
}
