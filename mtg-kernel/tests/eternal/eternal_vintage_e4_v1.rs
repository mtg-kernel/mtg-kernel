//! Eternal wave E4: native rules tests for the cards that complete Vintage
//! Jewel Shops and Mono-White Initiative.
#![cfg(feature = "eternal-fixtures")]

#[path = "eternal_vintage_e4_v1/initiative_throne_v1.rs"]
mod initiative_throne_v1;
#[path = "eternal_vintage_e4_v1/owned_artifact_draws.rs"]
mod owned_artifact_draws;
#[path = "eternal_vintage_e4_v1/owned_veil_dragon_draws.rs"]
mod owned_veil_dragon_draws;
#[path = "eternal_vintage_e4_v1/public_extra_turns_v1.rs"]
mod public_extra_turns_v1;

use mtg_kernel::card_def::{
    card_id_by_name, CardCapability, CardDef, CardType, Keywords, Subtype, Supertype, CARD_DEFS,
};
use mtg_kernel::engine::{self, Action, Decision};
use mtg_kernel::event::{self, ProposedEvent};
use mtg_kernel::ids::{ObjectId, PlayerId};
use mtg_kernel::mana::ManaColor;
use mtg_kernel::state::{GameObject, GameState, ObjectStateV4, Step, Target, Zone};

const P0: PlayerId = PlayerId::P0;
const P1: PlayerId = PlayerId::P1;

const E4_CARDS: [&str; 36] = [
    "Mox Emerald",
    "Mox Jet",
    "Mox Pearl",
    "Mox Ruby",
    "Mox Sapphire",
    "Black Lotus",
    "Sol Ring",
    "Mana Crypt",
    "Snow-Covered Island",
    "Strip Mine",
    "Karakas",
    "Tolarian Academy",
    "Ancestral Recall",
    "Time Walk",
    "Mental Misstep",
    "Tinker",
    "Paradoxical Outcome",
    "Coveted Jewel",
    "Mishra's Workshop",
    "Manifold Key",
    "Vexing Bauble",
    "Void Mirror",
    "Trinisphere",
    "Archon of Emeria",
    "Clarion Conqueror",
    "Mana Vault",
    "Time Vault",
    "White Plume Adventurer",
    "Seasoned Dungeoneer",
    "Karn, the Great Creator",
    "Tezzeret, Cruel Captain",
    "Urza's Saga",
    "Phyrexian Metamorph",
    "Witch Enchanter",
    "Anointed Peacekeeper",
    "Chancellor of the Annex",
];

fn def(name: &str) -> &'static CardDef {
    &CARD_DEFS[card_id_by_name(name).unwrap_or_else(|| panic!("{name}")) as usize]
}

/// A first main phase with P0 active and holding priority. Each library
/// holds `library` in order, top first.
fn seeded_game(library: &[&str], seed: u64) -> GameState {
    let ids: Vec<u16> = library
        .iter()
        .map(|name| card_id_by_name(name).unwrap_or_else(|| panic!("{name}")))
        .collect();
    let mut state = GameState::new_from_libraries(
        &ids,
        &ids,
        |id| CARD_DEFS[id as usize].object_name.into(),
        seed,
    );
    state.active_player = P0;
    state.priority_player = P0;
    state.step = Step::Main1;
    state
}

fn game(library: &[&str]) -> GameState {
    seeded_game(library, 0x4534_5649_4e54)
}

fn islands() -> GameState {
    game(&["Island"; 20])
}

fn put(state: &mut GameState, player: PlayerId, name: &str, zone: Zone) -> ObjectId {
    let card_def = card_id_by_name(name).unwrap_or_else(|| panic!("{name}"));
    let id = state.objects.push(GameObject {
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
        Zone::Hand => seat.hand.push(id),
        Zone::Battlefield => seat.battlefield.push(id),
        Zone::Graveyard => seat.graveyard.push(id),
        Zone::Exile => state.exile.push(id),
        _ => panic!("helper zone"),
    }
    id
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

fn next(state: &mut GameState) -> Decision {
    let decision = engine::advance_until_decision(state);
    assert!(!matches!(decision, Decision::Halted { .. }), "{decision:?}");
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
        // "Up to one" targets are chosen through the effect-target prompt.
        Decision::ChooseEffectTargets { legal_targets, .. } => {
            assert!(
                legal_targets.contains(&target),
                "{target:?} not in {legal_targets:?}"
            );
            act(state, Action::ChooseEffectTarget(target));
            if let Decision::ChooseEffectTargets {
                can_finish: true, ..
            } = next(state)
            {
                act(state, Action::FinishEffectSelection);
            }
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

/// Passes every priority window, declaring no attackers or blockers, until
/// `stop` holds before a decision.
fn pass_until(state: &mut GameState, stop: impl Fn(&GameState) -> bool) {
    for _ in 0..400 {
        let decision = next(state);
        if stop(state) {
            return;
        }
        match decision {
            Decision::CastSpellOrPass { .. } => act(state, Action::Pass),
            Decision::DeclareAttackers { .. } => act(state, Action::DeclareAttackers(Vec::new())),
            Decision::DeclareBlockers { .. } => act(state, Action::DeclareBlockers(Vec::new())),
            Decision::OrderTriggers { pending, .. } => {
                act(state, Action::OrderTriggers((0..pending.len()).collect()))
            }
            Decision::Discard { count, choices, .. } => act(
                state,
                Action::Discard(choices.into_iter().take(count as usize).collect()),
            ),
            other => panic!("unexpected decision while passing: {other:?}"),
        }
    }
    panic!("condition never held");
}

#[test]
fn e4_cards_are_full_with_their_printed_characteristics() {
    for name in E4_CARDS {
        assert_eq!(def(name).capability, CardCapability::Full, "{name}");
    }
    for name in [
        "Mox Emerald",
        "Mox Jet",
        "Mox Pearl",
        "Mox Ruby",
        "Mox Sapphire",
        "Black Lotus",
        "Mana Crypt",
    ] {
        let card = def(name);
        assert_eq!(card.types, &[CardType::Artifact], "{name}");
        assert_eq!(card.mana_value, 0, "{name}");
        assert!(card.colors.is_empty(), "{name}");
    }
    assert_eq!(def("Sol Ring").mana_value, 1);
    let island = def("Snow-Covered Island");
    assert!(island.is_land);
    assert_eq!(island.subtypes, &[Subtype::Island]);
    assert_eq!(island.supertypes, &[Supertype::Basic, Supertype::Snow]);
    for name in ["Karakas", "Tolarian Academy"] {
        assert!(def(name).is_land, "{name}");
        assert_eq!(def(name).supertypes, &[Supertype::Legendary], "{name}");
    }
    assert!(def("Strip Mine").is_land);
    assert_eq!(def("Ancestral Recall").types, &[CardType::Instant]);
    assert_eq!(def("Time Walk").types, &[CardType::Sorcery]);
    assert_eq!(def("Time Walk").mana_value, 2);
    for (name, subtypes) in [
        ("Archon of Emeria", &[Subtype::Archon][..]),
        ("Clarion Conqueror", &[Subtype::Dragon][..]),
        (
            "White Plume Adventurer",
            &[Subtype::Orc, Subtype::Cleric][..],
        ),
        (
            "Seasoned Dungeoneer",
            &[Subtype::Human, Subtype::Warrior][..],
        ),
        (
            "Phyrexian Metamorph",
            &[Subtype::Phyrexian, Subtype::Shapeshifter][..],
        ),
        ("Witch Enchanter", &[Subtype::Human, Subtype::Warlock][..]),
        (
            "Anointed Peacekeeper",
            &[Subtype::Human, Subtype::Cleric][..],
        ),
        (
            "Chancellor of the Annex",
            &[Subtype::Phyrexian, Subtype::Angel][..],
        ),
    ] {
        assert_eq!(def(name).subtypes, subtypes, "{name}");
        assert!(def(name).has_type(CardType::Creature), "{name}");
    }
    for name in [
        "Archon of Emeria",
        "Clarion Conqueror",
        "Chancellor of the Annex",
    ] {
        assert!(def(name).keywords.has(Keywords::FLYING), "{name}");
    }
    assert!(def("Anointed Peacekeeper")
        .keywords
        .has(Keywords::VIGILANCE));
    assert!(Subtype::Archon.is_creature_type());
    assert!(!Subtype::Karn.is_creature_type());
    assert_eq!(def("Karn, the Great Creator").subtypes, &[Subtype::Karn]);
    assert_eq!(
        def("Tezzeret, Cruel Captain").subtypes,
        &[Subtype::Tezzeret]
    );
    assert_eq!(def("Karn, the Great Creator").starting_loyalty, Some(5));
    assert_eq!(def("Tezzeret, Cruel Captain").starting_loyalty, Some(4));
    let saga = def("Urza's Saga");
    assert!(saga.is_land && saga.has_type(CardType::Enchantment));
    assert_eq!(saga.subtypes, &[Subtype::Urzas, Subtype::Saga]);
    assert_eq!(
        saga.saga.as_ref().map(|saga| saga.chapter_effects.len()),
        Some(3)
    );
    let witch = def("Witch Enchanter");
    assert_eq!(
        witch.transform_face.as_ref().map(|face| face.name),
        Some("Witch-Blessed Meadow")
    );
    assert_eq!(def("Mental Misstep").mana_value, 1);
    assert!(def("Time Vault").enters_battlefield_tapped);
    assert!(def("Tinker").additional_cost.is_some());
}

// ---- Fast mana ------------------------------------------------------------

#[test]
fn moxen_cost_nothing_and_tap_for_their_color() {
    for (name, color) in [
        ("Mox Emerald", ManaColor::G),
        ("Mox Jet", ManaColor::B),
        ("Mox Pearl", ManaColor::W),
        ("Mox Ruby", ManaColor::R),
        ("Mox Sapphire", ManaColor::U),
    ] {
        let mut state = islands();
        let mox = put(&mut state, P0, name, Zone::Hand);
        cast(&mut state, mox, &[]);
        settled(&mut state);
        assert_eq!(state.objects.get(mox).zone, Zone::Battlefield, "{name}");
        act(&mut state, Action::ActivateManaAbility(mox));
        assert_eq!(mana(&state, P0, color), 1, "{name}");
        assert!(state.objects.get(mox).tapped, "{name}");
    }
}

#[test]
fn black_lotus_sacrifices_for_three_mana_of_one_color() {
    let mut state = islands();
    let lotus = put(&mut state, P0, "Black Lotus", Zone::Battlefield);
    next(&mut state);
    act(
        &mut state,
        Action::ActivateManaAbilityChoice(lotus, ManaColor::G),
    );
    assert_eq!(mana(&state, P0, ManaColor::G), 3);
    assert_eq!(state.objects.get(lotus).zone, Zone::Graveyard);
}

#[test]
fn sol_ring_and_mana_crypt_tap_for_two_colorless() {
    for name in ["Sol Ring", "Mana Crypt"] {
        let mut state = islands();
        let rock = put(&mut state, P0, name, Zone::Battlefield);
        next(&mut state);
        act(&mut state, Action::ActivateManaAbility(rock));
        assert_eq!(mana(&state, P0, ManaColor::C), 2, "{name}");
        assert!(state.objects.get(rock).tapped, "{name}");

        // The payment planner counts both mana: one rock pays a {2} spell.
        let mut state = islands();
        let rock = put(&mut state, P0, name, Zone::Battlefield);
        let wellspring = put(&mut state, P0, "Ichor Wellspring", Zone::Hand);
        cast(&mut state, wellspring, &[]);
        settled(&mut state);
        assert_eq!(
            state.objects.get(wellspring).zone,
            Zone::Battlefield,
            "{name}"
        );
        assert!(state.objects.get(rock).tapped, "{name}");
        assert_eq!(state.players[0].mana_pool, [0; 6], "{name}");
    }
}

#[test]
fn mana_crypt_flips_a_coin_each_upkeep_and_deals_three_on_a_loss() {
    let mut outcomes = Vec::new();
    for seed in 1..=24_u64 {
        let mut state = seeded_game(&["Island"; 20], seed);
        put(&mut state, P0, "Mana Crypt", Zone::Battlefield);
        pass_until(&mut state, |state| {
            state.active_player == P0 && state.step == Step::Main1 && state.turn >= 2
        });
        let life = state.players[0].life;
        assert!(life == 20 || life == 17, "seed {seed}: life {life}");
        assert_eq!(state.players[1].life, 20, "seed {seed}");
        outcomes.push(life);
    }
    assert!(outcomes.contains(&20), "some flips are won");
    assert!(outcomes.contains(&17), "some flips are lost");
}

#[test]
fn tolarian_academy_adds_blue_for_each_artifact() {
    let mut state = islands();
    let academy = put(&mut state, P0, "Tolarian Academy", Zone::Battlefield);
    for _ in 0..3 {
        put(&mut state, P0, "Mishra's Bauble", Zone::Battlefield);
    }
    next(&mut state);
    act(&mut state, Action::ActivateManaAbility(academy));
    assert_eq!(mana(&state, P0, ManaColor::U), 3);

    // No artifact: the planner offers nothing from it.
    let mut state = islands();
    put(&mut state, P0, "Tolarian Academy", Zone::Battlefield);
    let recall = put(&mut state, P0, "Ancestral Recall", Zone::Hand);
    assert!(!castable(&mut state, recall));
    // One artifact pays {U}.
    let mut state = islands();
    let academy = put(&mut state, P0, "Tolarian Academy", Zone::Battlefield);
    put(&mut state, P0, "Mishra's Bauble", Zone::Battlefield);
    let recall = put(&mut state, P0, "Ancestral Recall", Zone::Hand);
    cast(&mut state, recall, &[Target::Player(P0)]);
    settled(&mut state);
    assert!(state.objects.get(academy).tapped);
    assert_eq!(state.players[0].hand.len(), 3);
}

// ---- Lands ----------------------------------------------------------------

#[test]
fn snow_covered_island_is_a_basic_snow_island() {
    let mut state = islands();
    let island = put(&mut state, P0, "Snow-Covered Island", Zone::Hand);
    next(&mut state);
    act(&mut state, Action::PlayLand(island));
    assert!(engine::has_effective_subtype(
        &state,
        island,
        Subtype::Island
    ));
    next(&mut state);
    act(&mut state, Action::ActivateManaAbility(island));
    assert_eq!(mana(&state, P0, ManaColor::U), 1);
}

#[test]
fn strip_mine_taps_for_colorless_and_destroys_any_land() {
    let mut state = islands();
    let mine = put(&mut state, P0, "Strip Mine", Zone::Battlefield);
    next(&mut state);
    act(&mut state, Action::ActivateManaAbility(mine));
    assert_eq!(mana(&state, P0, ManaColor::C), 1);

    let mut state = islands();
    let mine = put(&mut state, P0, "Strip Mine", Zone::Battlefield);
    let island = put(&mut state, P1, "Island", Zone::Battlefield);
    activate(&mut state, mine, 0, &[Target::Object(island)]);
    settled(&mut state);
    assert_eq!(state.objects.get(mine).zone, Zone::Graveyard);
    assert_eq!(state.objects.get(island).zone, Zone::Graveyard);
}

#[test]
fn karakas_taps_for_white_and_returns_a_legendary_creature() {
    let mut state = islands();
    let karakas = put(&mut state, P0, "Karakas", Zone::Battlefield);
    next(&mut state);
    act(&mut state, Action::ActivateManaAbility(karakas));
    assert_eq!(mana(&state, P0, ManaColor::W), 1);

    let mut state = islands();
    let karakas = put(&mut state, P0, "Karakas", Zone::Battlefield);
    let thalia = put(
        &mut state,
        P1,
        "Thalia, Guardian of Thraben",
        Zone::Battlefield,
    );
    let bears = put(&mut state, P1, "Llanowar Elves", Zone::Battlefield);
    assert!(activatable(&mut state, karakas, 0));
    act(&mut state, Action::ActivateAbility(karakas, 0));
    match next(&mut state) {
        Decision::ChooseTargets { legal_targets, .. } => {
            assert!(legal_targets.contains(&Target::Object(thalia)));
            assert!(!legal_targets.contains(&Target::Object(bears)));
            act(&mut state, Action::ChooseTarget(Target::Object(thalia)));
        }
        other => panic!("expected the target, got {other:?}"),
    }
    settled(&mut state);
    assert_eq!(state.objects.get(thalia).zone, Zone::Hand);
    assert!(state.players[1].hand.contains(&thalia));
    assert!(state.objects.get(karakas).tapped);
}

// ---- Power ----------------------------------------------------------------

#[test]
fn ancestral_recall_has_target_player_draw_three() {
    let mut state = islands();
    let recall = put(&mut state, P0, "Ancestral Recall", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::U], 0);
    cast(&mut state, recall, &[Target::Player(P1)]);
    settled(&mut state);
    assert_eq!(state.players[1].hand.len(), 3);
    assert_eq!(state.players[0].hand.len(), 0);
    assert_eq!(state.objects.get(recall).zone, Zone::Graveyard);
}

#[test]
fn time_walk_takes_an_extra_turn() {
    let mut state = islands();
    let walk = put(&mut state, P0, "Time Walk", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::U], 1);
    cast(&mut state, walk, &[]);
    settled(&mut state);
    assert_eq!(state.objects.get(walk).zone, Zone::Graveyard);
    assert!(state.extra_turn_v1.is_some());
    // P0's extra turn: its draw step draws the first card of P0's hand.
    pass_until(&mut state, |state| {
        state.step == Step::Main1 && state.players[0].hand.len() == 1
    });
    assert_eq!(state.active_player, P0, "the extra turn is P0's");
    assert_eq!(state.turn, 1, "an extra turn keeps the round");
    pass_until(&mut state, |state| {
        state.active_player == P1 && state.step == Step::Main1
    });
    assert_eq!(state.players[1].hand.len(), 1, "then P1's regular turn");
}

// ---- Batch two: helpers -----------------------------------------------------

/// Settles, answering every library or effect selection by finishing with
/// whatever is already selected, every option with the first, every Boolean
/// with `false`, and every target prompt with the first legal one.
fn settle_declining_selections(state: &mut GameState) {
    while let Some(decision) = settle(state) {
        match decision {
            Decision::ChooseEffectTargets {
                can_finish: true, ..
            } => act(state, Action::FinishEffectSelection),
            Decision::ChooseEffectTargets { legal_targets, .. } => {
                act(state, Action::ChooseEffectTarget(legal_targets[0]))
            }
            Decision::ChooseEffectOption { .. } => act(state, Action::ChooseEffectOption(0)),
            Decision::ChooseEffectBoolean { .. } => act(state, Action::ChooseEffectBoolean(false)),
            Decision::ChooseTargets { legal_targets, .. } if !legal_targets.is_empty() => {
                act(state, Action::ChooseTarget(legal_targets[0]))
            }
            other => panic!("unexpected choice: {other:?}"),
        }
    }
}

/// P1 becomes the active player in its first main phase, holding priority.
fn opponents_main_phase(state: &mut GameState) {
    state.active_player = P1;
    state.priority_player = P1;
    state.step = Step::Main1;
}

fn plays(state: &GameState, player: PlayerId, name: &str) -> bool {
    state.players[player.index()]
        .battlefield
        .iter()
        .any(|&id| CARD_DEFS[state.objects.get(id).card_def as usize].name == name)
}

/// Passes priority and declares nothing until `answer` handles a decision
/// (returning true), panicking on any other decision.
fn pass_until_answered(
    state: &mut GameState,
    mut answer: impl FnMut(&mut GameState, &Decision) -> bool,
) {
    for _ in 0..400 {
        let decision = next(state);
        if answer(state, &decision) {
            return;
        }
        match decision {
            Decision::CastSpellOrPass { .. } => act(state, Action::Pass),
            Decision::DeclareAttackers { .. } => act(state, Action::DeclareAttackers(Vec::new())),
            Decision::DeclareBlockers { .. } => act(state, Action::DeclareBlockers(Vec::new())),
            Decision::OrderTriggers { pending, .. } => {
                act(state, Action::OrderTriggers((0..pending.len()).collect()))
            }
            other => panic!("unexpected decision: {other:?}"),
        }
    }
    panic!("never answered");
}

// ---- Batch two: spells ------------------------------------------------------

#[test]
fn mental_misstep_counters_a_mana_value_one_spell_for_two_life() {
    let mut state = islands();
    let misstep = put(&mut state, P0, "Mental Misstep", Zone::Hand);
    state.priority_player = P1;
    let bolt = put(&mut state, P1, "Lightning Bolt", Zone::Hand);
    pool(&mut state, P1, &[ManaColor::R], 0);
    cast(&mut state, bolt, &[Target::Player(P0)]);
    assert!(matches!(
        next(&mut state),
        Decision::CastSpellOrPass { player: P1, .. }
    ));
    act(&mut state, Action::Pass);
    // No blue mana: the Phyrexian symbol costs 2 life.
    cast(&mut state, misstep, &[Target::Object(bolt)]);
    settled(&mut state);
    assert_eq!(state.objects.get(bolt).zone, Zone::Graveyard);
    assert_eq!(state.players[0].life, 18);

    // A mana value 2 spell is not a legal target.
    let mut state = islands();
    let misstep = put(&mut state, P0, "Mental Misstep", Zone::Hand);
    opponents_main_phase(&mut state);
    let walk = put(&mut state, P1, "Time Walk", Zone::Hand);
    pool(&mut state, P1, &[ManaColor::U], 1);
    cast(&mut state, walk, &[]);
    assert!(matches!(
        next(&mut state),
        Decision::CastSpellOrPass { player: P1, .. }
    ));
    act(&mut state, Action::Pass);
    assert!(!castable(&mut state, misstep));
}

#[test]
fn tinker_sacrifices_an_artifact_and_puts_one_from_the_library_onto_the_battlefield() {
    let mut state = game(&["Island", "Sol Ring", "Island"]);
    let sol_ring = state.players[0].library[1];
    let mox = put(&mut state, P0, "Mox Pearl", Zone::Battlefield);
    let tinker = put(&mut state, P0, "Tinker", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::U], 2);
    cast(&mut state, tinker, &[]);
    match settle(&mut state) {
        Some(Decision::ChooseEffectTargets { legal_targets, .. }) => {
            assert_eq!(legal_targets, vec![Target::Object(sol_ring)]);
            act(
                &mut state,
                Action::ChooseEffectTarget(Target::Object(sol_ring)),
            );
        }
        other => panic!("expected the search, got {other:?}"),
    }
    settle_declining_selections(&mut state);
    assert_eq!(state.objects.get(mox).zone, Zone::Graveyard);
    assert_eq!(state.objects.get(sol_ring).zone, Zone::Battlefield);
    assert_eq!(state.objects.get(tinker).zone, Zone::Graveyard);

    // Without an artifact to sacrifice, Tinker can't be cast.
    let mut state = islands();
    let tinker = put(&mut state, P0, "Tinker", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::U], 2);
    assert!(!castable(&mut state, tinker));
}

#[test]
fn paradoxical_outcome_returns_nontoken_nonland_permanents_and_draws_for_each() {
    let mut state = islands();
    let ring = put(&mut state, P0, "Sol Ring", Zone::Battlefield);
    let mox = put(&mut state, P0, "Mox Jet", Zone::Battlefield);
    let land = put(&mut state, P0, "Island", Zone::Battlefield);
    let outcome = put(&mut state, P0, "Paradoxical Outcome", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::U], 3);
    assert!(castable(&mut state, outcome));
    act(&mut state, Action::CastSpell(outcome));
    match next(&mut state) {
        Decision::ChooseTargets {
            legal_targets,
            can_finish,
            ..
        } => {
            assert!(can_finish, "any number includes none");
            assert!(legal_targets.contains(&Target::Object(ring)));
            assert!(legal_targets.contains(&Target::Object(mox)));
            assert!(!legal_targets.contains(&Target::Object(land)));
            act(&mut state, Action::ChooseTarget(Target::Object(ring)));
        }
        other => panic!("expected targets, got {other:?}"),
    }
    match next(&mut state) {
        Decision::ChooseTargets { legal_targets, .. } => {
            assert!(!legal_targets.contains(&Target::Object(ring)));
            act(&mut state, Action::ChooseTarget(Target::Object(mox)));
        }
        other => panic!("expected targets, got {other:?}"),
    }
    if let Decision::ChooseTargets { .. } = next(&mut state) {
        act(&mut state, Action::FinishEffectSelection);
    }
    settled(&mut state);
    assert_eq!(state.objects.get(ring).zone, Zone::Hand);
    assert_eq!(state.objects.get(mox).zone, Zone::Hand);
    assert_eq!(state.objects.get(land).zone, Zone::Battlefield);
    // Two returned cards and two draws.
    assert_eq!(state.players[0].hand.len(), 4);
}

#[test]
fn paradoxical_outcome_draw_replacements_follow_actual_returns_both_seats() {
    for drawer in [P0, P1] {
        let opponent = drawer.opponent();
        let mut state = islands();
        state.active_player = drawer;
        state.priority_player = drawer;
        put(&mut state, opponent, "Hullbreacher", Zone::Battlefield);
        put(&mut state, drawer, "Quantum Riddler", Zone::Battlefield);
        let thug = put(&mut state, drawer, "Golgari Thug", Zone::Graveyard);
        let ring = put(&mut state, drawer, "Sol Ring", Zone::Battlefield);
        let mox = put(&mut state, drawer, "Mox Jet", Zone::Battlefield);
        let departed = put(&mut state, drawer, "Mana Vault", Zone::Battlefield);
        let borrowed = put(&mut state, drawer, "Mox Pearl", Zone::Battlefield);
        state.objects.get_mut(borrowed).owner = opponent;
        let land = put(&mut state, drawer, "Island", Zone::Battlefield);
        let token = put(&mut state, drawer, "Treasure Token", Zone::Battlefield);
        assert!(state.objects.get(token).v4.is_token);
        let enemy = put(&mut state, opponent, "Sol Ring", Zone::Battlefield);
        let outcome = put(&mut state, drawer, "Paradoxical Outcome", Zone::Hand);
        let disenchant = put(&mut state, opponent, "Disenchant", Zone::Hand);
        let library = state.players[drawer.index()].library.clone();
        pool(&mut state, drawer, &[ManaColor::U], 3);
        pool(&mut state, opponent, &[ManaColor::W], 1);

        act(&mut state, Action::CastSpell(outcome));
        let Decision::ChooseTargets {
            legal_targets,
            can_finish: true,
            ..
        } = next(&mut state)
        else {
            panic!("expected Outcome's actual optional target menu");
        };
        for eligible in [ring, mox, borrowed, departed] {
            assert!(legal_targets.contains(&Target::Object(eligible)));
        }
        for excluded in [land, token, enemy] {
            assert!(!legal_targets.contains(&Target::Object(excluded)));
        }
        for target in [ring, mox, borrowed, departed] {
            choose_target(&mut state, Target::Object(target));
        }
        if let Decision::ChooseTargets { .. } = next(&mut state) {
            act(&mut state, Action::FinishEffectSelection);
        }
        assert!(
            matches!(next(&mut state), Decision::CastSpellOrPass { player, .. } if player == drawer)
        );
        assert_eq!(state.players[drawer.index()].mana_pool, [0; 6]);
        act(&mut state, Action::Pass);
        cast(&mut state, disenchant, &[Target::Object(departed)]);

        let first = settle(&mut state).expect("the first draw from a real return");
        assert_draw_replacement_prompt(&first, drawer, outcome, thug);
        assert_eq!(state.players[drawer.index()].hand, [ring, mox]);
        assert_eq!(state.players[opponent.index()].hand, [borrowed]);
        assert_eq!(state.objects.get(departed).zone, Zone::Graveyard);
        assert_eq!(state.objects.get(land).zone, Zone::Battlefield);
        assert_eq!(state.objects.get(token).zone, Zone::Battlefield);
        assert_eq!(state.objects.get(enemy).zone, Zone::Battlefield);
        assert_eq!(treasure_count(&state, opponent), 0);

        let mut forged = serde_json::to_value(&state).unwrap();
        let started_at = forged["eternal_owned_draw_progress_v1"]["started_at"]
            .as_u64()
            .unwrap() as usize;
        let returned_at = started_at - 1;
        forged["engine"]["event_history"][returned_at]["EternalOwnedDrawV1"]["journal"]
            ["OutcomeReturnedV1"]["start"] = returned_at.into();
        let forged: GameState = serde_json::from_value(forged).unwrap();
        assert_eq!(
            mtg_kernel::effect::validate_pending_effect_choice(&forged).unwrap_err(),
            "Eternal draw changed its original count",
        );

        let mut opening: GameState =
            serde_json::from_slice(&serde_json::to_vec(&state).unwrap()).unwrap();
        assert_eq!(next(&mut opening), first);
        act(&mut state, Action::FinishEffectSelection);
        let mut declined = restore_draw_answer(&state);
        let second = settle(&mut state).expect("the second draw from a real return");
        assert_eq!(settle(&mut declined), Some(second.clone()));
        assert_eq!(state.state_hash(), declined.state_hash());
        assert_draw_replacement_prompt(&second, drawer, outcome, thug);
        assert_eq!(treasure_count(&state, opponent), 1);

        // Copy a real later suffix, including its legal targets, into the
        // earlier checkpoint while retaining the native completed count.
        let mut skipped = opening.clone();
        skipped.engine.pending_effect = state.engine.pending_effect.clone();
        let skipped: GameState =
            serde_json::from_slice(&serde_json::to_vec(&skipped).unwrap()).unwrap();
        assert_eq!(
            mtg_kernel::effect::validate_pending_effect_choice(&skipped).unwrap_err(),
            "Eternal draw changed its progress or remaining effects",
        );

        act(&mut state, Action::ChooseEffectTarget(Target::Object(thug)));
        let mut accepted = restore_draw_answer(&state);
        for continued in [&mut state, &mut accepted] {
            settled(continued);
            assert_eq!(continued.players[drawer.index()].hand, [ring, mox, thug]);
            assert_eq!(continued.players[drawer.index()].library, library[4..]);
            assert_eq!(continued.players[drawer.index()].draws_this_turn, 0);
            assert_eq!(treasure_count(continued, opponent), 1);
            assert!(serde_json::to_value(&*continued)
                .unwrap()
                .get("eternal_owned_draw_progress_v1")
                .is_none());
        }
        assert_eq!(state.state_hash(), accepted.state_hash());
    }
}

#[test]
fn paradoxical_outcome_with_no_returns_to_its_controller_never_draws_both_seats() {
    for drawer in [P0, P1] {
        for return_borrowed in [false, true] {
            let opponent = drawer.opponent();
            let mut state = islands();
            state.active_player = drawer;
            state.priority_player = drawer;
            put(&mut state, opponent, "Hullbreacher", Zone::Battlefield);
            put(&mut state, drawer, "Quantum Riddler", Zone::Battlefield);
            let thug = put(&mut state, drawer, "Golgari Thug", Zone::Graveyard);
            let borrowed = put(&mut state, drawer, "Sol Ring", Zone::Battlefield);
            state.objects.get_mut(borrowed).owner = opponent;
            let outcome = put(&mut state, drawer, "Paradoxical Outcome", Zone::Hand);
            let library = state.players[drawer.index()].library.clone();
            pool(&mut state, drawer, &[ManaColor::U], 3);
            act(&mut state, Action::CastSpell(outcome));
            if return_borrowed {
                choose_target(&mut state, Target::Object(borrowed));
            }
            if let Decision::ChooseTargets {
                can_finish: true, ..
            } = next(&mut state)
            {
                act(&mut state, Action::FinishEffectSelection);
            }
            settled(&mut state);
            assert_eq!(state.objects.get(outcome).zone, Zone::Graveyard);
            assert_eq!(state.objects.get(thug).zone, Zone::Graveyard);
            assert!(state.players[drawer.index()].hand.is_empty());
            assert_eq!(state.players[drawer.index()].library, library);
            assert_eq!(
                state.players[opponent.index()].hand.contains(&borrowed),
                return_borrowed
            );
            assert_eq!(treasure_count(&state, opponent), 0);
            assert!(serde_json::to_value(&state)
                .unwrap()
                .get("paradoxical_outcome_draw_progress_v1")
                .is_none());
        }
    }
}

#[test]
fn paid_outcome_riddler_count_survives_dredge_and_stops_on_jace_both_seats() {
    for drawer in [P0, P1] {
        for terminal in [false, true] {
            let opponent = drawer.opponent();
            let mut state = if terminal {
                game(&["Island"; 4])
            } else {
                islands()
            };
            state.active_player = drawer;
            state.priority_player = drawer;
            put(&mut state, opponent, "Hullbreacher", Zone::Battlefield);
            let jace = put(&mut state, drawer, "Jace, Wielder of Mysteries", Zone::Hand);
            pool(&mut state, drawer, &[ManaColor::U; 3], 1);
            cast(&mut state, jace, &[]);
            settled(&mut state);
            put(&mut state, drawer, "Quantum Riddler", Zone::Battlefield);
            let thug = put(&mut state, drawer, "Golgari Thug", Zone::Graveyard);
            let ring = put(&mut state, drawer, "Sol Ring", Zone::Battlefield);
            let borrowed = put(&mut state, drawer, "Mox Pearl", Zone::Battlefield);
            state.objects.get_mut(borrowed).owner = opponent;
            let outcome = put(&mut state, drawer, "Paradoxical Outcome", Zone::Hand);
            pool(&mut state, drawer, &[ManaColor::U], 3);
            cast(
                &mut state,
                outcome,
                &[Target::Object(ring), Target::Object(borrowed)],
            );
            if let Decision::ChooseTargets { .. } = next(&mut state) {
                act(&mut state, Action::FinishEffectSelection);
            }
            let first = settle(&mut state).expect("Outcome's first draw");
            assert_draw_replacement_prompt(&first, drawer, outcome, thug);
            assert_eq!(state.players[drawer.index()].mana_pool, [0; 6]);
            assert_eq!(state.players[drawer.index()].hand, [ring]);
            assert_eq!(state.players[opponent.index()].hand, [borrowed]);
            act(&mut state, Action::ChooseEffectTarget(Target::Object(thug)));
            let mut restored = restore_draw_answer(&state);
            if terminal {
                for branch in [&mut state, &mut restored] {
                    let second = settle(branch).expect("Riddler's extra attempt can win");
                    assert_draw_replacement_prompt(&second, drawer, outcome, jace);
                    assert_eq!(branch.players[drawer.index()].hand, [ring, thug]);

                    let mut forged = serde_json::to_value(&*branch).unwrap();
                    let start = forged["eternal_owned_draw_progress_v1"]["started_at"]
                        .as_u64()
                        .unwrap() as usize;
                    forged["engine"]["event_history"][start]["EternalOwnedDrawV1"]["journal"]
                        ["StartedWithRiddlerV1"]["extra"] = 2.into();
                    let forged: GameState = serde_json::from_value(forged).unwrap();
                    assert_eq!(
                        mtg_kernel::effect::validate_pending_effect_choice(&forged).unwrap_err(),
                        "Eternal draw changed its original Riddler adjustment",
                    );

                    act(branch, Action::ChooseEffectTarget(Target::Object(jace)));
                    assert!(matches!(
                        next(branch), Decision::GameOver { winner: Some(player) } if player == drawer
                    ));
                    assert_eq!(treasure_count(branch, opponent), 0);
                }
            } else {
                for branch in [&mut state, &mut restored] {
                    settled(branch);
                    assert_eq!(branch.players[drawer.index()].hand, [ring, thug]);
                    assert_eq!(treasure_count(branch, opponent), 1);
                }
            }
            assert_eq!(state.state_hash(), restored.state_hash());
        }
    }
}

// ---- Batch two: artifacts ---------------------------------------------------

#[test]
fn coveted_jewel_draws_three_taps_for_three_and_changes_hands_when_unblocked() {
    let mut state = islands();
    let jewel = put(&mut state, P0, "Coveted Jewel", Zone::Hand);
    pool(&mut state, P0, &[], 6);
    cast(&mut state, jewel, &[]);
    settled(&mut state);
    assert_eq!(state.objects.get(jewel).zone, Zone::Battlefield);
    assert_eq!(state.players[0].hand.len(), 3);
    act(
        &mut state,
        Action::ActivateManaAbilityChoice(jewel, ManaColor::G),
    );
    assert_eq!(mana(&state, P0, ManaColor::G), 3);

    // P0 attacks P1, who controls a tapped Jewel, and isn't blocked.
    let mut state = islands();
    let jewel = put(&mut state, P1, "Coveted Jewel", Zone::Battlefield);
    state.objects.get_mut(jewel).tapped = true;
    let elves = put(&mut state, P0, "Llanowar Elves", Zone::Battlefield);
    for _ in 0..60 {
        match next(&mut state) {
            Decision::DeclareAttackers { .. } => {
                act(&mut state, Action::DeclareAttackers(vec![elves]))
            }
            Decision::DeclareBlockers { .. } => act(&mut state, Action::DeclareBlockers(vec![])),
            Decision::CastSpellOrPass { .. } if state.step == Step::Main2 => break,
            Decision::CastSpellOrPass { .. } => act(&mut state, Action::Pass),
            Decision::OrderTriggers { pending, .. } => act(
                &mut state,
                Action::OrderTriggers((0..pending.len()).collect()),
            ),
            other => panic!("unexpected decision: {other:?}"),
        }
    }
    assert_eq!(state.objects.get(jewel).controller, P0);
    assert!(state.players[0].battlefield.contains(&jewel));
    assert!(!state.objects.get(jewel).tapped, "it untaps");
    assert_eq!(state.players[0].hand.len(), 3, "the attacker draws three");
    assert_eq!(state.players[1].hand.len(), 0);
}

#[test]
fn coveted_jewel_etb_dredge_preserves_the_other_two_draws_both_seats() {
    for drawer in [P0, P1] {
        let opponent = drawer.opponent();
        let mut state = islands();
        state.active_player = drawer;
        state.priority_player = drawer;
        put(&mut state, opponent, "Hullbreacher", Zone::Battlefield);
        let jewel = put(&mut state, drawer, "Coveted Jewel", Zone::Hand);
        let thug = put(&mut state, drawer, "Golgari Thug", Zone::Graveyard);
        let library = state.players[drawer.index()].library.clone();
        pool(&mut state, drawer, &[], 6);
        cast(&mut state, jewel, &[]);
        let prompt = settle(&mut state).expect("the first actual entry draw");
        assert_draw_replacement_prompt(&prompt, drawer, jewel, thug);
        assert_eq!(state.objects.get(jewel).zone, Zone::Battlefield);
        assert_eq!(state.players[drawer.index()].mana_pool, [0; 6]);
        assert_eq!(treasure_count(&state, opponent), 0);

        let mut declined: GameState =
            serde_json::from_slice(&serde_json::to_vec(&state).unwrap()).unwrap();
        for number in 0..3 {
            let decision = next(&mut declined);
            assert_draw_replacement_prompt(&decision, drawer, jewel, thug);
            assert_eq!(treasure_count(&declined, opponent), number);
            act(&mut declined, Action::FinishEffectSelection);
            if number < 2 {
                assert!(settle(&mut declined).is_some());
            }
        }
        settled(&mut declined);
        assert_eq!(treasure_count(&declined, opponent), 3);
        assert_eq!(declined.players[drawer.index()].library, library);
        assert_eq!(declined.objects.get(thug).zone, Zone::Graveyard);

        act(&mut state, Action::ChooseEffectTarget(Target::Object(thug)));
        settled(&mut state);
        assert_eq!(state.players[drawer.index()].library, library[4..]);
        assert_eq!(state.objects.get(thug).zone, Zone::Hand);
        assert_eq!(treasure_count(&state, opponent), 2);
        assert_eq!(state.players[drawer.index()].draws_this_turn, 0);
    }
}

#[test]
fn paid_coveted_jewel_entry_riddler_adds_one_attempt_both_seats() {
    for drawer in [P0, P1] {
        let opponent = drawer.opponent();
        let mut state = islands();
        state.active_player = drawer;
        state.priority_player = drawer;
        put(&mut state, opponent, "Hullbreacher", Zone::Battlefield);
        put(&mut state, drawer, "Quantum Riddler", Zone::Battlefield);
        let jewel = put(&mut state, drawer, "Coveted Jewel", Zone::Hand);
        let thug = put(&mut state, drawer, "Golgari Thug", Zone::Graveyard);
        pool(&mut state, drawer, &[], 6);
        cast(&mut state, jewel, &[]);
        let first = settle(&mut state).expect("Jewel's first entry draw");
        assert_draw_replacement_prompt(&first, drawer, jewel, thug);
        assert_eq!(state.players[drawer.index()].mana_pool, [0; 6]);
        act(&mut state, Action::FinishEffectSelection);
        let mut restored = restore_draw_answer(&state);
        for branch in [&mut state, &mut restored] {
            for count in 1..4 {
                let prompt = settle(branch).expect("one of the four adjusted attempts");
                assert_draw_replacement_prompt(&prompt, drawer, jewel, thug);
                assert_eq!(treasure_count(branch, opponent), count);
                act(branch, Action::FinishEffectSelection);
            }
            settled(branch);
            assert_eq!(treasure_count(branch, opponent), 4);
            assert_eq!(branch.objects.get(thug).zone, Zone::Graveyard);
            assert!(branch.players[drawer.index()].hand.is_empty());
        }
        assert_eq!(state.state_hash(), restored.state_hash());
    }
}

fn assert_draw_replacement_prompt(
    decision: &Decision,
    drawer: PlayerId,
    jewel: ObjectId,
    thug: ObjectId,
) {
    assert!(
        matches!(
            decision,
            Decision::ChooseEffectTargets {
                player, source, min_targets: 0, max_targets: 1, legal_targets, can_finish: true, ..
            } if *player == drawer && *source == jewel && legal_targets.as_slice() == [Target::Object(thug)]
        ),
        "{decision:?}"
    );
}

fn treasure_count(state: &GameState, player: PlayerId) -> usize {
    let treasure = card_id_by_name("Treasure Token").unwrap();
    state.players[player.index()]
        .battlefield
        .iter()
        .filter(|&&object| state.objects.get(object).card_def == treasure)
        .count()
}

fn restore_draw_answer(state: &GameState) -> GameState {
    let pending = state.engine.pending_effect.as_ref().unwrap();
    assert!(pending.choice.is_none());
    assert!(pending.answered_choice_guard.is_some());
    let restored = serde_json::from_slice(&serde_json::to_vec(state).unwrap()).unwrap();
    mtg_kernel::effect::validate_pending_effect_choice(&restored).unwrap();
    restored
}

/// Cast real removal in response to the source's already published trigger.
fn remove_source_with_draw_waiting(
    state: &mut GameState,
    drawer: PlayerId,
    source: ObjectId,
    name: &str,
    generic: u8,
) {
    let opponent = drawer.opponent();
    assert!(matches!(next(state), Decision::CastSpellOrPass { .. }));
    assert!(state.stack.last().is_some_and(|item| item.source == source
        && item.kind == mtg_kernel::state::StackItemKind::TriggeredAbility));
    if state.priority_player != opponent {
        act(state, Action::Pass);
    }
    let removal = put(state, opponent, name, Zone::Hand);
    pool(state, opponent, &[ManaColor::W], generic);
    cast(state, removal, &[Target::Object(source)]);
    pass_until(state, |state| {
        state.objects.get(source).zone != Zone::Battlefield
            && state.stack.last().is_some_and(|item| item.source == source)
    });
    assert_eq!(state.players[opponent.index()].mana_pool, [0; 6]);
}

fn check_departed_draw_trigger(
    mut state: GameState,
    drawer: PlayerId,
    source: ObjectId,
    original_generation: u32,
    expected: mtg_kernel::eternal_cards_v1::EternalOpV1,
) {
    use mtg_kernel::effect::EffectOp;
    use mtg_kernel::eternal_cards_v1::EternalOpV1;
    use mtg_kernel::eternal_legacy_e8a_v1::E8aOpV1;
    use mtg_kernel::eternal_vintage_e7b_v1::E7bOpV1;
    use mtg_kernel::event_history_v1::EventKindV1;
    use mtg_kernel::standard_cards_v1::StandardOpV1;

    let opponent = drawer.opponent();
    let trigger = state.stack.last().unwrap();
    assert_eq!(
        trigger.kind,
        mtg_kernel::state::StackItemKind::TriggeredAbility
    );
    assert_eq!(
        trigger.inline_effect,
        Some(EffectOp::StandardV1(StandardOpV1::EternalV1(
            expected.clone()
        )))
    );
    let original = trigger.v4.ability_source_contract.unwrap();
    assert_eq!(
        (original.source, original.controller, original.zone),
        (source, drawer, Zone::Battlefield)
    );
    assert_eq!(original.zone_change_count, original_generation);
    assert!(state.objects.get(source).zone_change_count > original_generation);
    assert_ne!(state.objects.get(source).zone, Zone::Battlefield);
    let library = state.players[drawer.index()].library.clone();
    let history_start = state.engine.event_history.len();
    let receipt_count = |state: &GameState| {
        state.engine.event_history[history_start..]
            .iter()
            .filter(|event| event.kind_v1() == EventKindV1::EternalOwnedDrawV1)
            .count()
    };

    let mut unopposed = state.clone();
    settled(&mut unopposed);
    assert_eq!(unopposed.players[drawer.index()].library, library);
    assert_eq!(treasure_count(&unopposed, opponent), 1);
    assert_eq!(receipt_count(&unopposed), 0);

    let thug = put(&mut state, drawer, "Golgari Thug", Zone::Graveyard);
    let prompt = settle(&mut state).expect("a replacement choice from the departed source");
    assert_draw_replacement_prompt(&prompt, drawer, source, thug);
    assert_eq!(receipt_count(&state), 1);
    assert_eq!(treasure_count(&state, opponent), 0);
    let mut forged = state.clone();
    let eternal = forged.eternal_v1.as_mut().unwrap();
    let changed = match expected {
        EternalOpV1::E7bV1(E7bOpV1::DrawOneV1) => {
            eternal.e7b.skimmer_uses.clear();
            true
        }
        EternalOpV1::E8aV1(E8aOpV1::DrawOneV1) => {
            eternal.e8a.chandra_emblems[0].0 = opponent;
            true
        }
        _ => false,
    };
    if changed {
        let forged: GameState =
            serde_json::from_slice(&serde_json::to_vec(&forged).unwrap()).unwrap();
        assert_eq!(
            mtg_kernel::effect::validate_pending_effect_choice(&forged).unwrap_err(),
            "Eternal draw progress lost its original source",
        );
    }
    let mut declined: GameState =
        serde_json::from_slice(&serde_json::to_vec(&state).unwrap()).unwrap();
    assert_eq!(next(&mut declined), prompt);
    act(&mut declined, Action::FinishEffectSelection);
    let mut restored_decline = restore_draw_answer(&declined);
    for branch in [&mut declined, &mut restored_decline] {
        settled(branch);
        assert_eq!(branch.players[drawer.index()].library, library);
        assert_eq!(branch.objects.get(thug).zone, Zone::Graveyard);
        assert_eq!(treasure_count(branch, opponent), 1);
        assert_eq!(receipt_count(branch), 2);
    }
    assert_eq!(declined.state_hash(), restored_decline.state_hash());

    act(&mut state, Action::ChooseEffectTarget(Target::Object(thug)));
    let mut restored_dredge = restore_draw_answer(&state);
    for branch in [&mut state, &mut restored_dredge] {
        settled(branch);
        assert_eq!(branch.players[drawer.index()].library, library[4..]);
        assert_eq!(branch.objects.get(thug).zone, Zone::Hand);
        assert_eq!(treasure_count(branch, opponent), 0);
        assert_eq!(receipt_count(branch), 2);
    }
    assert_eq!(state.state_hash(), restored_dredge.state_hash());
}

#[test]
fn paid_endstone_land_draw_survives_source_departure_both_seats() {
    use mtg_kernel::eternal_cards_v1::EternalOpV1;
    use mtg_kernel::eternal_e5a_v1::E5aOpV1;

    for drawer in [P0, P1] {
        let mut state = islands();
        state.active_player = drawer;
        state.priority_player = drawer;
        put(
            &mut state,
            drawer.opponent(),
            "Hullbreacher",
            Zone::Battlefield,
        );
        let stone = put(&mut state, drawer, "The Endstone", Zone::Hand);
        pool(&mut state, drawer, &[], 7);
        cast(&mut state, stone, &[]);
        settled(&mut state);
        assert_eq!(state.players[drawer.index()].mana_pool, [0; 6]);
        let original = state.objects.get(stone).zone_change_count;
        let land = put(&mut state, drawer, "Island", Zone::Hand);
        act(&mut state, Action::PlayLand(land));
        remove_source_with_draw_waiting(&mut state, drawer, stone, "Disenchant", 1);
        assert_eq!(state.objects.get(stone).zone, Zone::Graveyard);
        assert_eq!(state.objects.get(land).zone, Zone::Battlefield);
        check_departed_draw_trigger(
            state,
            drawer,
            stone,
            original,
            EternalOpV1::E5aV1(E5aOpV1::EndstoneDrawV1),
        );
    }
}

#[test]
fn paid_kishla_graveyard_departure_draw_survives_source_departure_both_seats() {
    use mtg_kernel::eternal_cards_v1::EternalOpV1;
    use mtg_kernel::eternal_vintage_e7b_v1::E7bOpV1;

    for drawer in [P0, P1] {
        let mut state = islands();
        state.active_player = drawer;
        state.priority_player = drawer;
        put(
            &mut state,
            drawer.opponent(),
            "Hullbreacher",
            Zone::Battlefield,
        );
        let skimmer = put(&mut state, drawer, "Kishla Skimmer", Zone::Hand);
        pool(&mut state, drawer, &[ManaColor::G, ManaColor::U], 0);
        cast(&mut state, skimmer, &[]);
        settled(&mut state);
        let original = state.objects.get(skimmer).zone_change_count;
        let creature = put(&mut state, drawer, "Llanowar Elves", Zone::Graveyard);
        let reanimate = put(&mut state, drawer, "Reanimate", Zone::Hand);
        pool(&mut state, drawer, &[ManaColor::B], 0);
        cast(&mut state, reanimate, &[Target::Object(creature)]);
        pass_until(&mut state, |state| {
            state
                .stack
                .last()
                .is_some_and(|item| item.source == skimmer)
        });
        assert_eq!(state.objects.get(creature).zone, Zone::Battlefield);
        assert_eq!(state.players[drawer.index()].mana_pool, [0; 6]);
        remove_source_with_draw_waiting(&mut state, drawer, skimmer, "Swords to Plowshares", 0);
        assert_eq!(state.objects.get(skimmer).zone, Zone::Exile);
        check_departed_draw_trigger(
            state,
            drawer,
            skimmer,
            original,
            EternalOpV1::E7bV1(E7bOpV1::DrawOneV1),
        );
    }
}

#[test]
fn paid_chandra_emblem_owns_the_draw_after_chandra_leaves_both_seats() {
    use mtg_kernel::eternal_cards_v1::EternalOpV1;
    use mtg_kernel::eternal_legacy_e8a_v1::E8aOpV1;

    for drawer in [P0, P1] {
        let opponent = drawer.opponent();
        let mut state = islands();
        state.active_player = drawer;
        state.priority_player = drawer;
        put(&mut state, opponent, "Hullbreacher", Zone::Battlefield);
        let chandra = put(
            &mut state,
            drawer,
            "Chandra, Chill of Compliance",
            Zone::Hand,
        );
        pool(&mut state, drawer, &[ManaColor::U, ManaColor::U], 1);
        cast(&mut state, chandra, &[]);
        settled(&mut state);
        let original = state.objects.get(chandra).zone_change_count;
        mtg_kernel::planeswalker_v1::change_loyalty(&mut state, chandra, 3);
        activate(&mut state, chandra, 3, &[]);
        settled(&mut state);
        assert_eq!(state.objects.get(chandra).zone, Zone::Graveyard);
        let bolt = put(&mut state, drawer, "Lightning Bolt", Zone::Hand);
        pool(&mut state, drawer, &[ManaColor::R], 0);
        cast(&mut state, bolt, &[Target::Player(opponent)]);
        pass_until(&mut state, |state| {
            state
                .stack
                .last()
                .is_some_and(|item| item.source == chandra)
        });
        assert_eq!(state.players[drawer.index()].mana_pool, [0; 6]);
        check_departed_draw_trigger(
            state,
            drawer,
            chandra,
            original,
            EternalOpV1::E8aV1(E8aOpV1::DrawOneV1),
        );
    }
}

#[test]
fn eternal_draw_spells_preserve_paid_cast_origins_and_replacements_both_seats() {
    for drawer in [P0, P1] {
        for name in ["Plunder the Trollshaws", "Twinned Vision"] {
            let opponent = drawer.opponent();
            let mut state = islands();
            state.active_player = drawer;
            state.priority_player = drawer;
            put(&mut state, opponent, "Hullbreacher", Zone::Battlefield);
            let thug = put(&mut state, drawer, "Golgari Thug", Zone::Graveyard);
            let spell = put(&mut state, drawer, name, Zone::Hand);
            let library = state.players[drawer.index()].library.clone();
            pool(&mut state, drawer, &[ManaColor::U], 1);
            cast(&mut state, spell, &[]);
            let first = settle(&mut state).expect("one replacement choice for the paid hand cast");
            assert_draw_replacement_prompt(&first, drawer, spell, thug);
            act(&mut state, Action::FinishEffectSelection);
            settled(&mut state);
            assert_eq!(treasure_count(&state, opponent), 1);
            assert_eq!(state.objects.get(spell).zone, Zone::Graveyard);

            if name == "Twinned Vision" {
                let discard = put(&mut state, drawer, "Island", Zone::Hand);
                let kept = put(&mut state, drawer, "Lightning Bolt", Zone::Hand);
                pool(&mut state, drawer, &[ManaColor::U, ManaColor::R], 1);
                cast(&mut state, spell, &[]);
                assert!(matches!(next(&mut state),
                    Decision::Discard { ref choices, .. }
                        if choices.contains(&discard) && choices.contains(&kept)));
                act(&mut state, Action::Discard(vec![discard]));
                assert_eq!(state.objects.get(discard).zone, Zone::Graveyard);
            } else {
                pool(&mut state, drawer, &[ManaColor::U], 3);
                cast(&mut state, spell, &[]);
            }
            let first = settle(&mut state).expect("first draw of the paid flashback cast");
            assert_draw_replacement_prompt(&first, drawer, spell, thug);
            assert_eq!(state.players[drawer.index()].mana_pool, [0; 6]);
            act(&mut state, Action::FinishEffectSelection);
            let mut declined = restore_draw_answer(&state);
            let second = settle(&mut state).expect("second draw of the paid flashback cast");
            assert_draw_replacement_prompt(&second, drawer, spell, thug);
            assert_eq!(settle(&mut declined), Some(second));
            assert_eq!(state.state_hash(), declined.state_hash());
            act(&mut state, Action::ChooseEffectTarget(Target::Object(thug)));
            let mut dredged = restore_draw_answer(&state);
            for branch in [&mut state, &mut dredged] {
                settled(branch);
                assert_eq!(branch.players[drawer.index()].library, library[4..]);
                assert_eq!(branch.objects.get(thug).zone, Zone::Hand);
                assert_eq!(branch.objects.get(spell).zone, Zone::Exile);
                assert_eq!(treasure_count(branch, opponent), 2);
            }
            assert_eq!(state.state_hash(), dredged.state_hash());
        }
    }
}

#[test]
fn paid_plunder_ignores_a_nondrawers_dredger_without_owned_receipts_both_seats() {
    use mtg_kernel::event_history_v1::EventKindV1;

    for drawer in [P0, P1] {
        let opponent = drawer.opponent();
        let mut state = islands();
        state.active_player = drawer;
        state.priority_player = drawer;
        let thug = put(&mut state, opponent, "Golgari Thug", Zone::Graveyard);
        let spell = put(&mut state, drawer, "Plunder the Trollshaws", Zone::Hand);
        let library = state.players[drawer.index()].library.clone();
        pool(&mut state, drawer, &[ManaColor::U], 1);
        cast(&mut state, spell, &[]);
        settled(&mut state);
        assert_eq!(state.players[drawer.index()].hand, [library[0]]);
        assert_eq!(state.players[drawer.index()].library, library[1..]);
        assert_eq!(state.objects.get(thug).zone, Zone::Graveyard);
        assert!(!state
            .engine
            .event_history
            .iter()
            .any(|event| { event.kind_v1() == EventKindV1::EternalOwnedDrawV1 }));
        assert!(serde_json::to_value(&state)
            .unwrap()
            .get("eternal_owned_draw_progress_v1")
            .is_none());
    }
}

#[test]
fn paid_plunder_reaches_a_later_jace_choice_after_the_exempt_draw_both_seats() {
    for drawer in [P0, P1] {
        let opponent = drawer.opponent();
        let mut state = game(&["Island"; 5]);
        state.active_player = drawer;
        state.priority_player = drawer;
        put(&mut state, opponent, "Hullbreacher", Zone::Battlefield);
        let jace = put(&mut state, drawer, "Jace, Wielder of Mysteries", Zone::Hand);
        pool(
            &mut state,
            drawer,
            &[ManaColor::U, ManaColor::U, ManaColor::U],
            1,
        );
        cast(&mut state, jace, &[]);
        settled(&mut state);
        let thug = put(&mut state, drawer, "Golgari Thug", Zone::Graveyard);
        let cast_turn = state.turn;
        pass_until(&mut state, |state| {
            state.active_player == drawer && state.turn != cast_turn && state.step == Step::Draw
        });
        assert!(
            matches!(next(&mut state), Decision::ChooseEffectOption { player, source, option_count: 2 }
            if player == drawer && source == thug)
        );
        act(&mut state, Action::ChooseEffectOption(1));
        let [last_card] = state.players[drawer.index()].library.as_slice() else {
            panic!("draw-step dredge should leave the last card");
        };
        let last_card = *last_card;
        let spell = put(
            &mut state,
            drawer,
            "Plunder the Trollshaws",
            Zone::Graveyard,
        );
        pool(&mut state, drawer, &[ManaColor::U], 3);
        cast(&mut state, spell, &[]);
        let prompt = settle(&mut state).expect("the second draw has competing replacements");
        assert_draw_replacement_prompt(&prompt, drawer, spell, jace);
        assert!(state.players[drawer.index()].hand.contains(&last_card));
        assert!(state.players[drawer.index()].library.is_empty());
        assert_eq!(treasure_count(&state, opponent), 0);
        act(&mut state, Action::FinishEffectSelection);
        settled(&mut state);
        assert_eq!(treasure_count(&state, opponent), 1);
        assert_eq!(state.objects.get(spell).zone, Zone::Exile);
    }
}

#[test]
fn paid_psychic_frog_combat_draw_offers_replacements_both_seats() {
    for drawer in [P0, P1] {
        let opponent = drawer.opponent();
        let mut state = islands();
        state.active_player = drawer;
        state.priority_player = drawer;
        let frog = put(&mut state, drawer, "Psychic Frog", Zone::Hand);
        pool(&mut state, drawer, &[ManaColor::U, ManaColor::B], 0);
        cast(&mut state, frog, &[]);
        settled(&mut state);
        assert_eq!(state.players[drawer.index()].mana_pool, [0; 6]);

        let cast_turn = state.turn;
        pass_until(&mut state, |s| {
            s.active_player == drawer && s.turn != cast_turn && s.step == Step::DeclareAttackers
        });
        put(&mut state, opponent, "Hullbreacher", Zone::Battlefield);
        let thug = put(&mut state, drawer, "Golgari Thug", Zone::Graveyard);
        let library = state.players[drawer.index()].library.clone();
        act(&mut state, Action::DeclareAttackers(vec![frog]));
        pass_until(&mut state, |s| s.step == Step::DeclareBlockers);
        act(&mut state, Action::DeclareBlockers(vec![]));
        pass_until(&mut state, |s| {
            s.engine
                .pending_effect
                .as_ref()
                .is_some_and(|pending| pending.ctx.source == frog)
        });
        assert_eq!(state.players[opponent.index()].life, 19);
        assert_draw_replacement_prompt(&next(&mut state), drawer, frog, thug);
        let mut declined = state.clone();
        act(&mut declined, Action::FinishEffectSelection);
        settled(&mut declined);
        assert_eq!(declined.players[drawer.index()].library, library);
        assert_eq!(treasure_count(&declined, opponent), 1);
        act(&mut state, Action::ChooseEffectTarget(Target::Object(thug)));
        let mut restored = restore_draw_answer(&state);
        for branch in [&mut state, &mut restored] {
            settled(branch);
            assert_eq!(branch.players[drawer.index()].library, library[4..]);
            assert_eq!(branch.objects.get(thug).zone, Zone::Hand);
            assert_eq!(treasure_count(branch, opponent), 0);
        }
        assert_eq!(state.state_hash(), restored.state_hash());
    }
}

#[test]
fn paid_tamiyo_ultimate_keeps_its_starting_draw_count_and_tail_both_seats() {
    for drawer in [P0, P1] {
        let opponent = drawer.opponent();
        let mut state = islands();
        state.active_player = drawer;
        state.priority_player = drawer;
        let tamiyo = put(
            &mut state,
            drawer,
            "Tamiyo, Inquisitive Student",
            Zone::Hand,
        );
        let recall = put(&mut state, drawer, "Ancestral Recall", Zone::Hand);
        pool(&mut state, drawer, &[ManaColor::U, ManaColor::U], 0);
        cast(&mut state, tamiyo, &[]);
        settled(&mut state);
        cast(&mut state, recall, &[Target::Player(drawer)]);
        settled(&mut state);
        assert_eq!(state.objects.get(tamiyo).v4.face_index, 1);
        assert_eq!(state.players[drawer.index()].mana_pool, [0; 6]);
        mtg_kernel::planeswalker_v1::change_loyalty(&mut state, tamiyo, 5);
        put(&mut state, opponent, "Hullbreacher", Zone::Battlefield);
        let thug = put(&mut state, drawer, "Golgari Thug", Zone::Graveyard);
        let imp = put(&mut state, drawer, "Stinkweed Imp", Zone::Graveyard);
        let library = state.players[drawer.index()].library.clone();
        let total = library.len().div_ceil(2);
        assert_eq!(total, 9);
        activate(&mut state, tamiyo, 2, &[]);
        let first = settle(&mut state).expect("first draw of the actual -7 activation");
        assert!(
            matches!(first, Decision::ChooseEffectTargets { player, source, legal_targets, .. }
            if player == drawer && source == tamiyo && legal_targets.contains(&Target::Object(thug)))
        );
        assert_eq!(state.objects.get(tamiyo).zone, Zone::Graveyard);
        act(&mut state, Action::ChooseEffectTarget(Target::Object(thug)));
        let mut restored = restore_draw_answer(&state);
        let second = settle(&mut state).expect("dredge leaves another replacement choice");
        assert_eq!(settle(&mut restored), Some(second.clone()));
        assert_eq!(state.state_hash(), restored.state_hash());
        assert_draw_replacement_prompt(&second, drawer, tamiyo, imp);
        assert_eq!(state.players[drawer.index()].library, library[4..]);

        let saved = serde_json::to_value(&state).unwrap();
        let mut forged = saved.clone();
        let later_history_index = state.engine.event_history.len() - 1;
        assert_eq!(
            state.engine.event_history[later_history_index].kind_v1(),
            mtg_kernel::event_history_v1::EventKindV1::EternalOwnedDrawV1,
        );
        forged["eternal_owned_draw_progress_v1"]["started_at"] =
            serde_json::json!(later_history_index);
        let forged: GameState = serde_json::from_value(forged).unwrap();
        assert_eq!(
            mtg_kernel::effect::validate_pending_effect_choice(&forged).unwrap_err(),
            "Eternal draw lost its native start",
        );

        let started_at = saved["eternal_owned_draw_progress_v1"]["started_at"]
            .as_u64()
            .unwrap() as usize;
        let mut changed_count = saved;
        let start = &mut changed_count["engine"]["event_history"][started_at]["EternalOwnedDrawV1"]
            ["journal"]["Started"];
        assert_eq!(
            start["initial_library_len"],
            serde_json::json!(library.len())
        );
        let current_len = state.players[drawer.index()].library.len();
        start["initial_library_len"] = serde_json::json!(current_len);
        start["total"] = serde_json::json!(current_len.div_ceil(2));
        let changed_count: GameState = serde_json::from_value(changed_count).unwrap();
        assert_eq!(
            mtg_kernel::effect::validate_pending_effect_choice(&changed_count).unwrap_err(),
            "Eternal draw changed its original count",
        );

        let mut later = state.clone();
        act(&mut later, Action::FinishEffectSelection);
        assert!(settle(&mut later).is_some());
        let mut skipped = state.clone();
        skipped.engine.pending_effect = later.engine.pending_effect.clone();
        let mut skipped = serde_json::to_value(&skipped).unwrap();
        skipped["eternal_owned_draw_progress_v1"] =
            serde_json::to_value(&later).unwrap()["eternal_owned_draw_progress_v1"].clone();
        let skipped: GameState = serde_json::from_value(skipped).unwrap();
        assert_eq!(
            mtg_kernel::effect::validate_pending_effect_choice(&skipped).unwrap_err(),
            "Eternal draw changed its native completed attempts",
        );

        let mut replay = state.clone();
        let pending = replay.engine.pending_effect.as_mut().unwrap();
        pending.choice = None;
        pending.frames = vec![mtg_kernel::effect::EffectFrame::Program {
            op: mtg_kernel::eternal_cards_v1::tamiyo_minus_seven(),
            path: Vec::new(),
        }];
        let mut replay = serde_json::to_value(&replay).unwrap();
        replay["eternal_owned_draw_progress_v1"] = serde_json::Value::Null;
        let replay: GameState = serde_json::from_value(replay).unwrap();
        assert_eq!(
            mtg_kernel::effect::validate_pending_effect_choice(&replay).unwrap_err(),
            "Eternal draw already started its original instruction",
        );

        for completed in 1..total {
            assert_eq!(treasure_count(&state, opponent), completed - 1);
            assert!(!state
                .eternal_v1
                .as_ref()
                .is_some_and(|eternal| { eternal.no_maximum_hand_size[drawer.index()] }));
            act(&mut state, Action::FinishEffectSelection);
            if completed + 1 < total {
                assert!(settle(&mut state).is_some());
            }
        }
        settled(&mut state);
        assert_eq!(treasure_count(&state, opponent), total - 1);
        assert_eq!(state.players[drawer.index()].library, library[4..]);
        assert!(state.eternal_v1.as_ref().unwrap().no_maximum_hand_size[drawer.index()]);
        assert!(serde_json::to_value(&state)
            .unwrap()
            .get("eternal_owned_draw_progress_v1")
            .is_none());
    }
}

#[test]
fn paid_plunder_offers_jace_or_hullbreacher_and_stops_on_win_both_seats() {
    for drawer in [P0, P1] {
        let opponent = drawer.opponent();
        let mut state = game(&[]);
        state.active_player = drawer;
        state.priority_player = drawer;
        put(&mut state, opponent, "Hullbreacher", Zone::Battlefield);
        let jace = put(&mut state, drawer, "Jace, Wielder of Mysteries", Zone::Hand);
        pool(
            &mut state,
            drawer,
            &[ManaColor::U, ManaColor::U, ManaColor::U],
            1,
        );
        cast(&mut state, jace, &[]);
        settled(&mut state);
        let plunder = put(
            &mut state,
            drawer,
            "Plunder the Trollshaws",
            Zone::Graveyard,
        );
        pool(&mut state, drawer, &[ManaColor::U], 3);
        cast(&mut state, plunder, &[]);
        let first = settle(&mut state).expect("Jace and Hullbreacher compete for the first draw");
        assert_draw_replacement_prompt(&first, drawer, plunder, jace);
        act(&mut state, Action::FinishEffectSelection);
        let second = settle(&mut state).expect("the second attempted draw");
        assert_draw_replacement_prompt(&second, drawer, plunder, jace);
        assert_eq!(treasure_count(&state, opponent), 1);
        act(&mut state, Action::ChooseEffectTarget(Target::Object(jace)));
        let mut restored = restore_draw_answer(&state);
        for branch in [&mut state, &mut restored] {
            assert!(
                matches!(next(branch), Decision::GameOver { winner: Some(player) } if player == drawer)
            );
            assert_eq!(treasure_count(branch, opponent), 1);
            assert!(serde_json::to_value(&*branch)
                .unwrap()
                .get("eternal_owned_draw_progress_v1")
                .is_none());
        }
        assert_eq!(state.state_hash(), restored.state_hash());
    }
}

#[test]
fn paid_tamiyo_ultimate_stops_on_jace_alone_after_dredge_both_seats() {
    use mtg_kernel::event::CommittedEvent;

    for drawer in [P0, P1] {
        let mut state = game(&["Island"; 9]);
        state.active_player = drawer;
        state.priority_player = drawer;
        let tamiyo = put(
            &mut state,
            drawer,
            "Tamiyo, Inquisitive Student",
            Zone::Hand,
        );
        let recall = put(&mut state, drawer, "Ancestral Recall", Zone::Hand);
        pool(&mut state, drawer, &[ManaColor::U, ManaColor::U], 0);
        cast(&mut state, tamiyo, &[]);
        settled(&mut state);
        cast(&mut state, recall, &[Target::Player(drawer)]);
        settled(&mut state);
        assert_eq!(state.objects.get(tamiyo).v4.face_index, 1);
        assert_eq!(state.players[drawer.index()].library.len(), 6);
        mtg_kernel::planeswalker_v1::change_loyalty(&mut state, tamiyo, 5);

        let jace = put(&mut state, drawer, "Jace, Wielder of Mysteries", Zone::Hand);
        pool(
            &mut state,
            drawer,
            &[ManaColor::U, ManaColor::U, ManaColor::U],
            1,
        );
        cast(&mut state, jace, &[]);
        settled(&mut state);
        let troll = put(&mut state, drawer, "Golgari Grave-Troll", Zone::Graveyard);
        let history_start = state.engine.event_history.len();
        activate(&mut state, tamiyo, 2, &[]);
        let first = settle(&mut state).expect("dredge is legal before the library is empty");
        assert_draw_replacement_prompt(&first, drawer, tamiyo, troll);
        act(
            &mut state,
            Action::ChooseEffectTarget(Target::Object(troll)),
        );
        let mut restored = restore_draw_answer(&state);
        for branch in [&mut state, &mut restored] {
            assert!(
                matches!(next(branch), Decision::GameOver { winner: Some(player) } if player == drawer)
            );
            assert!(branch.players[drawer.index()].library.is_empty());
            assert_eq!(branch.objects.get(troll).zone, Zone::Hand);
            assert_eq!(
                branch.engine.event_history[history_start..].iter().filter(|event| {
                    matches!(event, CommittedEvent::Draw { player, object: None } if *player == drawer)
                }).count(),
                1,
                "Jace's win skips Tamiyo's third draw attempt",
            );
            assert!(!branch.players[drawer.index()].drew_from_empty);
            assert!(!branch
                .eternal_v1
                .as_ref()
                .is_some_and(|eternal| { eternal.no_maximum_hand_size[drawer.index()] }));
            assert!(serde_json::to_value(&*branch)
                .unwrap()
                .get("eternal_owned_draw_progress_v1")
                .is_none());
        }
        assert_eq!(state.state_hash(), restored.state_hash());
    }
}

#[test]
fn coveted_jewel_combat_draws_finish_before_transfer_both_seats() {
    use mtg_kernel::effect::{EffectTargetSelectionPurpose, PendingEffectChoice};

    for drawer in [P0, P1] {
        for remove_jewel in [false, true] {
            let defender = drawer.opponent();
            let mut state = islands();
            state.active_player = defender;
            state.priority_player = defender;
            put(&mut state, defender, "Hullbreacher", Zone::Battlefield);
            let jewel = put(&mut state, defender, "Coveted Jewel", Zone::Hand);
            let attacker = put(&mut state, drawer, "Llanowar Elves", Zone::Battlefield);
            pool(&mut state, defender, &[], 6);
            cast(&mut state, jewel, &[]);
            settled(&mut state);
            assert_eq!(state.players[defender.index()].hand.len(), 3);
            act(
                &mut state,
                Action::ActivateManaAbilityChoice(jewel, ManaColor::G),
            );
            assert_eq!(mana(&state, defender, ManaColor::G), 3);
            assert!(state.objects.get(jewel).tapped);
            let jewel_generation = state.objects.get(jewel).zone_change_count;

            pass_until(&mut state, |s| {
                s.active_player == drawer && s.step == Step::DeclareAttackers
            });
            put(&mut state, drawer, "Quantum Riddler", Zone::Battlefield);
            let thug = put(&mut state, drawer, "Golgari Thug", Zone::Graveyard);
            let library = state.players[drawer.index()].library.clone();
            let draws_before = state.players[drawer.index()].draws_this_turn;
            act(&mut state, Action::DeclareAttackers(vec![attacker]));
            pass_until(&mut state, |s| s.step == Step::DeclareBlockers);
            act(&mut state, Action::DeclareBlockers(vec![]));
            assert!(
                state
                    .engine
                    .pending_triggers
                    .iter()
                    .any(|trigger| trigger.source == jewel),
                "Jewel triggers at the declaration even without a committed event",
            );
            if remove_jewel {
                let disenchant = put(&mut state, drawer, "Disenchant", Zone::Hand);
                pool(&mut state, drawer, &[ManaColor::W], 1);
                cast(&mut state, disenchant, &[Target::Object(jewel)]);
            }

            let prompt = settle(&mut state).expect("the combat trigger's first draw");
            assert_draw_replacement_prompt(&prompt, drawer, jewel, thug);
            let source = state
                .engine
                .pending_effect
                .as_ref()
                .unwrap()
                .resolving_item
                .v4
                .ability_source_contract
                .unwrap();
            assert_eq!(
                (source.controller, source.zone_change_count),
                (defender, jewel_generation)
            );
            assert_eq!(
                state.objects.get(jewel).zone,
                if remove_jewel {
                    Zone::Graveyard
                } else {
                    Zone::Battlefield
                }
            );
            assert_eq!(treasure_count(&state, defender), 0);

            let mut forged = state.clone();
            let pending = forged.engine.pending_effect.as_mut().unwrap();
            pending.frames.truncate(1);
            let Some(PendingEffectChoice::SelectTargets {
                path,
                purpose: EffectTargetSelectionPurpose::EternalV1 { choice },
                ..
            }) = pending.choice.as_mut()
            else {
                panic!("expected the original draw replacement choice");
            };
            *path = vec![2];
            choice.path.clone_from(path);
            choice.remaining.clone_from(&pending.frames);
            let forged: GameState =
                serde_json::from_slice(&serde_json::to_vec(&forged).unwrap()).unwrap();
            assert_eq!(
                mtg_kernel::effect::validate_pending_effect_choice(&forged).unwrap_err(),
                "Eternal draw changed its progress or remaining effects",
            );

            act(&mut state, Action::FinishEffectSelection);
            let mut declined = restore_draw_answer(&state);
            let second = settle(&mut state).expect("the combat trigger's second draw");
            assert_eq!(settle(&mut declined), Some(second.clone()));
            assert_eq!(state.state_hash(), declined.state_hash());
            assert_draw_replacement_prompt(&second, drawer, jewel, thug);
            assert_eq!(treasure_count(&state, defender), 1);
            assert_eq!(state.objects.get(jewel).controller, defender);
            if !remove_jewel {
                assert!(state.objects.get(jewel).tapped);
            }
            let mut restored: GameState =
                serde_json::from_slice(&serde_json::to_vec(&state).unwrap()).unwrap();
            assert_eq!(second, next(&mut restored));
            for continued in [&mut state, &mut restored] {
                act(continued, Action::ChooseEffectTarget(Target::Object(thug)));
            }
            let mut accepted = restore_draw_answer(&state);
            for continued in [&mut state, &mut restored, &mut accepted] {
                settled(continued);
                assert_eq!(continued.objects.get(thug).zone, Zone::Hand);
                assert_eq!(continued.players[drawer.index()].library, library[4..]);
                assert_eq!(
                    continued.players[drawer.index()].draws_this_turn,
                    draws_before
                );
                assert_eq!(treasure_count(continued, defender), 3);
                let live = continued.objects.get(jewel);
                if remove_jewel {
                    assert_eq!((live.zone, live.controller), (Zone::Graveyard, defender));
                } else {
                    assert_eq!((live.zone, live.controller), (Zone::Battlefield, drawer));
                    assert_eq!(live.zone_change_count, jewel_generation);
                    assert!(!live.tapped);
                }
                assert!(serde_json::to_value(&*continued)
                    .unwrap()
                    .get("eternal_owned_draw_progress_v1")
                    .is_none());
            }
            assert_eq!(state.state_hash(), restored.state_hash());
            assert_eq!(state.state_hash(), accepted.state_hash());
        }
    }
}

#[test]
fn paid_coveted_jewel_combat_jace_stops_before_transfer_both_seats() {
    use mtg_kernel::event::{self, ProposedEvent};

    for drawer in [P0, P1] {
        let defender = drawer.opponent();
        let mut state = islands();
        state.active_player = defender;
        state.priority_player = defender;
        put(&mut state, defender, "Hullbreacher", Zone::Battlefield);
        let jewel = put(&mut state, defender, "Coveted Jewel", Zone::Hand);
        let attacker = put(&mut state, drawer, "Llanowar Elves", Zone::Battlefield);
        pool(&mut state, defender, &[], 6);
        cast(&mut state, jewel, &[]);
        settled(&mut state);
        act(
            &mut state,
            Action::ActivateManaAbilityChoice(jewel, ManaColor::G),
        );
        pass_until(&mut state, |s| {
            s.active_player == drawer && s.step == Step::Main1
        });
        let jace = put(&mut state, drawer, "Jace, Wielder of Mysteries", Zone::Hand);
        pool(&mut state, drawer, &[ManaColor::U; 3], 1);
        cast(&mut state, jace, &[]);
        settled(&mut state);
        put(&mut state, drawer, "Quantum Riddler", Zone::Battlefield);
        let mill = state.players[drawer.index()]
            .library
            .iter()
            .map(|&card| ProposedEvent::zone_change(card, Zone::Graveyard))
            .collect();
        event::propose_and_commit_batch(&mut state, mill);

        pass_until(&mut state, |s| s.step == Step::DeclareAttackers);
        act(&mut state, Action::DeclareAttackers(vec![attacker]));
        pass_until(&mut state, |s| s.step == Step::DeclareBlockers);
        act(&mut state, Action::DeclareBlockers(vec![]));
        let first = settle(&mut state).expect("Jace competes on Jewel's first draw");
        assert_draw_replacement_prompt(&first, drawer, jewel, jace);
        act(&mut state, Action::FinishEffectSelection);
        let second = settle(&mut state).expect("Jace competes on Jewel's second draw");
        assert_draw_replacement_prompt(&second, drawer, jewel, jace);
        act(&mut state, Action::ChooseEffectTarget(Target::Object(jace)));
        let mut restored = restore_draw_answer(&state);
        for branch in [&mut state, &mut restored] {
            assert!(matches!(
                next(branch), Decision::GameOver { winner: Some(player) } if player == drawer
            ));
            assert_eq!(treasure_count(branch, defender), 1);
            let original = branch.objects.get(jewel);
            assert_eq!(original.controller, defender);
            assert!(original.tapped);
            assert!(serde_json::to_value(&*branch)
                .unwrap()
                .get("eternal_owned_draw_progress_v1")
                .is_none());
        }
        assert_eq!(state.state_hash(), restored.state_hash());
    }
}

#[test]
fn mishras_workshop_mana_casts_only_artifact_spells() {
    let mut state = islands();
    let workshop = put(&mut state, P0, "Mishra's Workshop", Zone::Battlefield);
    let ring = put(&mut state, P0, "Sol Ring", Zone::Hand);
    let outcome = put(&mut state, P0, "Paradoxical Outcome", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::U], 0);
    next(&mut state);
    act(&mut state, Action::ActivateManaAbility(workshop));
    assert!(state.objects.get(workshop).tapped);
    assert_eq!(state.players[0].restricted_mana_pool.0.len(), 3);
    assert_eq!(mana(&state, P0, ManaColor::C), 0);
    assert!(
        !castable(&mut state, outcome),
        "Workshop mana can't pay for a nonartifact spell"
    );
    cast(&mut state, ring, &[]);
    settled(&mut state);
    assert_eq!(state.objects.get(ring).zone, Zone::Battlefield);
}

#[test]
fn manifold_key_untaps_another_artifact_or_makes_a_creature_unblockable() {
    let mut state = islands();
    let key = put(&mut state, P0, "Manifold Key", Zone::Battlefield);
    let ring = put(&mut state, P0, "Sol Ring", Zone::Battlefield);
    state.objects.get_mut(ring).tapped = true;
    pool(&mut state, P0, &[], 1);
    assert!(activatable(&mut state, key, 0));
    act(&mut state, Action::ActivateAbility(key, 0));
    match next(&mut state) {
        Decision::ChooseTargets { legal_targets, .. } => {
            assert!(!legal_targets.contains(&Target::Object(key)), "another");
            act(&mut state, Action::ChooseTarget(Target::Object(ring)));
        }
        other => panic!("expected targets, got {other:?}"),
    }
    settled(&mut state);
    assert!(!state.objects.get(ring).tapped);
    assert!(state.objects.get(key).tapped);

    let mut state = islands();
    let key = put(&mut state, P0, "Manifold Key", Zone::Battlefield);
    let elves = put(&mut state, P0, "Llanowar Elves", Zone::Battlefield);
    pool(&mut state, P0, &[], 3);
    activate(&mut state, key, 1, &[Target::Object(elves)]);
    settled(&mut state);
    assert!(engine::has_effective_keyword(
        &state,
        elves,
        Keywords::CANT_BE_BLOCKED
    ));
}

#[test]
fn vexing_bauble_counters_spells_cast_without_mana_and_cycles() {
    let mut state = islands();
    put(&mut state, P0, "Vexing Bauble", Zone::Battlefield);
    opponents_main_phase(&mut state);
    let mox = put(&mut state, P1, "Mox Ruby", Zone::Hand);
    cast(&mut state, mox, &[]);
    settled(&mut state);
    assert_eq!(state.objects.get(mox).zone, Zone::Graveyard, "countered");
    let ring = put(&mut state, P1, "Sol Ring", Zone::Hand);
    pool(&mut state, P1, &[], 1);
    cast(&mut state, ring, &[]);
    settled(&mut state);
    assert_eq!(
        state.objects.get(ring).zone,
        Zone::Battlefield,
        "mana spent"
    );

    let mut state = islands();
    let bauble = put(&mut state, P0, "Vexing Bauble", Zone::Battlefield);
    pool(&mut state, P0, &[], 1);
    activate(&mut state, bauble, 0, &[]);
    settled(&mut state);
    assert_eq!(state.objects.get(bauble).zone, Zone::Graveyard);
    assert_eq!(state.players[0].hand.len(), 1);
}

#[test]
fn void_mirror_counters_spells_cast_without_colored_mana() {
    let mut state = islands();
    put(&mut state, P0, "Void Mirror", Zone::Battlefield);
    opponents_main_phase(&mut state);
    let ring = put(&mut state, P1, "Sol Ring", Zone::Hand);
    pool(&mut state, P1, &[], 1);
    cast(&mut state, ring, &[]);
    settled(&mut state);
    assert_eq!(state.objects.get(ring).zone, Zone::Graveyard, "colorless");
    let recall = put(&mut state, P1, "Ancestral Recall", Zone::Hand);
    pool(&mut state, P1, &[ManaColor::U], 0);
    cast(&mut state, recall, &[Target::Player(P1)]);
    settled(&mut state);
    assert_eq!(state.players[1].hand.len(), 3, "blue mana was spent");
    // Generic paid with colored mana counts as colored mana spent.
    let ring = put(&mut state, P1, "Sol Ring", Zone::Hand);
    pool(&mut state, P1, &[ManaColor::U], 0);
    cast(&mut state, ring, &[]);
    settled(&mut state);
    assert_eq!(state.objects.get(ring).zone, Zone::Battlefield);
}

#[test]
fn trinisphere_makes_cheap_spells_cost_three_while_untapped() {
    let mut state = islands();
    let sphere = put(&mut state, P0, "Trinisphere", Zone::Battlefield);
    let mox = put(&mut state, P0, "Mox Emerald", Zone::Hand);
    pool(&mut state, P0, &[], 2);
    assert!(!castable(&mut state, mox));
    pool(&mut state, P0, &[], 1);
    cast(&mut state, mox, &[]);
    settled(&mut state);
    assert_eq!(state.objects.get(mox).zone, Zone::Battlefield);
    assert_eq!(state.players[0].mana_pool, [0; 6]);

    // A colored cost keeps its color and adds generic up to three.
    state.objects.get_mut(mox).tapped = true;
    let recall = put(&mut state, P0, "Ancestral Recall", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::U], 1);
    assert!(!castable(&mut state, recall));
    pool(&mut state, P0, &[], 1);
    assert!(castable(&mut state, recall));

    // Tapped, it does nothing.
    state.objects.get_mut(sphere).tapped = true;
    let ruby = put(&mut state, P0, "Mox Ruby", Zone::Hand);
    state.players[0].mana_pool = [0; 6];
    assert!(castable(&mut state, ruby));
}

#[test]
fn mana_vault_stays_tapped_and_pays_four_to_untap_or_burns_its_controller() {
    for pay in [true, false] {
        let mut state = islands();
        let vault = put(&mut state, P0, "Mana Vault", Zone::Battlefield);
        for _ in 0..4 {
            put(&mut state, P0, "Island", Zone::Battlefield);
        }
        next(&mut state);
        act(&mut state, Action::ActivateManaAbility(vault));
        assert_eq!(mana(&state, P0, ManaColor::C), 3);
        assert!(state.objects.get(vault).tapped);
        // Through P1's turn to P0's next upkeep payment choice.
        pass_until_answered(&mut state, |state, decision| {
            let Decision::ChooseEffectBoolean { player, .. } = decision else {
                return false;
            };
            assert_eq!(*player, P0);
            assert!(state.objects.get(vault).tapped, "it did not untap");
            act(state, Action::ChooseEffectBoolean(pay));
            true
        });
        pass_until(&mut state, |state| {
            state.active_player == P0 && state.step == Step::Main1
        });
        assert_eq!(state.objects.get(vault).tapped, !pay, "pay {pay}");
        let life = if pay { 20 } else { 19 };
        assert_eq!(state.players[0].life, life, "pay {pay}");
    }
}

#[test]
fn time_vault_enters_tapped_skips_a_turn_to_untap_and_takes_an_extra_turn() {
    let mut state = islands();
    let vault = put(&mut state, P0, "Time Vault", Zone::Hand);
    pool(&mut state, P0, &[], 2);
    cast(&mut state, vault, &[]);
    settled(&mut state);
    assert!(state.objects.get(vault).tapped, "it enters tapped");
    // P1's turn is over: P0 may skip the one that would begin.
    pass_until_answered(&mut state, |state, decision| {
        let Decision::ChooseEffectOption {
            player,
            option_count,
            ..
        } = decision
        else {
            return false;
        };
        assert_eq!(*player, P0);
        assert_eq!((state.active_player, state.step), (P0, Step::Cleanup));
        assert_eq!(*option_count, 2);
        assert!(state.objects.get(vault).tapped, "untapped only by the skip");
        act(state, Action::ChooseEffectOption(0));
        true
    });
    pass_until(&mut state, |state| state.step == Step::Main1);
    assert_eq!(state.active_player, P1, "P0's turn was skipped");
    assert!(!state.objects.get(vault).tapped, "the skip untapped it");
    // At instant speed during P1's turn: P0 takes an extra turn after it.
    state.priority_player = P0;
    activate(&mut state, vault, 0, &[]);
    settled(&mut state);
    assert!(state.extra_turn_v1.is_some());
}

// ---- Batch two: creatures and static abilities ------------------------------

#[test]
fn archon_of_emeria_limits_spells_and_taps_opponents_nonbasic_lands() {
    let mut state = islands();
    put(&mut state, P0, "Archon of Emeria", Zone::Battlefield);
    let first = put(&mut state, P0, "Mox Jet", Zone::Hand);
    let second = put(&mut state, P0, "Mox Ruby", Zone::Hand);
    cast(&mut state, first, &[]);
    settled(&mut state);
    assert!(!castable(&mut state, second), "one spell each turn");

    let mut state = islands();
    put(&mut state, P0, "Archon of Emeria", Zone::Battlefield);
    let own = put(&mut state, P0, "Strip Mine", Zone::Hand);
    next(&mut state);
    act(&mut state, Action::PlayLand(own));
    assert!(!state.objects.get(own).tapped, "only opponents' lands");
    opponents_main_phase(&mut state);
    let mine = put(&mut state, P1, "Strip Mine", Zone::Hand);
    next(&mut state);
    act(&mut state, Action::PlayLand(mine));
    assert!(state.objects.get(mine).tapped, "nonbasic enters tapped");

    let mut state = islands();
    put(&mut state, P0, "Archon of Emeria", Zone::Battlefield);
    opponents_main_phase(&mut state);
    let island = put(&mut state, P1, "Snow-Covered Island", Zone::Hand);
    next(&mut state);
    act(&mut state, Action::PlayLand(island));
    assert!(
        !state.objects.get(island).tapped,
        "basic lands are unaffected"
    );
}

#[test]
fn archon_of_emeria_reads_the_controller_a_land_enters_under() {
    // The Archon's own nonbasic land card, put onto the battlefield under
    // the opponent's control, is a land that opponent controls as it
    // enters: tapped. The opponent's card put onto the battlefield under
    // the Archon's controller enters untapped.
    let mut state = islands();
    put(&mut state, P1, "Archon of Emeria", Zone::Battlefield);
    let stolen = put(&mut state, P1, "Strip Mine", Zone::Graveyard);
    mtg_kernel::event::propose_and_commit(
        &mut state,
        mtg_kernel::event::ProposedEvent::zone_change_to_battlefield_under_controller(stolen, P0),
    );
    assert_eq!(state.objects.get(stolen).zone, Zone::Battlefield);
    assert_eq!(state.objects.get(stolen).controller, P0);
    assert!(state.objects.get(stolen).tapped, "it entered under P0");
    let taken = put(&mut state, P0, "Strip Mine", Zone::Graveyard);
    mtg_kernel::event::propose_and_commit(
        &mut state,
        mtg_kernel::event::ProposedEvent::zone_change_to_battlefield_under_controller(taken, P1),
    );
    assert_eq!(state.objects.get(taken).controller, P1);
    assert!(!state.objects.get(taken).tapped, "it entered under P1");
}

#[test]
fn clarion_conqueror_stops_artifact_creature_and_planeswalker_abilities() {
    let mut state = islands();
    put(&mut state, P1, "Clarion Conqueror", Zone::Battlefield);
    let ring = put(&mut state, P0, "Sol Ring", Zone::Battlefield);
    let key = put(&mut state, P0, "Manifold Key", Zone::Battlefield);
    let mine = put(&mut state, P0, "Strip Mine", Zone::Battlefield);
    let land = put(&mut state, P1, "Island", Zone::Battlefield);
    pool(&mut state, P0, &[], 3);
    next(&mut state);
    assert!(engine::step(&mut state, Action::ActivateManaAbility(ring)).is_err());
    assert!(!activatable(&mut state, key, 0));
    assert!(!activatable(&mut state, key, 1));
    activate(&mut state, mine, 0, &[Target::Object(land)]);
    settled(&mut state);
    assert_eq!(
        state.objects.get(land).zone,
        Zone::Graveyard,
        "lands still work"
    );
}

#[test]
fn white_plume_adventurer_untaps_a_creature_each_opponent_upkeep() {
    let mut state = islands();
    let plume = put(&mut state, P0, "White Plume Adventurer", Zone::Battlefield);
    let elves = put(&mut state, P0, "Llanowar Elves", Zone::Battlefield);
    state.objects.get_mut(plume).tapped = true;
    state.objects.get_mut(elves).tapped = true;
    pass_until_answered(&mut state, |state, decision| {
        let Decision::ChooseEffectTargets {
            player,
            legal_targets,
            ..
        } = decision
        else {
            return false;
        };
        assert_eq!(*player, P0);
        assert_eq!(state.active_player, P1);
        assert!(legal_targets.contains(&Target::Object(elves)));
        act(state, Action::ChooseEffectTarget(Target::Object(elves)));
        true
    });
    settled(&mut state);
    assert!(!state.objects.get(elves).tapped);
    assert!(state.objects.get(plume).tapped);

    // Having completed a dungeon, all of them untap.
    let mut state = islands();
    let plume = put(&mut state, P0, "White Plume Adventurer", Zone::Battlefield);
    let elves = put(&mut state, P0, "Llanowar Elves", Zone::Battlefield);
    state.objects.get_mut(plume).tapped = true;
    state.objects.get_mut(elves).tapped = true;
    state.players[0].dungeon.completed_dungeons = vec![1];
    pass_until(&mut state, |state| {
        state.active_player == P1 && state.step == Step::Main1
    });
    assert!(!state.objects.get(elves).tapped);
    assert!(!state.objects.get(plume).tapped);
}

#[test]
fn white_plume_adventurer_and_seasoned_dungeoneer_take_the_initiative() {
    for name in ["White Plume Adventurer", "Seasoned Dungeoneer"] {
        let mut state = islands();
        let creature = put(&mut state, P0, name, Zone::Hand);
        pool(&mut state, P0, &[ManaColor::W], 3);
        cast(&mut state, creature, &[]);
        settle_declining_selections(&mut state);
        assert_eq!(state.initiative, Some(P0), "{name}");
        assert!(plays(&state, P0, name), "{name}");
    }
}

#[test]
fn seasoned_dungeoneer_protects_an_attacking_warrior_from_creatures_and_explores() {
    let mut state = islands();
    let top = state.players[0].library[0];
    let dungeoneer = put(&mut state, P0, "Seasoned Dungeoneer", Zone::Battlefield);
    let blocker = put(&mut state, P1, "Llanowar Elves", Zone::Battlefield);
    let mut blockable = None;
    for _ in 0..60 {
        match next(&mut state) {
            Decision::DeclareAttackers { .. } => {
                act(&mut state, Action::DeclareAttackers(vec![dungeoneer]))
            }
            Decision::ChooseTargets { legal_targets, .. } => {
                assert_eq!(legal_targets, vec![Target::Object(dungeoneer)]);
                act(&mut state, Action::ChooseTarget(legal_targets[0]));
            }
            Decision::DeclareBlockers { legal_blockers, .. } => {
                blockable = Some(
                    legal_blockers
                        .iter()
                        .any(|(_, blockers)| blockers.contains(&blocker)),
                );
                act(&mut state, Action::DeclareBlockers(vec![]));
                break;
            }
            Decision::CastSpellOrPass { .. } => act(&mut state, Action::Pass),
            Decision::OrderTriggers { pending, .. } => act(
                &mut state,
                Action::OrderTriggers((0..pending.len()).collect()),
            ),
            Decision::ChooseEffectBoolean { .. } => {
                act(&mut state, Action::ChooseEffectBoolean(false))
            }
            Decision::ChooseEffectOption { .. } => act(&mut state, Action::ChooseEffectOption(0)),
            other => panic!("unexpected decision: {other:?}"),
        }
    }
    assert_eq!(blockable, Some(false), "protection from creatures");
    assert_eq!(state.objects.get(top).zone, Zone::Hand, "the land explored");
}

#[test]
fn seasoned_dungeoneers_protection_ends_with_its_controllers_turn() {
    let mut state = islands();
    let dungeoneer = put(&mut state, P0, "Seasoned Dungeoneer", Zone::Battlefield);
    let round = state.turn;
    // P0 attacks with the Dungeoneer, which gains protection from creatures
    // until end of turn; then the game plays on to P1's turn of the round.
    for _ in 0..400 {
        let decision = next(&mut state);
        if state.active_player == P1 && state.step == Step::Main1 {
            break;
        }
        let action = match decision {
            Decision::DeclareAttackers { player: P0, .. } => {
                Action::DeclareAttackers(vec![dungeoneer])
            }
            Decision::DeclareAttackers { .. } => Action::DeclareAttackers(vec![]),
            Decision::ChooseTargets { legal_targets, .. } => {
                assert_eq!(legal_targets, vec![Target::Object(dungeoneer)]);
                Action::ChooseTarget(legal_targets[0])
            }
            Decision::DeclareBlockers { .. } => Action::DeclareBlockers(vec![]),
            Decision::CastSpellOrPass { .. } => Action::Pass,
            Decision::OrderTriggers { pending, .. } => {
                Action::OrderTriggers((0..pending.len()).collect())
            }
            Decision::ChooseEffectBoolean { .. } => Action::ChooseEffectBoolean(false),
            Decision::ChooseEffectOption { .. } => Action::ChooseEffectOption(0),
            Decision::Discard { count, choices, .. } => {
                Action::Discard(choices.into_iter().take(count as usize).collect())
            }
            other => panic!("unexpected decision: {other:?}"),
        };
        act(&mut state, action);
    }
    assert_eq!(state.turn, round, "the same round");
    assert_eq!(state.players[1].life, 17, "P0's attack connected");

    // In P1's turn a creature's ability may target the Dungeoneer again.
    let bowmasters = put(&mut state, P1, "Orcish Bowmasters", Zone::Hand);
    pool(&mut state, P1, &[ManaColor::B], 1);
    cast(&mut state, bowmasters, &[]);
    match settle(&mut state) {
        Some(Decision::ChooseTargets { legal_targets, .. }) => assert!(
            legal_targets.contains(&Target::Object(dungeoneer)),
            "{legal_targets:?}"
        ),
        other => panic!("expected the Bowmasters target, got {other:?}"),
    }
}

#[test]
fn seasoned_dungeoneers_protection_ends_before_cleanup_priority() {
    let mut state = islands();
    let dungeoneer = put(&mut state, P0, "Seasoned Dungeoneer", Zone::Battlefield);
    let chaplain = put(&mut state, P0, "Beloved Chaplain", Zone::Battlefield);
    let bowmasters = put(&mut state, P1, "Orcish Bowmasters", Zone::Hand);
    let inti = put(&mut state, P0, "Inti, Seneschal of the Sun", Zone::Hand);
    let discard = put(&mut state, P0, "Island", Zone::Hand);
    for _ in 0..6 {
        put(&mut state, P0, "Island", Zone::Hand);
    }

    // Attack before casting Inti. Exploring the top Island adds a card.
    pass_until_answered(&mut state, |_, d| {
        matches!(d, Decision::DeclareAttackers { .. })
    });
    act(&mut state, Action::DeclareAttackers(vec![dungeoneer]));
    pass_until_answered(&mut state, |_, d| {
        matches!(d, Decision::ChooseTargets { .. })
    });
    choose_target(&mut state, Target::Object(dungeoneer));
    pass_until(&mut state, |s| s.step == Step::Main2);
    assert_eq!(state.players[1].life, 17);
    pool(&mut state, P0, &[ManaColor::R], 1);
    cast(&mut state, inti, &[]);
    settled(&mut state);
    assert_eq!(state.players[0].hand.len(), 8);

    let check_bowmasters = |s: &GameState, protected: bool| {
        let mut probe = s.clone();
        act(&mut probe, Action::Pass);
        pool(&mut probe, P1, &[ManaColor::B], 1);
        cast(&mut probe, bowmasters, &[]);
        let Some(Decision::ChooseTargets { legal_targets, .. }) = settle(&mut probe) else {
            panic!("expected a Bowmasters target");
        };
        assert!(legal_targets.contains(&Target::Object(inti)));
        assert!(!legal_targets.contains(&Target::Object(chaplain)));
        assert_eq!(
            legal_targets.contains(&Target::Object(dungeoneer)),
            !protected
        );
    };
    check_bowmasters(&state, true);
    pass_until(&mut state, |s| {
        s.engine.pending_discard.is_some() || s.active_player == P1
    });
    assert!(matches!(
        next(&mut state),
        Decision::Discard { player: P0, count: 1, choices } if choices.contains(&discard)
    ));
    assert_eq!(state.step, Step::Cleanup);
    assert_eq!(
        state
            .eternal_v1
            .as_ref()
            .unwrap()
            .vintage
            .protected_from_creatures
            .len(),
        1
    );
    act(&mut state, Action::Discard(vec![discard]));
    priority(&mut state);
    assert_eq!((state.step, state.active_player), (Step::Cleanup, P0));
    assert_eq!(state.stack.len(), 1);
    assert_eq!(state.stack[0].source, inti);
    check_bowmasters(&state, false);
}

// ---- Batch three: planeswalkers -------------------------------------------

fn loyalty(state: &GameState, planeswalker: ObjectId) -> Option<u32> {
    mtg_kernel::planeswalker_v1::loyalty(state, planeswalker)
}

#[test]
fn karn_shuts_off_opponents_artifacts_and_animates_or_wishes() {
    let mut state = islands();
    let karn = put(&mut state, P0, "Karn, the Great Creator", Zone::Hand);
    let own_ring = put(&mut state, P0, "Sol Ring", Zone::Battlefield);
    let their_ring = put(&mut state, P1, "Sol Ring", Zone::Battlefield);
    let their_island = put(&mut state, P1, "Island", Zone::Battlefield);
    pool(&mut state, P0, &[], 4);
    cast(&mut state, karn, &[]);
    settled(&mut state);
    assert_eq!(loyalty(&state, karn), Some(5));
    // Static: P1's artifacts' abilities can't be activated; P0's can.
    opponents_main_phase(&mut state);
    next(&mut state);
    assert!(engine::step(&mut state, Action::ActivateManaAbility(their_ring)).is_err());
    act(&mut state, Action::ActivateManaAbility(their_island));
    state.active_player = P0;
    state.priority_player = P0;
    next(&mut state);
    act(&mut state, Action::ActivateManaAbility(own_ring));
    assert_eq!(mana(&state, P0, ManaColor::C), 2);

    // +1: a noncreature artifact becomes a creature with power and
    // toughness equal to its mana value, until Karn's controller's next turn.
    let mut state = islands();
    let karn = put(&mut state, P0, "Karn, the Great Creator", Zone::Hand);
    let ring = put(&mut state, P0, "Sol Ring", Zone::Battlefield);
    pool(&mut state, P0, &[], 4);
    cast(&mut state, karn, &[]);
    settled(&mut state);
    activate(&mut state, karn, 0, &[Target::Object(ring)]);
    settled(&mut state);
    assert_eq!(loyalty(&state, karn), Some(6));
    assert!(engine::object_has_type(&state, ring, CardType::Creature));
    assert!(engine::object_has_type(&state, ring, CardType::Artifact));
    assert_eq!(
        (
            engine::effective_power(&state, ring),
            engine::effective_toughness(&state, ring)
        ),
        (1, 1)
    );
    pass_until(&mut state, |state| {
        state.active_player == P1 && state.step == Step::Main1
    });
    assert!(engine::object_has_type(&state, ring, CardType::Creature));
    pass_until(&mut state, |state| {
        state.active_player == P0 && state.step == Step::Main1
    });
    assert!(!engine::object_has_type(&state, ring, CardType::Creature));

    // -2: a face-up artifact card P0 owns in exile goes to P0's hand.
    let mut state = islands();
    let karn = put(&mut state, P0, "Karn, the Great Creator", Zone::Hand);
    let exiled = put(&mut state, P0, "Mana Vault", Zone::Exile);
    let theirs = put(&mut state, P1, "Sol Ring", Zone::Exile);
    pool(&mut state, P0, &[], 4);
    cast(&mut state, karn, &[]);
    settled(&mut state);
    activate(&mut state, karn, 1, &[]);
    match settle(&mut state) {
        Some(Decision::ChooseEffectTargets { legal_targets, .. }) => {
            assert_eq!(legal_targets, vec![Target::Object(exiled)]);
            act(
                &mut state,
                Action::ChooseEffectTarget(Target::Object(exiled)),
            );
        }
        other => panic!("expected the exile choice, got {other:?}"),
    }
    settle_declining_selections(&mut state);
    assert_eq!(state.objects.get(exiled).zone, Zone::Hand);
    assert_eq!(state.objects.get(theirs).zone, Zone::Exile);
    assert_eq!(loyalty(&state, karn), Some(3));
}

#[test]
fn tezzeret_grows_with_artifacts_untaps_tutors_and_makes_an_emblem() {
    let mut state = islands();
    let tezzeret = put(&mut state, P0, "Tezzeret, Cruel Captain", Zone::Hand);
    pool(&mut state, P0, &[], 3);
    cast(&mut state, tezzeret, &[]);
    settled(&mut state);
    assert_eq!(loyalty(&state, tezzeret), Some(4));
    let moxen =
        ["Mox Pearl", "Mox Jet", "Mox Ruby"].map(|name| put(&mut state, P0, name, Zone::Hand));
    for mox in moxen {
        cast(&mut state, mox, &[]);
        settled(&mut state);
    }
    assert_eq!(loyalty(&state, tezzeret), Some(7), "one per artifact");

    // 0: untap an artifact creature and grow it.
    let strix = put(&mut state, P0, "Baleful Strix", Zone::Battlefield);
    state.objects.get_mut(strix).tapped = true;
    activate(&mut state, tezzeret, 0, &[Target::Object(strix)]);
    settled(&mut state);
    assert!(!state.objects.get(strix).tapped);
    assert_eq!(state.objects.get(strix).counters.plus1_plus1, 1);
    assert_eq!(loyalty(&state, tezzeret), Some(7));

    // -3 next turn: an artifact with mana value 1 or less, revealed.
    let mut state = game(&["Island", "Coveted Jewel", "Sol Ring", "Island"]);
    let library = state.players[0].library.clone();
    let tezzeret = put(&mut state, P0, "Tezzeret, Cruel Captain", Zone::Hand);
    pool(&mut state, P0, &[], 3);
    cast(&mut state, tezzeret, &[]);
    settled(&mut state);
    activate(&mut state, tezzeret, 1, &[]);
    match settle(&mut state) {
        Some(Decision::ChooseEffectTargets { legal_targets, .. }) => {
            assert_eq!(legal_targets, vec![Target::Object(library[2])]);
            act(
                &mut state,
                Action::ChooseEffectTarget(Target::Object(library[2])),
            );
        }
        other => panic!("expected the search, got {other:?}"),
    }
    settle_declining_selections(&mut state);
    assert_eq!(state.objects.get(library[2]).zone, Zone::Hand);
    assert_eq!(loyalty(&state, tezzeret), Some(1));

    // -7: the emblem puts three counters on an artifact at combat.
    let mut state = islands();
    let tezzeret = put(&mut state, P0, "Tezzeret, Cruel Captain", Zone::Hand);
    pool(&mut state, P0, &[], 3);
    cast(&mut state, tezzeret, &[]);
    settled(&mut state);
    let moxen =
        ["Mox Pearl", "Mox Jet", "Mox Ruby"].map(|name| put(&mut state, P0, name, Zone::Hand));
    for mox in moxen {
        cast(&mut state, mox, &[]);
        settled(&mut state);
    }
    activate(&mut state, tezzeret, 2, &[]);
    settled(&mut state);
    let target = moxen[0];
    pass_until_answered(&mut state, |state, decision| {
        let Decision::ChooseTargets { legal_targets, .. } = decision else {
            return false;
        };
        assert_eq!(state.step, Step::BeginCombat);
        assert!(legal_targets.contains(&Target::Object(target)));
        act(state, Action::ChooseTarget(Target::Object(target)));
        true
    });
    settled(&mut state);
    assert_eq!(state.objects.get(target).counters.plus1_plus1, 3);
    assert!(engine::object_has_type(&state, target, CardType::Creature));
    assert!(engine::has_effective_subtype(
        &state,
        target,
        Subtype::Robot
    ));
    assert_eq!(
        (
            engine::effective_power(&state, target),
            engine::effective_toughness(&state, target)
        ),
        (3, 3)
    );
}

// ---- Batch three: Urza's Saga, Metamorph, Witch Enchanter -----------------

#[test]
fn urzas_saga_gains_its_abilities_by_chapter_and_fetches_a_cheap_artifact() {
    // P0 draws the first two cards on turns two and three.
    let mut state = game(&[
        "Island",
        "Island",
        "Island",
        "Coveted Jewel",
        "Sol Ring",
        "Mox Jet",
        "Island",
        "Island",
    ]);
    let library = state.players[0].library.clone();
    let saga = put(&mut state, P0, "Urza's Saga", Zone::Hand);
    next(&mut state);
    act(&mut state, Action::PlayLand(saga));
    settled(&mut state);
    assert_eq!(state.objects.get(saga).counters.lore, 1);
    act(&mut state, Action::ActivateManaAbility(saga));
    assert_eq!(mana(&state, P0, ManaColor::C), 1, "chapter I");
    assert!(!activatable(&mut state, saga, 0), "chapter II not yet");

    // Chapter II on P0's next turn.
    pass_until(&mut state, |state| {
        state.active_player == P0 && state.step == Step::Main1 && state.turn == 2
    });
    settled(&mut state);
    assert_eq!(state.objects.get(saga).counters.lore, 2);
    pool(&mut state, P0, &[], 2);
    activate(&mut state, saga, 0, &[]);
    settled(&mut state);
    let constructs = state.players[0]
        .battlefield
        .iter()
        .copied()
        .filter(|&id| {
            CARD_DEFS[state.objects.get(id).card_def as usize].name == "Karn Construct Token"
        })
        .collect::<Vec<_>>();
    assert_eq!(constructs.len(), 1);
    assert_eq!(engine::effective_power(&state, constructs[0]), 1);

    // Chapter III: an artifact with mana cost {0} or {1}, then the Saga is
    // sacrificed.
    pass_until(&mut state, |state| {
        state.active_player == P0 && state.step == Step::Main1 && state.turn == 3
    });
    match settle(&mut state) {
        Some(Decision::ChooseEffectTargets { legal_targets, .. }) => {
            assert!(
                legal_targets.contains(&Target::Object(library[4])),
                "Sol Ring"
            );
            assert!(
                legal_targets.contains(&Target::Object(library[5])),
                "Mox Jet"
            );
            assert!(
                !legal_targets.contains(&Target::Object(library[3])),
                "Jewel"
            );
            act(
                &mut state,
                Action::ChooseEffectTarget(Target::Object(library[4])),
            );
        }
        other => panic!("expected the search, got {other:?}"),
    }
    settle_declining_selections(&mut state);
    assert_eq!(state.objects.get(library[4]).zone, Zone::Battlefield);
    assert_eq!(state.objects.get(saga).zone, Zone::Graveyard);
}

/// Under Blood Moon an Urza's Saga is a Mountain that lost its abilities, its
/// chapter abilities among them (305.7). 715.3c gives a lore counter only to
/// a Saga with one or more chapter abilities, and 715.4 and 704.5s sacrifice
/// only such a Saga (the 2025 rule that Summon: Bahamut's rulings describe):
/// a Saga at lore 1 stays at 1 through its controller's next precombat main
/// phase, and a Saga already at lore 3 is not sacrificed. Once Blood Moon is
/// gone both have their chapter abilities again: the one at lore 3, with no
/// chapter ability on the stack, is sacrificed by the next state-based check;
/// the other gets its counter at the next precombat main phase and chapter II
/// gives it its ability.
#[test]
fn urzas_saga_under_blood_moon_gets_no_lore_counter_and_is_not_sacrificed_both_seats() {
    for actor in [P0, P1] {
        let opponent = if actor == P0 { P1 } else { P0 };
        let mut state = islands();
        state.active_player = actor;
        state.priority_player = actor;
        let saga = put(&mut state, actor, "Urza's Saga", Zone::Battlefield);
        state.objects.get_mut(saga).counters.lore = 1;
        let moon = put(&mut state, actor, "Blood Moon", Zone::Hand);
        pool(&mut state, actor, &[ManaColor::R], 2);
        cast(&mut state, moon, &[]);
        settled(&mut state);
        assert_eq!(state.objects.get(moon).zone, Zone::Battlefield);
        let finished = put(&mut state, actor, "Urza's Saga", Zone::Battlefield);
        state.objects.get_mut(finished).counters.lore = 3;
        assert!(engine::has_effective_subtype(
            &state,
            saga,
            Subtype::Mountain
        ));

        pass_until(&mut state, |state| {
            state.active_player == opponent && state.step == Step::Main1
        });
        pass_until(&mut state, |state| {
            state.active_player == actor && state.step == Step::Main1 && state.stack.is_empty()
        });
        assert_eq!(
            state.objects.get(saga).counters.lore,
            1,
            "no counter (715.3c)"
        );
        assert_eq!(state.objects.get(saga).zone, Zone::Battlefield);
        assert_eq!(
            state.objects.get(finished).zone,
            Zone::Battlefield,
            "not sacrificed (715.4)"
        );

        // Blood Moon leaves: the finished Saga is sacrificed at once, the
        // other resumes at its next precombat main phase.
        event::propose_and_commit(
            &mut state,
            ProposedEvent::zone_change(moon, Zone::Graveyard),
        );
        next(&mut state);
        assert_eq!(state.objects.get(finished).zone, Zone::Graveyard);
        assert_eq!(state.objects.get(saga).zone, Zone::Battlefield);
        assert_eq!(state.objects.get(saga).counters.lore, 1, "not on leaving");
        pass_until(&mut state, |state| {
            state.active_player == opponent && state.step == Step::Main1
        });
        pass_until(&mut state, |state| {
            state.active_player == actor && state.step == Step::Main1 && state.stack.is_empty()
        });
        assert_eq!(state.objects.get(saga).counters.lore, 2);
        pool(&mut state, actor, &[], 2);
        assert!(activatable(&mut state, saga, 0), "chapter II resolved");
    }
}

fn opponent_of(player: PlayerId) -> PlayerId {
    if player == P0 {
        P1
    } else {
        P0
    }
}

/// An Urza's Saga that `actor` played on this turn, at `actor`'s next
/// precombat main phase once its chapter II ability resolved.
fn saga_after_chapter_two(state: &mut GameState, actor: PlayerId) -> ObjectId {
    let opponent = opponent_of(actor);
    state.active_player = actor;
    state.priority_player = actor;
    let saga = put(state, actor, "Urza's Saga", Zone::Hand);
    next(state);
    act(state, Action::PlayLand(saga));
    settled(state);
    assert_eq!(state.objects.get(saga).counters.lore, 1);
    pass_until(state, |state| {
        state.active_player == opponent && state.step == Step::Main1
    });
    pass_until(state, |state| {
        state.active_player == actor && state.step == Step::Main1 && state.stack.is_empty()
    });
    assert_eq!(state.objects.get(saga).counters.lore, 2);
    saga
}

fn constructs(state: &GameState, player: PlayerId) -> usize {
    state.players[player.index()]
        .battlefield
        .iter()
        .filter(|&&id| {
            CARD_DEFS[state.objects.get(id).card_def as usize].name == "Karn Construct Token"
        })
        .count()
}

/// Whether tapping `source` for `color` adds one `color`, tried on a copy. A
/// source with a single mana choice takes the plain activation.
fn taps_for(state: &GameState, source: ObjectId, color: ManaColor) -> bool {
    let player = state.priority_player;
    let before = mana(state, player, color);
    [
        Action::ActivateManaAbilityChoice(source, color),
        Action::ActivateManaAbility(source),
    ]
    .into_iter()
    .any(|action| {
        let mut tapped = state.clone();
        engine::step(&mut tapped, action).is_ok() && mana(&tapped, player, color) == before + 1
    })
}

/// Urza's Saga "gains an ability from its first and second chapters. It
/// keeps those abilities for as long as it's on the battlefield" (its
/// rulings). A land-type setter removes only the abilities from its rules
/// text and not those other effects granted it (305.7). Under Blood Moon or
/// Harbinger of the Seas a Saga whose chapters I and II resolved taps for the
/// setter's color or for {C}, and "{2}, {T}" creates a Construct. Without
/// chapter abilities it gets no lore counter and is not sacrificed (715.3c,
/// 715.4).
#[test]
fn urzas_saga_keeps_its_chapter_grants_under_a_land_type_setter_both_seats() {
    for (setter, color, land_type) in [
        ("Blood Moon", ManaColor::R, Subtype::Mountain),
        ("Harbinger of the Seas", ManaColor::U, Subtype::Island),
    ] {
        for actor in [P0, P1] {
            let opponent = opponent_of(actor);
            let mut state = islands();
            let saga = saga_after_chapter_two(&mut state, actor);
            let moon = put(&mut state, actor, setter, Zone::Hand);
            // {2}{R} or {1}{U}{U}.
            pool(&mut state, actor, &[color, color], 1);
            cast(&mut state, moon, &[]);
            settled(&mut state);
            assert_eq!(state.objects.get(moon).zone, Zone::Battlefield, "{setter}");
            assert!(engine::has_effective_subtype(&state, saga, land_type));

            assert!(
                taps_for(&state, saga, color),
                "{setter}: the setter's ability"
            );
            assert!(taps_for(&state, saga, ManaColor::C), "{setter}: chapter I");
            assert!(!taps_for(&state, saga, ManaColor::G), "{setter}");
            pool(&mut state, actor, &[], 2);
            activate(&mut state, saga, 0, &[]);
            settled(&mut state);
            assert_eq!(constructs(&state, actor), 1, "{setter}: chapter II");

            pass_until(&mut state, |state| {
                state.active_player == opponent && state.step == Step::Main1
            });
            pass_until(&mut state, |state| {
                state.active_player == actor && state.step == Step::Main1 && state.stack.is_empty()
            });
            assert_eq!(state.objects.get(saga).zone, Zone::Battlefield, "{setter}");
            assert_eq!(state.objects.get(saga).counters.lore, 2, "{setter}");
            assert!(taps_for(&state, saga, ManaColor::C), "{setter}: still");
        }
    }
}

/// The Alpine Moon option that names `land`.
fn alpine_option(land: &str) -> u16 {
    use mtg_kernel::eternal_sideboard_s1g_v1::{alpine_name_options, alpine_option_name};
    (0..alpine_name_options().len())
        .map(|option| u16::try_from(option).unwrap())
        .find(|&option| alpine_option_name(option) == Some(land))
        .unwrap_or_else(|| panic!("{land} is not a nonbasic land name"))
}

/// Puts an Alpine Moon from `player`'s hand onto the battlefield, naming
/// Urza's Saga, and settles the stack.
fn alpine_moon_naming_urzas_saga(state: &mut GameState, player: PlayerId) -> ObjectId {
    let moon = put(state, player, "Alpine Moon", Zone::Hand);
    event_move(state, moon, Zone::Battlefield);
    match settle(state) {
        Some(Decision::ChooseEffectOption {
            player: chooser,
            source,
            ..
        }) => {
            assert_eq!((chooser, source), (player, moon));
            act(
                state,
                Action::ChooseEffectOption(alpine_option("Urza's Saga")),
            );
        }
        other => panic!("expected the name choice, got {other:?}"),
    }
    settled(state);
    moon
}

/// Alpine Moon's named lands "lose all land types and abilities", which also
/// removes abilities other effects granted them with an earlier timestamp
/// (613.7). An Alpine Moon that entered while chapter I's ability was on the
/// stack is earlier than its grant, so the Saga keeps "{T}: Add {C}." beside
/// the Moon's "{T}: Add one mana of any color.". One that entered after
/// chapter II resolved removes both grants.
#[test]
fn urzas_saga_chapter_grants_and_alpine_moon_apply_in_timestamp_order_both_seats() {
    for actor in [P0, P1] {
        let opponent = opponent_of(actor);

        // Alpine Moon before chapter I resolved.
        let mut state = islands();
        state.active_player = actor;
        state.priority_player = actor;
        let saga = put(&mut state, actor, "Urza's Saga", Zone::Hand);
        next(&mut state);
        act(&mut state, Action::PlayLand(saga));
        match next(&mut state) {
            Decision::CastSpellOrPass { .. } => {}
            other => panic!("expected priority, got {other:?}"),
        }
        assert_eq!(state.stack.len(), 1, "chapter I");
        alpine_moon_naming_urzas_saga(&mut state, opponent);
        assert!(state.stack.is_empty());
        assert_eq!(state.objects.get(saga).zone, Zone::Battlefield);
        assert!(taps_for(&state, saga, ManaColor::G), "the Moon's ability");
        assert!(
            taps_for(&state, saga, ManaColor::C),
            "chapter I's later grant"
        );

        // Alpine Moon after chapter II resolved.
        let mut state = islands();
        let saga = saga_after_chapter_two(&mut state, actor);
        alpine_moon_naming_urzas_saga(&mut state, opponent);
        assert!(taps_for(&state, saga, ManaColor::G), "the Moon's ability");
        assert!(
            !taps_for(&state, saga, ManaColor::C),
            "chapter I's earlier grant"
        );
        pool(&mut state, actor, &[], 2);
        assert!(
            !activatable(&mut state, saga, 0),
            "chapter II's earlier grant"
        );
        assert_eq!(state.objects.get(saga).counters.lore, 2);
    }
}

#[test]
fn phyrexian_metamorph_enters_as_an_artifact_copy_and_leaves_as_itself() {
    let mut state = islands();
    let jewel = put(&mut state, P1, "Coveted Jewel", Zone::Battlefield);
    let metamorph = put(&mut state, P0, "Phyrexian Metamorph", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::U], 3);
    cast(&mut state, metamorph, &[]);
    match settle(&mut state) {
        Some(Decision::ChooseEffectTargets { legal_targets, .. }) => {
            assert!(legal_targets.contains(&Target::Object(jewel)));
            act(
                &mut state,
                Action::ChooseEffectTarget(Target::Object(jewel)),
            );
        }
        other => panic!("expected the copy choice, got {other:?}"),
    }
    settle_declining_selections(&mut state);
    assert_eq!(state.objects.get(metamorph).zone, Zone::Battlefield);
    assert_eq!(engine::effective_name(&state, metamorph), "Coveted Jewel");
    assert!(engine::object_has_type(
        &state,
        metamorph,
        CardType::Artifact
    ));
    assert_eq!(state.players[0].hand.len(), 3, "the copy's ETB draws three");
    act(
        &mut state,
        Action::ActivateManaAbilityChoice(metamorph, ManaColor::U),
    );
    assert_eq!(mana(&state, P0, ManaColor::U), 3);
    // Leaving the battlefield, it is Phyrexian Metamorph again.
    event_move(&mut state, metamorph, Zone::Graveyard);
    assert_eq!(state.objects.get(metamorph).zone, Zone::Graveyard);
    assert_eq!(
        CARD_DEFS[state.objects.get(metamorph).card_def as usize].name,
        "Phyrexian Metamorph"
    );

    // A creature copy is also an artifact.
    let mut state = islands();
    let archon = put(&mut state, P1, "Archon of Emeria", Zone::Battlefield);
    let metamorph = put(&mut state, P0, "Phyrexian Metamorph", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::U], 3);
    cast(&mut state, metamorph, &[]);
    match settle(&mut state) {
        Some(Decision::ChooseEffectTargets { .. }) => {
            act(
                &mut state,
                Action::ChooseEffectTarget(Target::Object(archon)),
            );
        }
        other => panic!("expected the copy choice, got {other:?}"),
    }
    settle_declining_selections(&mut state);
    assert!(engine::object_has_type(
        &state,
        metamorph,
        CardType::Creature
    ));
    assert!(engine::object_has_type(
        &state,
        metamorph,
        CardType::Artifact
    ));
    assert_eq!(
        (
            engine::effective_power(&state, metamorph),
            engine::effective_toughness(&state, metamorph)
        ),
        (2, 3)
    );

    // Copying nothing, it is a 0/0 and dies.
    let mut state = islands();
    let metamorph = put(&mut state, P0, "Phyrexian Metamorph", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::U], 3);
    cast(&mut state, metamorph, &[]);
    settle_declining_selections(&mut state);
    assert_eq!(state.objects.get(metamorph).zone, Zone::Graveyard);
}

#[test]
fn metamorph_copying_lembas_shuffles_its_owners_library_after_the_copy_ends() {
    let mut state = islands();
    let lembas = put(&mut state, P1, "Lembas", Zone::Battlefield);
    let metamorph = put(&mut state, P0, "Phyrexian Metamorph", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::U], 3);
    cast(&mut state, metamorph, &[]);
    assert!(
        matches!(settle(&mut state), Some(Decision::ChooseEffectTargets {
        legal_targets, ..
    }) if legal_targets.contains(&Target::Object(lembas)))
    );
    act(
        &mut state,
        Action::ChooseEffectTarget(Target::Object(lembas)),
    );
    settle_declining_selections(&mut state);
    assert_eq!(engine::effective_name(&state, metamorph), "Lembas");

    pool(&mut state, P0, &[], 2);
    act(&mut state, Action::ActivateAbility(metamorph, 0));
    assert!(matches!(next(&mut state), Decision::CastSpellOrPass { .. }));
    assert_eq!(state.objects.get(metamorph).zone, Zone::Graveyard);
    assert_eq!(
        CARD_DEFS[state.objects.get(metamorph).card_def as usize].name,
        "Phyrexian Metamorph"
    );
    let trigger = state.stack.last().unwrap();
    assert_eq!(trigger.source, metamorph);
    assert!(matches!(
        trigger.inline_effect,
        Some(mtg_kernel::effect::EffectOp::ShuffleTriggerSourceIntoOwnersLibrary)
    ));
    assert_eq!(
        trigger.v4.ability_source_contract.unwrap().card_def,
        state.objects.get(lembas).card_def
    );

    for exiled in [false, true] {
        let mut branch = state.clone();
        if exiled {
            event_move(&mut branch, metamorph, Zone::Exile);
        }
        let initial_size = branch.players[P0.index()].library.len();
        branch.reveal_library_top(P1, P0, 1);
        assert_eq!(branch.known_library_cards(P1, P0).len(), 1);
        settled(&mut branch);
        assert!(branch.known_library_cards(P1, P0).is_empty());
        let library = &branch.players[P0.index()].library;
        assert_eq!(library.len(), initial_size + usize::from(!exiled));
        assert_eq!(library.contains(&metamorph), !exiled);
        assert_eq!(
            branch.objects.get(metamorph).zone,
            if exiled { Zone::Exile } else { Zone::Library }
        );
    }
}

#[derive(Clone, Copy)]
enum FiendCopy {
    Metamorph,
    Curie,
    EquippedMyr,
    MetamorphAsCurie,
}

fn exile_two_with_fiend(state: &mut GameState, fiend: ObjectId, cards: [ObjectId; 2]) {
    event_move(state, fiend, Zone::Battlefield);
    let triggers = mtg_kernel::trigger::collect_and_process(state);
    assert_eq!(triggers.len(), 1);
    // Resolve two instances of the same native enter trigger.
    for card in cards {
        state.engine.pending_triggers.extend(triggers.clone());
        assert!(matches!(
            settle(state),
            Some(Decision::ChooseTargets { .. })
        ));
        choose_target(state, Target::Player(P0));
        if let Some(Decision::ChooseEffectTargets { .. }) = settle(state) {
            choose_target(state, Target::Object(card));
            settled(state);
        }
        assert_eq!(state.objects.get(card).zone, Zone::Exile);
    }
}

fn recast_fiend_card_as_copy(state: &mut GameState, host: ObjectId, case: FiendCopy) -> u16 {
    let karn = put(state, P0, "Karn, the Great Creator", Zone::Hand);
    pool(state, P0, &[], 4);
    cast(state, karn, &[]);
    settled(state);
    activate(state, karn, 1, &[]);
    assert!(matches!(
        settle(state),
        Some(Decision::ChooseEffectTargets { .. })
    ));
    choose_target(state, Target::Object(host));
    settled(state);
    assert_eq!(state.objects.get(host).zone, Zone::Hand);

    let intermediate = match case {
        FiendCopy::Metamorph => Some(put(state, P1, "Fume Spitter", Zone::Battlefield)),
        FiendCopy::MetamorphAsCurie => Some(put(
            state,
            P1,
            "Curie, Emergent Intelligence",
            Zone::Battlefield,
        )),
        _ => None,
    };
    let generic = match case {
        FiendCopy::EquippedMyr => 7,
        FiendCopy::Curie => 2,
        _ => 3,
    };
    pool(state, P0, &[ManaColor::U], generic);
    cast(state, host, &[]);
    if let Some(target) = intermediate {
        assert!(matches!(
            settle(state),
            Some(Decision::ChooseEffectTargets { .. })
        ));
        choose_target(state, Target::Object(target));
    }
    settled(state);

    let model = match case {
        FiendCopy::Metamorph => intermediate.unwrap(),
        FiendCopy::Curie | FiendCopy::MetamorphAsCurie => {
            let donor = put(state, P0, "Phyrexian Dreadnought", Zone::Battlefield);
            pool(state, P0, &[ManaColor::U], 1);
            activate(state, host, 0, &[]);
            settled(state);
            assert_eq!(state.objects.get(donor).zone, Zone::Exile);
            donor
        }
        FiendCopy::EquippedMyr => {
            let model = put(state, P1, "Llanowar Elves", Zone::Battlefield);
            let aegis = put(state, P0, "Assimilation Aegis", Zone::Hand);
            pool(state, P0, &[ManaColor::U, ManaColor::W], 1);
            cast(state, aegis, &[]);
            assert!(matches!(
                settle(state),
                Some(Decision::ChooseTargets { .. })
            ));
            choose_target(state, Target::Object(model));
            settled(state);
            assert_eq!(state.objects.get(model).zone, Zone::Exile);
            pool(state, P0, &[ManaColor::W; 2], 0);
            activate(state, aegis, 0, &[Target::Object(host)]);
            settled(state);
            model
        }
    };
    assert_eq!(state.objects.get(host).zone, Zone::Battlefield);
    assert_eq!(
        state.objects.get(host).card_def,
        state.objects.get(model).card_def
    );
    state.objects.get(model).card_def
}

fn fiend_copy_return(case: FiendCopy) {
    use mtg_kernel::{rl::observe_v2, surface_v2::HarnessSurfaceV2};
    let mut state = islands();
    let printed = match case {
        FiendCopy::Metamorph | FiendCopy::MetamorphAsCurie => "Phyrexian Metamorph",
        FiendCopy::Curie => "Curie, Emergent Intelligence",
        FiendCopy::EquippedMyr => "Myr Enforcer",
    };
    let fiend = put(&mut state, P1, "Mesmeric Fiend", Zone::Hand);
    let host = put(&mut state, P0, printed, Zone::Hand);
    let other = put(&mut state, P0, "Counterspell", Zone::Hand);
    exile_two_with_fiend(&mut state, fiend, [host, other]);
    let copied = recast_fiend_card_as_copy(&mut state, host, case);
    let bounce = put(&mut state, P0, "Echoing Truth", Zone::Hand);
    let moves: Vec<_> = state
        .engine
        .event_history
        .iter()
        .enumerate()
        .filter_map(|(at, event)| match event {
            event::CommittedEvent::LinkedExileDepartureV1 {
                exiled,
                owner,
                card_def,
                move_history_index,
            } if exiled.object == host => {
                assert_eq!((*owner, *card_def), (P0, card_id_by_name(printed).unwrap()));
                assert_eq!(*move_history_index + 1, at as u64);
                Some(at)
            }
            _ => None,
        })
        .collect();
    let [departure] = moves.as_slice() else {
        panic!("expected one independent exile departure")
    };
    let mut relinked = state.clone();
    if let event::CommittedEvent::LinkedExileDepartureV1 {
        move_history_index, ..
    } = &mut relinked.engine.event_history[*departure]
    {
        *move_history_index += 1;
    }
    assert!(observe_v2(&relinked, &HarnessSurfaceV2::default(), P0, 17).is_err());
    let saved = serde_json::to_vec(&state).unwrap();

    let check_return = |forged| {
        let mut restored: GameState = serde_json::from_slice(&saved).unwrap();
        let record = restored
            .engine
            .linked_exile_records
            .iter_mut()
            .find(|r| r.exiled == host)
            .unwrap();
        assert_eq!(record.exiled_card_def, card_id_by_name(printed).unwrap());
        assert_ne!(record.exiled_card_def, copied);
        assert!(restored.objects.get(host).zone_change_count > record.exiled_zone_change_count);
        if forged {
            record.exiled_card_def = copied;
        }
        let observable = observe_v2(&restored, &HarnessSurfaceV2::default(), P0, 17).is_ok();
        pool(&mut restored, P0, &[ManaColor::U], 1);
        cast(&mut restored, bounce, &[Target::Object(fiend)]);
        for _ in 0..32 {
            match engine::advance_until_decision(&mut restored) {
                Decision::Halted {
                    mechanic: engine::UnsupportedMechanic::InvalidEffectContinuation,
                    source,
                } if source == fiend => break,
                Decision::CastSpellOrPass { .. }
                    if restored.stack.is_empty() && restored.engine.pending_triggers.is_empty() =>
                {
                    break
                }
                Decision::CastSpellOrPass { .. } => act(&mut restored, Action::Pass),
                decision => panic!("unexpected Fiend leave decision: {decision:?}"),
            }
        }
        assert_eq!(restored.objects.get(fiend).zone, Zone::Hand);
        assert_eq!(restored.objects.get(host).zone, Zone::Battlefield);
        assert_eq!(restored.objects.get(host).card_def, copied);
        let links = restored
            .engine
            .linked_exile_records
            .iter()
            .filter(|r| r.source.source == fiend)
            .count();
        (
            observable,
            restored.engine.halted.is_some(),
            restored.objects.get(other).zone,
            links,
        )
    };
    assert_eq!(
        [check_return(false), check_return(true)],
        [(true, false, Zone::Hand, 0), (false, true, Zone::Exile, 2)]
    );
}

#[test]
fn fiend_returns_other_card_after_metamorph_copies_a_creature() {
    fiend_copy_return(FiendCopy::Metamorph);
}

#[test]
fn fiend_returns_other_card_after_curie_copies_a_creature() {
    fiend_copy_return(FiendCopy::Curie);
}

#[test]
fn fiend_returns_other_card_after_aegis_copies_an_equipped_creature() {
    fiend_copy_return(FiendCopy::EquippedMyr);
}

#[test]
fn fiend_returns_other_card_after_metamorph_copies_curie_then_dreadnought() {
    fiend_copy_return(FiendCopy::MetamorphAsCurie);
}

fn metamorph_exiles_opponents_card_as_fiend() -> (GameState, ObjectId, ObjectId) {
    let mut state = islands();
    let model = put(&mut state, P1, "Mesmeric Fiend", Zone::Battlefield);
    let metamorph = put(&mut state, P0, "Phyrexian Metamorph", Zone::Hand);
    let victim = put(&mut state, P1, "Counterspell", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::U], 3);
    cast(&mut state, metamorph, &[]);
    assert!(matches!(
        settle(&mut state),
        Some(Decision::ChooseEffectTargets { .. })
    ));
    choose_target(&mut state, Target::Object(model));
    assert!(matches!(
        settle(&mut state),
        Some(Decision::ChooseTargets { .. })
    ));
    choose_target(&mut state, Target::Player(P1));
    settled(&mut state);
    let [link] = state.engine.linked_exile_records.as_slice() else {
        panic!("one native Fiend exile")
    };
    assert_eq!(link.source.source, metamorph);
    assert_eq!(
        link.source.card_def,
        card_id_by_name("Mesmeric Fiend").unwrap()
    );
    assert_eq!(link.exiled, victim);
    assert_eq!(state.objects.get(victim).zone, Zone::Exile);
    (state, metamorph, victim)
}

fn fiend_relation_is_observable(state: &GameState, source: ObjectId, expected_name: &str) -> bool {
    use mtg_kernel::rl::{observe_v2, CardStableRefV1, ObjectRelationPublicV4};
    let record = state
        .engine
        .linked_exile_records
        .iter()
        .find(|r| r.source.source == source)
        .unwrap();
    let expected = CardStableRefV1 {
        arena_id: source.0,
        card_db_id: card_id_by_name(expected_name).unwrap(),
        owner: P0.into(),
        controller: P0.into(),
        zone: Zone::Battlefield,
        zone_change_count: record.source.zone_change_count,
    };
    let mut both = true;
    for seat in [P0, P1] {
        let Ok(view) = observe_v2(
            state,
            &mtg_kernel::surface_v2::HarnessSurfaceV2::default(),
            seat,
            17,
        ) else {
            both = false;
            continue;
        };
        let mut refs =
            view.projection
                .object_relations
                .iter()
                .filter_map(|relation| match relation {
                    ObjectRelationPublicV4::ExiledBy { object, exiled_by }
                        if object.arena_id == record.exiled.0 =>
                    {
                        assert_eq!(object.zone, Zone::Exile);
                        assert_eq!(object.card_db_id, record.exiled_card_def);
                        assert_eq!(object.zone_change_count, record.exiled_zone_change_count);
                        Some(exiled_by)
                    }
                    _ => None,
                });
        assert_eq!(
            refs.next(),
            Some(&expected),
            "wrong source for observer {seat:?}"
        );
        assert!(
            refs.next().is_none(),
            "duplicate source for observer {seat:?}"
        );
    }
    both
}

fn observe_fiend_copy_after_restore(
    state: &GameState,
    source: ObjectId,
    expected: &str,
) -> (GameState, bool) {
    let restored: GameState = serde_json::from_slice(&serde_json::to_vec(state).unwrap()).unwrap();
    let mut forged = restored.clone();
    let link = forged
        .engine
        .linked_exile_records
        .iter_mut()
        .find(|r| r.source.source == source)
        .unwrap();
    // This supported linked exile source never existed in this incarnation.
    link.source.card_def = card_id_by_name("Journey to Nowhere").unwrap();
    for seat in [P0, P1] {
        assert!(mtg_kernel::rl::observe_v2(
            &forged,
            &mtg_kernel::surface_v2::HarnessSurfaceV2::default(),
            seat,
            17
        )
        .is_err());
    }
    let observable = fiend_relation_is_observable(&restored, source, expected);
    (restored, observable)
}
fn exile_copied_fiend(state: &mut GameState, source: ObjectId) {
    let swords = put(state, P0, "Swords to Plowshares", Zone::Hand);
    pool(state, P0, &[ManaColor::W], 0);
    cast(state, swords, &[Target::Object(source)]);
    pass_until(state, |s| s.objects.get(source).zone == Zone::Exile);
}

#[test]
fn metamorph_as_fiend_has_public_leave_trigger_after_its_printing_reverts() {
    let (mut state, source, victim) = metamorph_exiles_opponents_card_as_fiend();
    let link = state.engine.linked_exile_records[0].source;
    exile_copied_fiend(&mut state, source);
    assert_eq!(
        state.objects.get(source).card_def,
        card_id_by_name("Phyrexian Metamorph").unwrap()
    );
    assert_eq!(
        state.objects.get(source).zone_change_count,
        link.zone_change_count + 1
    );
    assert_eq!(state.objects.get(victim).zone, Zone::Exile);
    let [leave] = state.stack.as_slice() else {
        panic!("Fiend leave trigger must be on the stack")
    };
    assert_eq!(leave.source, source);
    assert_eq!(
        leave.kind,
        mtg_kernel::state::StackItemKind::TriggeredAbility
    );
    assert_eq!(
        leave.inline_effect,
        Some(mtg_kernel::effect::EffectOp::ReturnLinkedExiledCardToOwnersHand)
    );
    assert_eq!(leave.v4.ability_source_contract, Some(link));
    let (mut restored, observable) =
        observe_fiend_copy_after_restore(&state, source, "Mesmeric Fiend");
    settled(&mut restored);
    assert_eq!(restored.objects.get(source).zone, Zone::Exile);
    assert_eq!(restored.objects.get(victim).zone, Zone::Hand);
    assert!(restored.engine.linked_exile_records.is_empty());
    assert!(
        observable,
        "public observation refused the pending copied Fiend leave trigger"
    );
}

#[test]
fn copied_fiends_link_survives_an_aegis_layer_until_its_own_leave_trigger() {
    let (mut state, source, victim) = metamorph_exiles_opponents_card_as_fiend();
    let generation = state.objects.get(source).zone_change_count;
    let donor = put(&mut state, P1, "Llanowar Elves", Zone::Battlefield);
    let aegis = put(&mut state, P0, "Assimilation Aegis", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::U, ManaColor::W], 1);
    cast(&mut state, aegis, &[]);
    assert!(matches!(
        settle(&mut state),
        Some(Decision::ChooseTargets { .. })
    ));
    choose_target(&mut state, Target::Object(donor));
    settled(&mut state);
    pool(&mut state, P0, &[ManaColor::W; 2], 0);
    activate(&mut state, aegis, 0, &[Target::Object(source)]);
    settled(&mut state);
    assert_eq!(
        state.objects.get(source).card_def,
        state.objects.get(donor).card_def
    );
    assert_eq!(state.objects.get(source).zone_change_count, generation);
    assert_eq!(state.objects.get(victim).zone, Zone::Exile);
    let (mut restored, observable) =
        observe_fiend_copy_after_restore(&state, source, "Llanowar Elves");
    let disenchant = put(&mut restored, P0, "Disenchant", Zone::Hand);
    pool(&mut restored, P0, &[ManaColor::W], 1);
    cast(&mut restored, disenchant, &[Target::Object(aegis)]);
    settled(&mut restored);
    assert_eq!(restored.objects.get(donor).zone, Zone::Battlefield);
    assert_eq!(
        restored.objects.get(source).card_def,
        card_id_by_name("Mesmeric Fiend").unwrap()
    );
    assert_eq!(restored.objects.get(source).zone_change_count, generation);
    assert_eq!(restored.objects.get(victim).zone, Zone::Exile);
    assert_eq!(restored.engine.linked_exile_records.len(), 1);
    assert!(fiend_relation_is_observable(
        &restored,
        source,
        "Mesmeric Fiend"
    ));
    exile_copied_fiend(&mut restored, source);
    settled(&mut restored);
    assert_eq!(restored.objects.get(source).zone, Zone::Exile);
    assert_eq!(restored.objects.get(victim).zone, Zone::Hand);
    assert!(restored.engine.linked_exile_records.is_empty());
    assert!(
        observable,
        "public observation refused the copied Fiend under an Aegis layer"
    );
}

fn event_move(state: &mut GameState, object: ObjectId, zone: Zone) {
    mtg_kernel::event::propose_and_commit(
        state,
        mtg_kernel::event::ProposedEvent::zone_change(object, zone),
    );
}

#[test]
fn witch_enchanter_destroys_an_artifact_or_plays_as_its_land_face() {
    let mut state = islands();
    let witch = put(&mut state, P0, "Witch Enchanter", Zone::Hand);
    let ring = put(&mut state, P1, "Sol Ring", Zone::Battlefield);
    pool(&mut state, P0, &[ManaColor::W], 3);
    cast(&mut state, witch, &[]);
    settle_declining_selections(&mut state);
    assert_eq!(state.objects.get(ring).zone, Zone::Graveyard);
    assert!(engine::object_has_type(&state, witch, CardType::Creature));

    for pay in [true, false] {
        let mut state = islands();
        let witch = put(&mut state, P0, "Witch Enchanter", Zone::Hand);
        next(&mut state);
        act(&mut state, Action::PlayLand(witch));
        match next(&mut state) {
            Decision::ChooseEffectOption {
                player,
                option_count,
                ..
            } => {
                assert_eq!(player, P0);
                assert_eq!(option_count, 2);
                // The shared land-face choice (wave E3): 0 enters tapped,
                // 1 pays 3 life.
                act(&mut state, Action::ChooseEffectOption(u16::from(pay)));
            }
            other => panic!("expected the life payment choice, got {other:?}"),
        }
        assert_eq!(state.objects.get(witch).zone, Zone::Battlefield);
        assert!(engine::object_has_type(&state, witch, CardType::Land));
        assert!(!engine::object_has_type(&state, witch, CardType::Creature));
        assert_eq!(state.objects.get(witch).tapped, !pay, "pay {pay}");
        assert_eq!(state.players[0].life, if pay { 17 } else { 20 });
        if pay {
            act(&mut state, Action::ActivateManaAbility(witch));
            assert_eq!(mana(&state, P0, ManaColor::W), 1);
        }
    }
}

// ---- Batch three: Peacekeeper and Chancellor ------------------------------

/// The (letter group, name) option indices of `name` in Anointed
/// Peacekeeper's two-step name choice.
fn name_choice(name: &str) -> (u16, u16) {
    let mut seen: Vec<&str> = Vec::new();
    let mut groups: Vec<(char, Vec<&str>)> = Vec::new();
    for def in CARD_DEFS.iter() {
        if def.is_token || !def.is_executable() || seen.contains(&def.object_name) {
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
    for (group, (_, names)) in groups.iter().enumerate() {
        if let Some(index) = names.iter().position(|candidate| *candidate == name) {
            return (group as u16, index as u16);
        }
    }
    panic!("{name} is not nameable");
}

/// Casts Anointed Peacekeeper for P0 and names `name`.
fn peacekeeper_naming(state: &mut GameState, name: &str) -> ObjectId {
    let keeper = put(state, P0, "Anointed Peacekeeper", Zone::Hand);
    pool(state, P0, &[ManaColor::W], 2);
    cast(state, keeper, &[]);
    let (group, index) = name_choice(name);
    match settle(state) {
        Some(Decision::ChooseEffectOption { player, .. }) => {
            assert_eq!(player, P0);
            act(state, Action::ChooseEffectOption(group));
        }
        other => panic!("expected the letter, got {other:?}"),
    }
    if let Some(Decision::ChooseEffectOption { .. }) = settle(state) {
        act(state, Action::ChooseEffectOption(index));
    }
    settled(state);
    assert_eq!(state.objects.get(keeper).zone, Zone::Battlefield);
    keeper
}

#[test]
fn anointed_peacekeeper_sees_the_hand_and_taxes_the_named_card() {
    let mut state = islands();
    let secret = put(&mut state, P1, "Sol Ring", Zone::Hand);
    peacekeeper_naming(&mut state, "Sol Ring");
    assert!(state
        .known_hand_cards(P0, P1)
        .iter()
        .any(|entry| entry.object == secret));
    // P1's Sol Ring now costs {3}.
    opponents_main_phase(&mut state);
    pool(&mut state, P1, &[], 2);
    assert!(!castable(&mut state, secret));
    pool(&mut state, P1, &[], 1);
    assert!(castable(&mut state, secret));

    // Naming Strip Mine taxes its activated ability, not its mana ability.
    let mut state = islands();
    peacekeeper_naming(&mut state, "Strip Mine");
    opponents_main_phase(&mut state);
    let mine = put(&mut state, P1, "Strip Mine", Zone::Battlefield);
    put(&mut state, P1, "Island", Zone::Battlefield);
    assert!(!activatable(&mut state, mine, 0));
    pool(&mut state, P1, &[], 2);
    assert!(activatable(&mut state, mine, 0));
    act(&mut state, Action::ActivateManaAbility(mine));
    assert_eq!(mana(&state, P1, ManaColor::C), 3);

    // The tax is paid by an ability without a mana cost as well: Strip Mine's
    // tap and sacrifice spend the {2}.
    let mut state = islands();
    peacekeeper_naming(&mut state, "Strip Mine");
    opponents_main_phase(&mut state);
    let mine = put(&mut state, P1, "Strip Mine", Zone::Battlefield);
    let island = put(&mut state, P0, "Island", Zone::Battlefield);
    pool(&mut state, P1, &[], 2);
    activate(&mut state, mine, 0, &[Target::Object(island)]);
    assert!(matches!(next(&mut state), Decision::CastSpellOrPass { .. }));
    assert_eq!(mana(&state, P1, ManaColor::C), 0, "paid {{2}}");
    settled(&mut state);
    assert_eq!(state.objects.get(island).zone, Zone::Graveyard);
}

/// 601.2f: the total cost is the mana cost plus increases, then reductions.
/// Anointed Peacekeeper naming Eiganjo makes its channel {4}{W}, and three
/// legendary creatures take {3} off: {1}{W}.
#[test]
fn anointed_peacekeeper_tax_comes_before_eiganjos_channel_reduction() {
    let mut state = islands();
    peacekeeper_naming(&mut state, "Eiganjo, Seat of the Empire");
    let eiganjo = put(&mut state, P0, "Eiganjo, Seat of the Empire", Zone::Hand);
    let elves = put(&mut state, P0, "Llanowar Elves", Zone::Battlefield);
    for name in [
        "Squee, Goblin Nabob",
        "Oswald Fiddlebender",
        "Samwise the Stouthearted",
    ] {
        put(&mut state, P0, name, Zone::Battlefield);
    }
    for _ in 0..40 {
        match next(&mut state) {
            Decision::DeclareAttackers { .. } => {
                act(&mut state, Action::DeclareAttackers(vec![elves]));
                break;
            }
            Decision::CastSpellOrPass { .. } => act(&mut state, Action::Pass),
            other => panic!("unexpected decision: {other:?}"),
        }
    }
    pass_until(&mut state, |state| state.step == Step::DeclareAttackers);
    pool(&mut state, P0, &[ManaColor::W], 0);
    assert!(!activatable(&mut state, eiganjo, 0), "{{W}} alone");
    pool(&mut state, P0, &[], 1);
    activate(&mut state, eiganjo, 0, &[Target::Object(elves)]);
    settled(&mut state);
    assert_eq!(mana(&state, P0, ManaColor::W), 0);
    assert_eq!(mana(&state, P0, ManaColor::C), 0, "{{1}}{{W}} was paid");
    assert_eq!(state.objects.get(eiganjo).zone, Zone::Graveyard);
    assert_eq!(state.objects.get(elves).zone, Zone::Graveyard);
}

/// A game at its very beginning: turn 1's untap step, P0 active.
fn fresh_game(library: &[&str]) -> GameState {
    let ids: Vec<u16> = library
        .iter()
        .map(|name| card_id_by_name(name).unwrap_or_else(|| panic!("{name}")))
        .collect();
    GameState::new_from_libraries(
        &ids,
        &ids,
        |id| CARD_DEFS[id as usize].object_name.into(),
        0x4348_414e,
    )
}

#[test]
fn chancellor_of_the_annex_taxes_the_first_spell_from_the_opening_hand() {
    for pay in [true, false] {
        let mut state = fresh_game(&["Island"; 20]);
        let chancellor = put(&mut state, P1, "Chancellor of the Annex", Zone::Hand);
        pass_until_answered(&mut state, |state, decision| {
            let Decision::ChooseEffectOption { player, .. } = decision else {
                return false;
            };
            assert_eq!(*player, P1);
            assert_eq!(state.step, Step::Upkeep);
            act(state, Action::ChooseEffectOption(0));
            true
        });
        pass_until(&mut state, |state| {
            state.step == Step::Main1 && state.stack.is_empty()
        });
        assert!(state
            .known_hand_cards(P0, P1)
            .iter()
            .any(|entry| entry.object == chancellor));
        let mox = put(&mut state, P0, "Mox Pearl", Zone::Hand);
        pool(&mut state, P0, &[], 1);
        cast(&mut state, mox, &[]);
        match settle(&mut state) {
            Some(Decision::ChooseEffectOption { player, .. }) => {
                assert_eq!(player, P0);
                act(&mut state, Action::ChooseEffectOption(u16::from(!pay)));
            }
            other => panic!("expected the payment choice, got {other:?}"),
        }
        settled(&mut state);
        let zone = if pay {
            Zone::Battlefield
        } else {
            Zone::Graveyard
        };
        assert_eq!(state.objects.get(mox).zone, zone, "pay {pay}");
        // The second spell is not taxed.
        let jet = put(&mut state, P0, "Mox Jet", Zone::Hand);
        cast(&mut state, jet, &[]);
        settled(&mut state);
        assert_eq!(state.objects.get(jet).zone, Zone::Battlefield);
    }
}

#[test]
fn chancellor_of_the_annex_taxes_every_opponent_spell_while_in_play() {
    let mut state = islands();
    put(&mut state, P0, "Chancellor of the Annex", Zone::Battlefield);
    opponents_main_phase(&mut state);
    let ring = put(&mut state, P1, "Sol Ring", Zone::Hand);
    pool(&mut state, P1, &[], 2);
    cast(&mut state, ring, &[]);
    match settle(&mut state) {
        Some(Decision::ChooseEffectOption { player, .. }) => {
            assert_eq!(player, P1);
            act(&mut state, Action::ChooseEffectOption(0));
        }
        other => panic!("expected the payment choice, got {other:?}"),
    }
    settled(&mut state);
    assert_eq!(state.objects.get(ring).zone, Zone::Battlefield);
    assert_eq!(state.players[1].mana_pool, [0; 6]);
    // Unable to pay (Sol Ring is tapped), the spell is countered.
    state.objects.get_mut(ring).tapped = true;
    let mox = put(&mut state, P1, "Mox Jet", Zone::Hand);
    cast(&mut state, mox, &[]);
    if let Some(Decision::ChooseEffectOption { .. }) = settle(&mut state) {
        act(&mut state, Action::ChooseEffectOption(0));
    }
    settled(&mut state);
    assert_eq!(state.objects.get(mox).zone, Zone::Graveyard);
}
