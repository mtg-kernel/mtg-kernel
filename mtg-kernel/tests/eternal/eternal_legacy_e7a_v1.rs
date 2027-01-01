//! Eternal wave E7a: native rules tests for the cards that complete Legacy
//! Sewer-Cam combo, Rakdos Reanimator, The Epic Storm, Stiflenought, Mardu
//! Energy, Affinity Stompy and Lands.
#![cfg(feature = "eternal-fixtures")]

use mtg_kernel::card_def::{
    card_id_by_name, CardCapability, CardDef, CardType, Keywords, Subtype, CARD_DEFS,
};
use mtg_kernel::engine::{self, Action, CastMode, Decision};
use mtg_kernel::event::{self, CommittedEvent, ProposedEvent};
use mtg_kernel::ids::{ObjectId, PlayerId};
use mtg_kernel::mana::ManaColor;
use mtg_kernel::policy_surface_v5::PolicySurfaceV5;
use mtg_kernel::rl::{enable_public_shroud_v1, observe_policy_v5, ObservationV5};
use mtg_kernel::state::{GameObject, GameState, ObjectStateV4, StackItemKind, Step, Target, Zone};

const P0: PlayerId = PlayerId::P0;
const P1: PlayerId = PlayerId::P1;

const E7A_CARDS: [&str; 50] = [
    "Abhorrent Oculus",
    "Animate Dead",
    "Arena of Glory",
    "Archon of Cruelty",
    "Badlands",
    "Blast Zone",
    "Burning Wish",
    "Cabal Therapy",
    "Chromatic Star",
    "Curie, Emergent Intelligence",
    "Dark Depths",
    "Dress Down",
    "Echo of Eons",
    "Emry, Lurker of the Loch",
    "Exploration",
    "Gaea's Will",
    "Galvanic Relay",
    "Gamble",
    "Ghost Quarter",
    "Goblin Engineer",
    "Goblin Welder",
    "Grafdigger's Cage",
    "Griselbrand",
    "Icetill Explorer",
    "Kappa Cannoneer",
    "Legion Extruder",
    "Life from the Loam",
    "Maze of Ith",
    "Memory Guardian",
    "Mox Diamond",
    "Patchwork Automaton",
    "Phyrexian Dragon Engine",
    "Phyrexian Dreadnought",
    "Pinnacle Emissary",
    "Raucous Theater",
    "Reanimate",
    "Shadowspear",
    "Shadowy Backstreet",
    "Shallow Grave",
    "Silent Clearing",
    "Skateboard",
    "Song of Creation",
    "Sphere of Resistance",
    "Taiga",
    "The Tabernacle at Pendrell Vale",
    "Thespian's Stage",
    "Unmask",
    "Verdant Catacombs",
    "Wooded Foothills",
    "Yavimaya, Cradle of Growth",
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
        0x4537_4121_0001,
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

fn named(state: &GameState, player: PlayerId, name: &str) -> Vec<ObjectId> {
    [P0, P1]
        .into_iter()
        .flat_map(|seat| state.players[seat.index()].battlefield.iter().copied())
        .filter(|&object| {
            let live = state.objects.get(object);
            live.zone == Zone::Battlefield
                && live.controller == player
                && CARD_DEFS[live.card_def as usize].name == name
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
/// finishing a selection that may finish, declining a Boolean or kicker.
fn first_answer(decision: Decision) -> Action {
    match decision {
        Decision::ChooseTargets {
            can_finish: true,
            ref legal_targets,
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
        Decision::Discard { count, choices, .. } => {
            Action::Discard(choices.into_iter().take(count as usize).collect())
        }
        Decision::ChooseLegendPermanent { candidates, .. } => {
            Action::ChooseLegendPermanent(candidates[0])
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

/// Settles, choosing to search when a "may search" asks and then choosing
/// `object` whenever a selection or target offers it.
fn settle_searching_for(state: &mut GameState, object: ObjectId) {
    settle_with(state, |_, decision| match decision {
        Decision::ChooseEffectOption {
            option_count: 2, ..
        } => Action::ChooseEffectOption(1),
        Decision::ChooseEffectTargets { legal_targets, .. }
            if legal_targets.contains(&Target::Object(object)) =>
        {
            Action::ChooseEffectTarget(Target::Object(object))
        }
        other => first_answer(other),
    });
}

fn priority(state: &mut GameState) -> Decision {
    match next(state) {
        decision @ Decision::CastSpellOrPass { .. } => decision,
        other => panic!("expected priority, got {other:?}"),
    }
}

fn castable(state: &mut GameState, spell: ObjectId) -> bool {
    matches!(priority(state), Decision::CastSpellOrPass { castable_spells, .. } if castable_spells.contains(&spell))
}

fn activatable(state: &mut GameState, source: ObjectId, index: u8) -> bool {
    matches!(priority(state), Decision::CastSpellOrPass { activatable_abilities, .. } if activatable_abilities.contains(&(source, index)))
}

fn land_drop(state: &mut GameState, land: ObjectId) -> bool {
    matches!(priority(state), Decision::CastSpellOrPass { land_drops, .. } if land_drops.contains(&land))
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
    for _ in 0..3000 {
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

/// Plays on to P0's next first main phase.
fn to_next_own_main(state: &mut GameState) {
    pass_until(state, |state| state.active_player == P1);
    pass_until(state, |state| {
        state.active_player == P0 && state.step == Step::Main1
    });
}

/// P0 attacks with `attackers` in this turn's combat, then the game plays
/// on to P0's second main phase with an empty stack.
fn attack_with(state: &mut GameState, attackers: Vec<ObjectId>) {
    pass_until(state, |state| state.step == Step::DeclareAttackers);
    act(state, Action::DeclareAttackers(attackers));
    pass_until(state, |state| {
        state.step == Step::Main2
            && state.stack.is_empty()
            && state.engine.pending_triggers.is_empty()
            && state.engine.pending_effect.is_none()
    });
}

fn hand_contains(state: &GameState, player: PlayerId, object: ObjectId) -> bool {
    state.players[player.index()].hand.contains(&object)
}

fn mana(state: &GameState, player: PlayerId, color: ManaColor) -> u8 {
    state.players[player.index()].mana_pool[color.pool_index()]
}

fn hand_len(state: &GameState, player: PlayerId) -> usize {
    state.players[player.index()].hand.len()
}

fn library_len(state: &GameState, player: PlayerId) -> usize {
    state.players[player.index()].library.len()
}

// ---- Characteristics -----------------------------------------------------------

#[test]
fn e7a_cards_are_full_with_their_printed_characteristics() {
    for name in E7A_CARDS {
        assert_eq!(def(name).capability, CardCapability::Full, "{name}");
        assert!(!def(name).is_token, "{name}");
    }
    let lage = def("Marit Lage Token");
    assert!(lage.is_token);
    assert_eq!(lage.capability, CardCapability::Full);
    assert_eq!(lage.object_name, "Marit Lage");
    assert_eq!((lage.power, lage.toughness), (Some(20), Some(20)));
    assert!(lage.keywords.has(Keywords::FLYING) && lage.keywords.has(Keywords::INDESTRUCTIBLE));
    let drone = def("Drone Token");
    assert!(drone.is_token && drone.keywords.has(Keywords::FLYING));
    assert!(drone.has_type(CardType::Artifact) && drone.has_type(CardType::Creature));
    assert_eq!(def("Abhorrent Oculus").subtypes, &[Subtype::Eye]);
    assert!(def("Phyrexian Dreadnought")
        .subtypes
        .contains(&Subtype::Dreadnought));
    for subtype in [Subtype::Eye, Subtype::Dreadnought] {
        assert!(subtype.is_creature_type(), "{subtype:?}");
    }
    let griselbrand = def("Griselbrand");
    assert!(
        griselbrand.keywords.has(Keywords::FLYING) && griselbrand.keywords.has(Keywords::LIFELINK)
    );
    assert!(def("Phyrexian Dragon Engine")
        .keywords
        .has(Keywords::DOUBLE_STRIKE));
    assert!(def("Dress Down").keywords.has(Keywords::FLASH));
    assert!(def("Cabal Therapy").flashback.is_some());
    assert!(def("Echo of Eons").flashback.is_some());
    assert!(def("Unmask").alt_cost.is_some());
    assert!(def("Abhorrent Oculus").additional_cost.is_some());
    assert!(def("Kappa Cannoneer").ward_cost.is_some());
    assert!(def("Patchwork Automaton").ward_cost.is_some());
    assert_eq!(
        def("Badlands").subtypes,
        &[Subtype::Swamp, Subtype::Mountain]
    );
    assert_eq!(def("Taiga").subtypes, &[Subtype::Mountain, Subtype::Forest]);
}

// ---- Lands ---------------------------------------------------------------------

#[test]
fn badlands_and_taiga_tap_for_either_color() {
    for (name, colors) in [
        ("Badlands", [ManaColor::B, ManaColor::R]),
        ("Taiga", [ManaColor::R, ManaColor::G]),
    ] {
        for color in colors {
            let mut state = islands();
            let land = put(&mut state, P0, name, Zone::Battlefield);
            next(&mut state);
            act(&mut state, Action::ActivateManaAbilityChoice(land, color));
            assert_eq!(mana(&state, P0, color), 1, "{name} {color:?}");
            assert!(state.objects.get(land).tapped);
        }
    }
}

#[test]
fn raucous_theater_and_shadowy_backstreet_enter_tapped_and_surveil() {
    for (name, colors) in [
        ("Raucous Theater", [ManaColor::B, ManaColor::R]),
        ("Shadowy Backstreet", [ManaColor::W, ManaColor::B]),
    ] {
        let mut state = islands();
        let land = put(&mut state, P0, name, Zone::Hand);
        assert!(land_drop(&mut state, land));
        act(&mut state, Action::PlayLand(land));
        let mut surveilled = false;
        settle_with(&mut state, |_, decision| {
            surveilled = true;
            first_answer(decision)
        });
        assert!(surveilled, "{name} surveils");
        assert!(state.objects.get(land).tapped, "{name}");
        for color in colors {
            let mut state = islands();
            let land = put(&mut state, P0, name, Zone::Battlefield);
            next(&mut state);
            act(&mut state, Action::ActivateManaAbilityChoice(land, color));
            assert_eq!(mana(&state, P0, color), 1, "{name} {color:?}");
        }
    }
}

#[test]
fn verdant_catacombs_and_wooded_foothills_fetch_their_land_types() {
    for (fetch, wanted, other) in [
        ("Verdant Catacombs", "Badlands", "Mountain"),
        ("Wooded Foothills", "Taiga", "Swamp"),
    ] {
        let mut state = islands();
        put(&mut state, P0, other, Zone::Library);
        let dual = put(&mut state, P0, wanted, Zone::Library);
        let land = put(&mut state, P0, fetch, Zone::Battlefield);
        activate(&mut state, land, 0, &[]);
        settle_with(&mut state, |_, decision| match decision {
            Decision::ChooseEffectTargets { legal_targets, .. }
                if legal_targets.contains(&Target::Object(dual)) =>
            {
                assert_eq!(legal_targets.len(), 1, "{fetch}: only {wanted}");
                Action::ChooseEffectTarget(Target::Object(dual))
            }
            other => first_answer(other),
        });
        assert_eq!(zone(&state, land), Zone::Graveyard, "{fetch}");
        assert_eq!(zone(&state, dual), Zone::Battlefield, "{fetch}");
        assert_eq!(state.players[0].life, 19, "{fetch}");
    }
}

#[test]
fn silent_clearing_pays_life_for_mana_and_cycles_itself() {
    for color in [ManaColor::W, ManaColor::B] {
        let mut state = islands();
        let clearing = put(&mut state, P0, "Silent Clearing", Zone::Battlefield);
        next(&mut state);
        act(
            &mut state,
            Action::ActivateManaAbilityChoice(clearing, color),
        );
        assert_eq!(mana(&state, P0, color), 1);
        assert_eq!(state.players[0].life, 19);
    }
    let mut state = islands();
    let clearing = put(&mut state, P0, "Silent Clearing", Zone::Battlefield);
    pool(&mut state, P0, &[], 1);
    activate(&mut state, clearing, 0, &[]);
    settled(&mut state);
    assert_eq!(zone(&state, clearing), Zone::Graveyard);
    assert_eq!(hand_len(&state, P0), 1);
}

#[test]
fn ghost_quarter_destroys_a_land_and_its_controller_may_fetch_a_basic() {
    let mut state = islands();
    let quarter = put(&mut state, P0, "Ghost Quarter", Zone::Battlefield);
    let taiga = put(&mut state, P1, "Taiga", Zone::Battlefield);
    activate(&mut state, quarter, 0, &[Target::Object(taiga)]);
    let mut searcher = None;
    settle_with(&mut state, |_, decision| match decision {
        Decision::ChooseEffectOption { player, .. } => {
            assert_eq!(player, P1, "the land's controller chooses to search");
            Action::ChooseEffectOption(1)
        }
        Decision::ChooseEffectTargets {
            player,
            legal_targets,
            ..
        } if !legal_targets.is_empty() => {
            searcher = Some(player);
            Action::ChooseEffectTarget(legal_targets[0])
        }
        other => first_answer(other),
    });
    assert_eq!(searcher, Some(P1), "the land's controller searches");
    assert_eq!(zone(&state, quarter), Zone::Graveyard);
    assert_eq!(zone(&state, taiga), Zone::Graveyard);
    assert_eq!(named(&state, P1, "Island").len(), 1);
    assert_eq!(library_len(&state, P1), 19);
}

#[test]
fn ghost_quarter_shuffles_only_when_the_lands_controller_chooses_to_search() {
    // A player who declines does not shuffle; a player who searches a
    // library with no basic land card finds nothing and still shuffles.
    for (library, search) in [("Island", false), ("Taiga", true)] {
        let mut state = game(&[library; 16]);
        let quarter = put(&mut state, P0, "Ghost Quarter", Zone::Battlefield);
        let taiga = put(&mut state, P1, "Taiga", Zone::Battlefield);
        let before = state.players[P1.index()].library.clone();
        activate(&mut state, quarter, 0, &[Target::Object(taiga)]);
        match settle(&mut state) {
            Some(Decision::ChooseEffectOption {
                player,
                option_count,
                ..
            }) => assert_eq!((player, option_count), (P1, 2)),
            other => panic!("expected the choice to search, got {other:?}"),
        }
        act(&mut state, Action::ChooseEffectOption(u16::from(search)));
        settled(&mut state);
        assert_eq!(zone(&state, taiga), Zone::Graveyard);
        let after = &state.players[P1.index()].library;
        assert_eq!(after.len(), before.len(), "{library}: nothing found");
        if search {
            assert_ne!(
                *after, before,
                "a search shuffles even when it finds nothing"
            );
        } else {
            assert_eq!(*after, before, "declining does not shuffle");
        }
    }
}

#[test]
fn maze_of_ith_untaps_an_attacker_and_prevents_its_combat_damage() {
    let mut state = islands();
    let maze = put(&mut state, P0, "Maze of Ith", Zone::Battlefield);
    let angler = put(&mut state, P1, "Gurmag Angler", Zone::Battlefield);
    run_until(
        &mut state,
        |state| {
            state.active_player == P1
                && state.step == Step::DeclareAttackers
                && state.priority_player == P0
                && state.objects.get(angler).tapped
        },
        |_, decision| match decision {
            Decision::DeclareAttackers { player, .. } if *player == P1 => {
                Some(Action::DeclareAttackers(vec![angler]))
            }
            _ => None,
        },
    );
    assert!(state.objects.get(angler).tapped);
    activate(&mut state, maze, 0, &[Target::Object(angler)]);
    settled(&mut state);
    assert!(!state.objects.get(angler).tapped, "untapped");
    pass_until(&mut state, |state| {
        state.active_player == P1 && state.step == Step::Main2
    });
    assert_eq!(state.players[0].life, 20, "its combat damage is prevented");
}

#[test]
fn thespians_stage_copies_dark_depths_into_marit_lage() {
    let mut state = islands();
    let depths = put(&mut state, P0, "Dark Depths", Zone::Hand);
    act(&mut state, Action::PlayLand(depths));
    settled(&mut state);
    assert_eq!(zone(&state, depths), Zone::Battlefield);
    assert!(named(&state, P0, "Marit Lage Token").is_empty(), "ten ice");
    // {3}: remove an ice counter.
    pool(&mut state, P0, &[], 3);
    activate(&mut state, depths, 0, &[]);
    settled(&mut state);
    assert_eq!(
        state
            .eternal_v1
            .as_ref()
            .unwrap()
            .e7a
            .ice_counters
            .iter()
            .find(|(link, _)| link.object == depths)
            .map(|(_, ice)| *ice),
        Some(9)
    );
    // The Stage becomes a Dark Depths with no ice counters, keeps itself
    // over the legend rule, and is sacrificed for Marit Lage.
    let stage = put(&mut state, P0, "Thespian's Stage", Zone::Battlefield);
    pool(&mut state, P0, &[], 2);
    activate(&mut state, stage, 0, &[Target::Object(depths)]);
    settle_with(&mut state, |_, decision| match decision {
        Decision::ChooseLegendPermanent { candidates, .. } => {
            assert!(candidates.contains(&stage));
            Action::ChooseLegendPermanent(stage)
        }
        other => first_answer(other),
    });
    assert_eq!(zone(&state, depths), Zone::Graveyard, "legend rule");
    assert_eq!(zone(&state, stage), Zone::Graveyard, "sacrificed");
    assert_eq!(
        CARD_DEFS[state.objects.get(stage).card_def as usize].name,
        "Thespian's Stage",
        "a copy stops being one as it leaves"
    );
    let lage = named(&state, P0, "Marit Lage Token");
    assert_eq!(lage.len(), 1);
    assert_eq!(power_toughness(&state, lage[0]), (20, 20));
    assert!(keyword(&state, lage[0], Keywords::INDESTRUCTIBLE));
}

#[test]
fn blast_zone_enters_charged_adds_counters_and_destroys_by_mana_value() {
    let mut state = islands();
    let zone_land = put(&mut state, P0, "Blast Zone", Zone::Hand);
    act(&mut state, Action::PlayLand(zone_land));
    settled(&mut state);
    assert_eq!(state.objects.get(zone_land).counters.charge, 1);
    let elves = put(&mut state, P1, "Llanowar Elves", Zone::Battlefield);
    let angler = put(&mut state, P1, "Gurmag Angler", Zone::Battlefield);
    pool(&mut state, P0, &[], 3);
    activate(&mut state, zone_land, 8, &[]);
    settled(&mut state);
    assert_eq!(zone(&state, zone_land), Zone::Graveyard);
    assert_eq!(zone(&state, elves), Zone::Graveyard, "mana value 1");
    assert_eq!(zone(&state, angler), Zone::Battlefield);

    // {X}{X}, {T} with X = 1.
    let mut state = islands();
    let zone_land = put(&mut state, P0, "Blast Zone", Zone::Battlefield);
    pool(&mut state, P0, &[], 2);
    activate(&mut state, zone_land, 1, &[]);
    settled(&mut state);
    assert_eq!(state.objects.get(zone_land).counters.charge, 1);
    assert!(state.objects.get(zone_land).tapped);
}

#[test]
fn arena_of_glory_enters_tapped_without_a_mountain_and_exerts_for_hasty_red() {
    let mut state = islands();
    let arena = put(&mut state, P0, "Arena of Glory", Zone::Hand);
    act(&mut state, Action::PlayLand(arena));
    settled(&mut state);
    assert!(state.objects.get(arena).tapped, "no Mountain");

    let mut state = islands();
    let mountain = put(&mut state, P0, "Mountain", Zone::Battlefield);
    let arena = put(&mut state, P0, "Arena of Glory", Zone::Hand);
    let welder = put(&mut state, P0, "Goblin Welder", Zone::Hand);
    act(&mut state, Action::PlayLand(arena));
    settled(&mut state);
    assert!(!state.objects.get(arena).tapped);
    activate(&mut state, arena, 0, &[]);
    assert!(state.objects.get(arena).tapped);
    assert!(state.objects.get(mountain).tapped, "{{R}} paid");
    assert_eq!(state.players[0].restricted_mana_pool.0.len(), 2);
    cast(&mut state, welder, &[]);
    settled(&mut state);
    assert_eq!(zone(&state, welder), Zone::Battlefield);
    assert!(keyword(&state, welder, Keywords::HASTE));
    assert_eq!(state.players[0].restricted_mana_pool.0.len(), 1);
}

#[test]
fn yavimaya_makes_each_land_a_forest_that_taps_for_green() {
    let mut state = islands();
    let island = put(&mut state, P0, "Island", Zone::Battlefield);
    put(
        &mut state,
        P1,
        "Yavimaya, Cradle of Growth",
        Zone::Battlefield,
    );
    assert!(engine::has_effective_subtype(
        &state,
        island,
        Subtype::Forest
    ));
    assert!(engine::has_effective_subtype(
        &state,
        island,
        Subtype::Island
    ));
    next(&mut state);
    act(
        &mut state,
        Action::ActivateManaAbilityChoice(island, ManaColor::G),
    );
    assert_eq!(mana(&state, P0, ManaColor::G), 1);
}

#[test]
fn the_tabernacle_destroys_each_creature_whose_upkeep_payment_is_missing() {
    let mut state = islands();
    put(
        &mut state,
        P1,
        "The Tabernacle at Pendrell Vale",
        Zone::Battlefield,
    );
    let island = put(&mut state, P0, "Island", Zone::Battlefield);
    let welder = put(&mut state, P0, "Goblin Welder", Zone::Battlefield);
    let angler = put(&mut state, P0, "Gurmag Angler", Zone::Battlefield);
    to_next_own_main(&mut state);
    let survivors = [welder, angler]
        .into_iter()
        .filter(|&creature| zone(&state, creature) == Zone::Battlefield)
        .count();
    assert_eq!(survivors, 1, "one paid with the Island, one destroyed");
    assert!(state.objects.get(island).tapped);
}

#[test]
fn exploration_allows_a_second_land_each_turn() {
    let mut state = islands();
    let first = put(&mut state, P0, "Island", Zone::Hand);
    let second = put(&mut state, P0, "Island", Zone::Hand);
    act(&mut state, Action::PlayLand(first));
    assert!(!land_drop(&mut state, second), "one land a turn");

    let mut state = islands();
    put(&mut state, P0, "Exploration", Zone::Battlefield);
    let first = put(&mut state, P0, "Island", Zone::Hand);
    let second = put(&mut state, P0, "Island", Zone::Hand);
    let third = put(&mut state, P0, "Island", Zone::Hand);
    act(&mut state, Action::PlayLand(first));
    assert!(land_drop(&mut state, second));
    act(&mut state, Action::PlayLand(second));
    assert!(!land_drop(&mut state, third), "one additional");
}

#[test]
fn icetill_explorer_plays_lands_from_the_graveyard_and_mills_on_landfall() {
    let mut state = islands();
    put(&mut state, P0, "Icetill Explorer", Zone::Battlefield);
    let buried = put(&mut state, P0, "Taiga", Zone::Graveyard);
    let held = put(&mut state, P0, "Island", Zone::Hand);
    assert!(land_drop(&mut state, buried));
    act(&mut state, Action::PlayLand(buried));
    settled(&mut state);
    assert_eq!(zone(&state, buried), Zone::Battlefield);
    assert_eq!(library_len(&state, P0), 19, "milled one");
    assert!(land_drop(&mut state, held), "an additional land");
    act(&mut state, Action::PlayLand(held));
    settled(&mut state);
    assert_eq!(library_len(&state, P0), 18);
}

// ---- Artifacts ------------------------------------------------------------------

#[test]
fn mox_diamond_stays_only_if_a_land_card_is_discarded() {
    let mut state = islands();
    let mox = put(&mut state, P0, "Mox Diamond", Zone::Hand);
    let land = put(&mut state, P0, "Taiga", Zone::Hand);
    cast(&mut state, mox, &[]);
    settle_with(&mut state, |_, decision| match decision {
        Decision::ChooseEffectOption { option_count, .. } => {
            assert_eq!(option_count, 2, "keep nothing, or discard the Taiga");
            Action::ChooseEffectOption(1)
        }
        other => first_answer(other),
    });
    assert_eq!(zone(&state, mox), Zone::Battlefield);
    assert_eq!(zone(&state, land), Zone::Graveyard);
    next(&mut state);
    act(
        &mut state,
        Action::ActivateManaAbilityChoice(mox, ManaColor::B),
    );
    assert_eq!(mana(&state, P0, ManaColor::B), 1);

    let mut state = islands();
    let mox = put(&mut state, P0, "Mox Diamond", Zone::Hand);
    cast(&mut state, mox, &[]);
    settle_with(&mut state, |_, decision| match decision {
        Decision::ChooseEffectOption { option_count, .. } => {
            assert_eq!(option_count, 1);
            Action::ChooseEffectOption(0)
        }
        other => first_answer(other),
    });
    assert_eq!(zone(&state, mox), Zone::Graveyard);
}

#[test]
fn chromatic_star_makes_any_color_and_draws_when_it_dies() {
    let mut state = islands();
    let star = put(&mut state, P0, "Chromatic Star", Zone::Battlefield);
    pool(&mut state, P0, &[], 1);
    next(&mut state);
    act(
        &mut state,
        Action::ActivateManaAbilityChoice(star, ManaColor::G),
    );
    assert_eq!(mana(&state, P0, ManaColor::G), 1);
    assert_eq!(mana(&state, P0, ManaColor::C), 0);
    assert_eq!(zone(&state, star), Zone::Graveyard);
    settled(&mut state);
    assert_eq!(hand_len(&state, P0), 1, "drew a card");
}

#[test]
fn sphere_of_resistance_taxes_every_spell() {
    let mut state = islands();
    put(&mut state, P1, "Sphere of Resistance", Zone::Battlefield);
    let bolt = put(&mut state, P0, "Lightning Bolt", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::R], 0);
    assert!(!castable(&mut state, bolt));
    pool(&mut state, P0, &[], 1);
    cast(&mut state, bolt, &[Target::Player(P1)]);
    settled(&mut state);
    assert_eq!(state.players[1].life, 17);
}

#[test]
fn grafdiggers_cage_stops_reanimation_and_graveyard_casting() {
    let mut state = islands();
    put(&mut state, P1, "Grafdigger's Cage", Zone::Battlefield);
    let angler = put(&mut state, P0, "Gurmag Angler", Zone::Graveyard);
    let echo = put(&mut state, P0, "Echo of Eons", Zone::Graveyard);
    let reanimate = put(&mut state, P0, "Reanimate", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::B, ManaColor::U], 2);
    assert!(!castable(&mut state, echo), "no flashback from a graveyard");
    cast(&mut state, reanimate, &[Target::Object(angler)]);
    settled(&mut state);
    assert_eq!(zone(&state, angler), Zone::Graveyard);
}

#[test]
fn shadowspear_equips_and_strips_indestructible() {
    let mut state = islands();
    let spear = put(&mut state, P0, "Shadowspear", Zone::Battlefield);
    let elves = put(&mut state, P0, "Llanowar Elves", Zone::Battlefield);
    let bridge = put(&mut state, P1, "Razortide Bridge", Zone::Battlefield);
    pool(&mut state, P0, &[], 3);
    activate(&mut state, spear, 1, &[Target::Object(elves)]);
    settled(&mut state);
    assert_eq!(power_toughness(&state, elves), (2, 2));
    assert!(keyword(&state, elves, Keywords::TRAMPLE));
    assert!(keyword(&state, elves, Keywords::LIFELINK));
    assert!(keyword(&state, bridge, Keywords::INDESTRUCTIBLE));
    activate(&mut state, spear, 0, &[]);
    settled(&mut state);
    assert!(!keyword(&state, bridge, Keywords::INDESTRUCTIBLE));
}

#[test]
fn skateboard_taps_a_permanent_on_entry_and_grants_haste() {
    let mut state = islands();
    let angler = put(&mut state, P1, "Gurmag Angler", Zone::Battlefield);
    let elves = put(&mut state, P0, "Llanowar Elves", Zone::Battlefield);
    state.objects.get_mut(elves).summoning_sick = true;
    let board = put(&mut state, P0, "Skateboard", Zone::Hand);
    pool(&mut state, P0, &[], 2);
    cast(&mut state, board, &[]);
    settle_choosing(&mut state, angler);
    assert!(state.objects.get(angler).tapped);
    activate(&mut state, board, 0, &[Target::Object(elves)]);
    settled(&mut state);
    assert_eq!(power_toughness(&state, elves), (2, 1));
    assert!(keyword(&state, elves, Keywords::HASTE));
}

/// `caster`'s first main phase with Skateboard in hand. Their opponent
/// controls City of Brass and an Island. Returns Skateboard, the City and the
/// Island.
fn skateboard_game(caster: PlayerId) -> (GameState, ObjectId, ObjectId, ObjectId) {
    let mut state = islands();
    state.active_player = caster;
    state.priority_player = caster;
    let board = put(&mut state, caster, "Skateboard", Zone::Hand);
    let city = put(
        &mut state,
        caster.opponent(),
        "City of Brass",
        Zone::Battlefield,
    );
    let island = put(&mut state, caster.opponent(), "Island", Zone::Battlefield);
    (state, board, city, island)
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

/// The active player casts Skateboard, which enters. Its trigger may target
/// any permanent, tapped or not. It targets `target` and waits on the stack.
fn aim_skateboard(state: &mut GameState, board: ObjectId, target: ObjectId) {
    let caster = state.active_player;
    let target = Target::Object(target);
    pool(state, caster, &[], 1);
    assert!(castable(state, board));
    act_and_reload(state, Action::CastSpell(board));
    act_and_reload(state, Action::Pass);
    let Decision::ChooseTargets { legal_targets, .. } = act_and_reload(state, Action::Pass) else {
        panic!("Skateboard's trigger has a target");
    };
    let permanents: Vec<Target> = [P0, P1]
        .into_iter()
        .flat_map(|seat| state.players[seat.index()].battlefield.iter())
        .map(|&object| Target::Object(object))
        .collect();
    assert_eq!(legal_targets.len(), permanents.len(), "{legal_targets:?}");
    assert!(permanents
        .iter()
        .all(|object| legal_targets.contains(object)));
    act_and_reload(state, Action::ChooseTarget(target));
    let item = state.stack.last().expect("Skateboard's trigger");
    assert_eq!((item.source, item.controller), (board, caster));
    assert_eq!(item.kind, StackItemKind::TriggeredAbility);
    assert_eq!(item.targets, [target]);
    assert_eq!(state.stack.len(), 1);
}

/// The active player passes and their opponent taps the City for black mana,
/// which puts its trigger on the stack.
fn tap_city_for_mana(state: &mut GameState, city: ObjectId) {
    let owner = state.objects.get(city).controller;
    act_and_reload(state, Action::Pass);
    assert_eq!(state.priority_player, owner);
    act_and_reload(state, Action::ActivateManaAbilityChoice(city, ManaColor::B));
    assert!(state.objects.get(city).tapped);
}

/// Both players pass until the stack is empty. Returns how many of the City's
/// triggers were on the stack.
fn resolve_city_triggers(state: &mut GameState, city: ObjectId) -> usize {
    let owner = state.objects.get(city).controller;
    let mut triggers = Vec::new();
    for _ in 0..20 {
        let decision = next(state);
        assert!(
            matches!(decision, Decision::CastSpellOrPass { .. }),
            "{decision:?}"
        );
        for item in &state.stack {
            if item.source == city && !triggers.contains(&item.v4.stack_item_id) {
                assert_eq!(item.kind, StackItemKind::TriggeredAbility);
                assert_eq!(item.controller, owner);
                triggers.push(item.v4.stack_item_id);
            }
        }
        if state.stack.is_empty() {
            assert!(state.engine.pending_triggers.is_empty());
            return triggers.len();
        }
        act_and_reload(state, Action::Pass);
    }
    panic!("the stack never emptied");
}

/// Checks the City's taps and all damage this game: one tap, then the City's
/// 1 damage to its owner, who has `black` mana left.
fn assert_city_tapped_once(state: &GameState, city: ObjectId, black: u8) {
    let owner = state.objects.get(city).controller;
    let damage = CommittedEvent::Damage {
        source: city,
        target: Target::Player(owner),
        amount: 1,
    };
    assert_eq!(
        city_events(state, city),
        [CommittedEvent::Tap { object: city }, damage]
    );
    assert!(state.objects.get(city).tapped);
    assert_eq!(state.players[owner.index()].life, 19);
    assert_eq!(state.players[owner.opponent().index()].life, 20);
    assert_eq!(mana(state, owner, ManaColor::B), black);
}

/// The City's taps and all damage this game, in order.
fn city_events(state: &GameState, city: ObjectId) -> Vec<CommittedEvent> {
    let history = &state.engine.event_history;
    history
        .iter()
        .filter(|event| match event {
            CommittedEvent::Tap { object } => *object == city,
            CommittedEvent::Damage { .. } => true,
            _ => false,
        })
        .cloned()
        .collect()
}

#[test]
fn issue1490_skateboard_does_not_tap_a_tapped_city_again() {
    for caster in [P0, P1] {
        let (mut state, board, city, _) = skateboard_game(caster);
        tap_city_for_mana(&mut state, city);
        assert_eq!(resolve_city_triggers(&mut state, city), 1);
        assert_eq!(state.priority_player, caster);
        aim_skateboard(&mut state, board, city);
        assert_eq!(resolve_city_triggers(&mut state, city), 0);
        assert_city_tapped_once(&state, city, 1);
    }
}

#[test]
fn issue1490_skateboard_finds_the_city_tapped_in_response() {
    for caster in [P0, P1] {
        let (mut state, board, city, _) = skateboard_game(caster);
        aim_skateboard(&mut state, board, city);
        assert!(!state.objects.get(city).tapped);
        tap_city_for_mana(&mut state, city);
        assert_eq!(state.stack.len(), 2);
        assert_eq!(resolve_city_triggers(&mut state, city), 1);
        assert_city_tapped_once(&state, city, 1);
    }
}

#[test]
fn issue1490_skateboard_taps_an_untapped_city_once() {
    for caster in [P0, P1] {
        let (mut state, board, city, island) = skateboard_game(caster);
        aim_skateboard(&mut state, board, city);
        assert_eq!(resolve_city_triggers(&mut state, city), 1);
        assert_city_tapped_once(&state, city, 0);
        assert!(!state.objects.get(island).tapped, "only the target");
    }
}

#[test]
fn issue1490_skateboard_leaves_a_city_that_left_and_returned_untapped() {
    for caster in [P0, P1] {
        let (mut state, board, city, island) = skateboard_game(caster);
        aim_skateboard(&mut state, board, city);
        act_and_reload(&mut state, Action::Pass);
        let owner = caster.opponent();
        assert_eq!(state.priority_player, owner);
        let flicker = put(&mut state, owner, "Ghostly Flicker", Zone::Hand);
        pool(&mut state, owner, &[ManaColor::U], 2);
        cast(
            &mut state,
            flicker,
            &[Target::Object(city), Target::Object(island)],
        );
        assert_eq!(resolve_city_triggers(&mut state, city), 0);
        assert_eq!(zone(&state, city), Zone::Battlefield);
        assert_eq!(state.objects.get(city).zone_change_count, 2);
        assert!(!state.objects.get(city).tapped);
        assert!(city_events(&state, city).is_empty());
        assert_eq!(state.players[owner.index()].life, 20);
    }
}

#[test]
fn issue1490_skateboard_still_equips_after_targeting_a_tapped_city() {
    for caster in [P0, P1] {
        let (mut state, board, city, _) = skateboard_game(caster);
        let elves = put(&mut state, caster, "Llanowar Elves", Zone::Battlefield);
        state.objects.get_mut(elves).summoning_sick = true;
        aim_skateboard(&mut state, board, city);
        tap_city_for_mana(&mut state, city);
        assert_eq!(resolve_city_triggers(&mut state, city), 1);
        assert_eq!(zone(&state, board), Zone::Battlefield);
        assert_eq!(power_toughness(&state, elves), (1, 1));
        assert!(!keyword(&state, elves, Keywords::HASTE));

        pool(&mut state, caster, &[], 1);
        activate(&mut state, board, 0, &[Target::Object(elves)]);
        assert_eq!(resolve_city_triggers(&mut state, city), 0);
        let attached = state.objects.get(board).v4.attached_to;
        assert!(attached.is_some_and(|link| link.object == elves));
        assert_eq!(power_toughness(&state, elves), (2, 1));
        assert!(keyword(&state, elves, Keywords::HASTE));
        assert_city_tapped_once(&state, city, 1);
    }
}

#[test]
fn legion_extruder_deals_two_on_entry_and_makes_golems() {
    let mut state = islands();
    let star = put(&mut state, P0, "Chromatic Star", Zone::Battlefield);
    let extruder = put(&mut state, P0, "Legion Extruder", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::R], 1);
    cast(&mut state, extruder, &[]);
    settle_with(&mut state, |_, decision| match decision {
        Decision::ChooseTargets { .. } => Action::ChooseTarget(Target::Player(P1)),
        other => first_answer(other),
    });
    assert_eq!(state.players[1].life, 18);
    pool(&mut state, P0, &[], 2);
    activate(&mut state, extruder, 0, &[]);
    settle_choosing(&mut state, star);
    assert_eq!(zone(&state, star), Zone::Graveyard);
    assert_eq!(named(&state, P0, "Golem Token").len(), 1);
}

#[test]
fn goblin_engineer_entombs_an_artifact_and_returns_a_cheap_one() {
    let mut state = islands();
    let cage = put(&mut state, P0, "Grafdigger's Cage", Zone::Library);
    let engineer = put(&mut state, P0, "Goblin Engineer", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::R], 1);
    cast(&mut state, engineer, &[]);
    settle_searching_for(&mut state, cage);
    assert_eq!(zone(&state, cage), Zone::Graveyard);

    let mut state = islands();
    let engineer = put(&mut state, P0, "Goblin Engineer", Zone::Battlefield);
    let star = put(&mut state, P0, "Chromatic Star", Zone::Battlefield);
    let sphere = put(&mut state, P0, "Sphere of Resistance", Zone::Graveyard);
    let dreadnought = put(&mut state, P0, "Phyrexian Dreadnought", Zone::Graveyard);
    let guardian = put(&mut state, P0, "Memory Guardian", Zone::Graveyard);
    pool(&mut state, P0, &[ManaColor::R], 0);
    act(&mut state, Action::ActivateAbility(engineer, 0));
    settle_with(&mut state, |_, decision| match decision {
        Decision::ChooseTargets { legal_targets, .. } => {
            assert!(legal_targets.contains(&Target::Object(dreadnought)));
            assert!(
                !legal_targets.contains(&Target::Object(guardian)),
                "mana value 5"
            );
            Action::ChooseTarget(Target::Object(sphere))
        }
        Decision::ChooseCostTargets { candidates, .. } => {
            assert!(candidates.contains(&star));
            Action::ChooseCostTarget(star)
        }
        other => first_answer(other),
    });
    assert_eq!(zone(&state, star), Zone::Graveyard);
    assert_eq!(zone(&state, sphere), Zone::Battlefield);
}

#[test]
fn goblin_welder_swaps_an_artifact_with_one_in_its_graveyard() {
    let mut state = islands();
    let welder = put(&mut state, P0, "Goblin Welder", Zone::Battlefield);
    let sphere = put(&mut state, P1, "Sphere of Resistance", Zone::Battlefield);
    let cage = put(&mut state, P1, "Grafdigger's Cage", Zone::Graveyard);
    let mine = put(&mut state, P0, "Chromatic Star", Zone::Graveyard);
    act(&mut state, Action::ActivateAbility(welder, 0));
    choose_target(&mut state, Target::Object(sphere));
    match next(&mut state) {
        Decision::ChooseTargets { legal_targets, .. } => {
            assert!(
                !legal_targets.contains(&Target::Object(mine)),
                "that player's graveyard"
            );
            act(&mut state, Action::ChooseTarget(Target::Object(cage)));
        }
        other => panic!("{other:?}"),
    }
    settled(&mut state);
    assert_eq!(zone(&state, sphere), Zone::Graveyard);
    assert_eq!(zone(&state, cage), Zone::Battlefield);
    assert_eq!(state.objects.get(cage).controller, P1);
}

// ---- Creatures ------------------------------------------------------------------

#[test]
fn patchwork_automaton_grows_when_its_controller_casts_an_artifact() {
    let mut state = islands();
    let automaton = put(&mut state, P0, "Patchwork Automaton", Zone::Battlefield);
    let star = put(&mut state, P0, "Chromatic Star", Zone::Hand);
    let bolt = put(&mut state, P0, "Lightning Bolt", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::R], 1);
    cast(&mut state, bolt, &[Target::Player(P1)]);
    settled(&mut state);
    assert_eq!(
        power_toughness(&state, automaton),
        (1, 1),
        "not an artifact"
    );
    cast(&mut state, star, &[]);
    settled(&mut state);
    assert_eq!(power_toughness(&state, automaton), (2, 2));
}

#[test]
fn pinnacle_emissary_makes_a_drone_for_each_artifact_spell() {
    let mut state = islands();
    put(&mut state, P0, "Pinnacle Emissary", Zone::Battlefield);
    let star = put(&mut state, P0, "Chromatic Star", Zone::Hand);
    pool(&mut state, P0, &[], 1);
    cast(&mut state, star, &[]);
    settled(&mut state);
    let drones = named(&state, P0, "Drone Token");
    assert_eq!(drones.len(), 1);
    assert!(keyword(&state, drones[0], Keywords::FLYING));
    assert_eq!(power_toughness(&state, drones[0]), (1, 1));

    // Warp {U/R}: exiled at the beginning of the next end step.
    let mut state = islands();
    let emissary = put(&mut state, P0, "Pinnacle Emissary", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::R], 0);
    cast(&mut state, emissary, &[]);
    settle_with(&mut state, |_, decision| match decision {
        Decision::ChooseCastMode { options, .. } => {
            assert!(options.contains(&CastMode::Alternative));
            Action::ChooseCastMode(CastMode::Alternative)
        }
        other => first_answer(other),
    });
    assert_eq!(zone(&state, emissary), Zone::Battlefield);
    pass_until(&mut state, |state| state.active_player == P1);
    assert_eq!(zone(&state, emissary), Zone::Exile);
}

#[test]
fn kappa_cannoneer_improvises_and_grows_unblockable_as_artifacts_enter() {
    let mut state = islands();
    let stars: Vec<ObjectId> = (0..5)
        .map(|_| put(&mut state, P0, "Chromatic Star", Zone::Battlefield))
        .collect();
    let kappa = put(&mut state, P0, "Kappa Cannoneer", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::U], 0);
    cast(&mut state, kappa, &[]);
    settle_with(&mut state, |_, decision| match decision {
        Decision::ChooseCastMode { options, .. } => {
            assert!(options.contains(&CastMode::Alternative));
            Action::ChooseCastMode(CastMode::Alternative)
        }
        Decision::ChooseEffectTargets {
            legal_targets,
            can_finish: false,
            ..
        } => Action::ChooseEffectTarget(legal_targets[0]),
        other => first_answer(other),
    });
    assert_eq!(zone(&state, kappa), Zone::Battlefield);
    assert!(stars.iter().all(|&star| state.objects.get(star).tapped));
    assert_eq!(power_toughness(&state, kappa), (5, 5), "its own entry");
    assert!(keyword(&state, kappa, Keywords::CANT_BE_BLOCKED));
    let star = put(&mut state, P0, "Chromatic Star", Zone::Hand);
    pool(&mut state, P0, &[], 1);
    cast(&mut state, star, &[]);
    settled(&mut state);
    assert_eq!(power_toughness(&state, kappa), (6, 6));
}

/// Census games 24000 and 25049 (and four more): Mishra's Workshop's mana is
/// floating ("spend this mana only to cast artifact spells") when Kappa
/// Cannoneer is cast. Before `02da53195` the improvise selection could not
/// spend that mana, so improvise was offered with no answer. Each known
/// payable position must offer Kappa with improvise, enter the artifact
/// selection with a legal answer and finish the cast spending the Workshop
/// mana.
#[test]
fn kappa_cannoneer_improvise_with_workshop_mana_always_has_an_answer() {
    type Setup = (&'static [&'static str], &'static [&'static str]);
    // (permanents tapped for mana before the cast, untapped permanents):
    // census game 24000's board, census game 25049's, and a smaller one.
    let variants: [Setup; 3] = [
        (
            &["Mishra's Workshop", "Mountain", "Mountain"],
            &[
                "Island",
                "Thornspire Verge",
                "Chrome Mox",
                "Sword of the Meek",
            ],
        ),
        (&["Mishra's Workshop"], &["Island", "Mountain", "Sol Ring"]),
        (
            &["Mishra's Workshop", "Mountain", "Mountain"],
            &["Island", "Sword of the Meek"],
        ),
    ];
    for (tapped, untapped) in variants {
        let mut state = islands();
        let tapped: Vec<ObjectId> = tapped
            .iter()
            .map(|name| put(&mut state, P0, name, Zone::Battlefield))
            .collect();
        let untapped_ids: Vec<ObjectId> = untapped
            .iter()
            .map(|name| put(&mut state, P0, name, Zone::Battlefield))
            .collect();
        let artifacts: Vec<ObjectId> = untapped_ids
            .into_iter()
            .filter(|&object| {
                CARD_DEFS[state.objects.get(object).card_def as usize].has_type(CardType::Artifact)
            })
            .collect();
        let kappa = put(&mut state, P0, "Kappa Cannoneer", Zone::Hand);
        for source in tapped {
            priority(&mut state);
            act(&mut state, Action::ActivateManaAbility(source));
        }
        assert!(
            !state.players[0].restricted_mana_pool.is_empty(),
            "Workshop mana floats"
        );
        assert!(
            castable(&mut state, kappa),
            "{untapped:?}: Kappa is offered"
        );
        act(&mut state, Action::CastSpell(kappa));
        match next(&mut state) {
            Decision::ChooseCastMode { options, .. } => {
                assert!(options.contains(&CastMode::Alternative), "{untapped:?}");
                act(&mut state, Action::ChooseCastMode(CastMode::Alternative));
            }
            other => panic!("{untapped:?}: expected improvise to be offered, got {other:?}"),
        }
        let mut selected = 0;
        loop {
            match next(&mut state) {
                Decision::ChooseEffectTargets {
                    legal_targets,
                    can_finish,
                    ..
                } => {
                    assert!(
                        can_finish || !legal_targets.is_empty(),
                        "{untapped:?}: improvise offers no answer"
                    );
                    if let Some(&target) = legal_targets.first() {
                        assert!(
                            matches!(target, Target::Object(object) if artifacts.contains(&object)),
                            "{untapped:?}: improvise taps an artifact"
                        );
                        act(&mut state, Action::ChooseEffectTarget(target));
                        selected += 1;
                    } else {
                        act(&mut state, Action::FinishEffectSelection);
                    }
                }
                Decision::CastSpellOrPass { .. } => break,
                other => panic!("{untapped:?}: unexpected {other:?}"),
            }
        }
        assert!(selected > 0, "{untapped:?}: an artifact was improvised");
        assert!(
            state.players[0].restricted_mana_pool.is_empty(),
            "{untapped:?}: the Workshop mana paid"
        );
        settle_first(&mut state);
        assert_eq!(zone(&state, kappa), Zone::Battlefield, "{untapped:?}");
    }
}

#[test]
fn memory_guardian_costs_one_less_per_artifact() {
    let mut state = islands();
    for _ in 0..4 {
        put(&mut state, P0, "Chromatic Star", Zone::Battlefield);
    }
    let guardian = put(&mut state, P0, "Memory Guardian", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::U], 0);
    cast(&mut state, guardian, &[]);
    settled(&mut state);
    assert_eq!(zone(&state, guardian), Zone::Battlefield);
    assert!(keyword(&state, guardian, Keywords::FLYING));
}

#[test]
fn emry_mills_four_and_lets_an_artifact_be_cast_from_the_graveyard() {
    let mut state = islands();
    put(&mut state, P0, "Chromatic Star", Zone::Battlefield);
    put(&mut state, P0, "Chromatic Star", Zone::Battlefield);
    let emry = put(&mut state, P0, "Emry, Lurker of the Loch", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::U], 0);
    cast(&mut state, emry, &[]);
    // The milled cards' graveyard order is chosen.
    settle_first(&mut state);
    assert_eq!(zone(&state, emry), Zone::Battlefield);
    assert_eq!(library_len(&state, P0), 16, "milled four");

    let mut state = islands();
    let emry = put(
        &mut state,
        P0,
        "Emry, Lurker of the Loch",
        Zone::Battlefield,
    );
    let star = put(&mut state, P0, "Chromatic Star", Zone::Graveyard);
    pool(&mut state, P0, &[], 1);
    assert!(!castable(&mut state, star));
    activate(&mut state, emry, 0, &[Target::Object(star)]);
    settled(&mut state);
    cast(&mut state, star, &[]);
    settled(&mut state);
    assert_eq!(zone(&state, star), Zone::Battlefield);
}

#[test]
fn curie_becomes_a_copy_and_draws_its_base_power_on_combat_damage() {
    let mut state = islands();
    let curie = put(
        &mut state,
        P0,
        "Curie, Emergent Intelligence",
        Zone::Battlefield,
    );
    let dreadnought = put(&mut state, P0, "Phyrexian Dreadnought", Zone::Battlefield);
    pool(&mut state, P0, &[ManaColor::U], 1);
    activate(&mut state, curie, 0, &[]);
    settle_choosing(&mut state, dreadnought);
    assert_eq!(zone(&state, dreadnought), Zone::Exile);
    assert_eq!(power_toughness(&state, curie), (12, 12));
    assert!(keyword(&state, curie, Keywords::TRAMPLE));
    attack_with(&mut state, vec![curie]);
    assert_eq!(state.players[1].life, 8);
    assert_eq!(hand_len(&state, P0), 12, "drew its base power");
}

#[test]
fn legacy_curie_combat_trigger_restores_and_orders_each_draw() {
    let mut state = game(&["Island"; 4]);
    let jace = put(&mut state, P0, "Jace, Wielder of Mysteries", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::U; 3], 1);
    cast(&mut state, jace, &[]);
    settled(&mut state);
    let curie = put(
        &mut state,
        P0,
        "Curie, Emergent Intelligence",
        Zone::Battlefield,
    );
    let donor = put(&mut state, P0, "Phyrexian Dragon Engine", Zone::Battlefield);
    pass_until(&mut state, |state| state.step == Step::DeclareAttackers);
    act(&mut state, Action::DeclareAttackers(vec![curie]));
    pass_until(&mut state, |state| {
        state.stack.last().is_some_and(|row| row.source == curie)
    });
    assert_eq!(engine::effective_base_power(&state, curie), Some(1));

    // Before eb0501f77 this very combat queued CurieDrawV1 with the base
    // power at damage time, without a CurieCombat journal. Restore its wire
    // shape on the stack and let priority and resolution run normally.
    let mut save = serde_json::to_value(&state).unwrap();
    let trigger = &mut save["stack"].as_array_mut().unwrap().last_mut().unwrap()["inline_effect"]
        ["StandardV1"]["EternalV1"]["E7aV1"];
    assert!(trigger.get("CurieDrawBoundV1").is_some());
    *trigger = serde_json::json!({"CurieDrawV1": {"fallback": 1}});
    for log in ["event_history", "event_log"] {
        save["engine"][log].as_array_mut().unwrap().retain(|event| {
            event["EternalOwnedDrawV1"]["journal"]
                .get("CurieCombat")
                .is_none()
        });
    }
    let mut state: GameState = serde_json::from_value(save).unwrap();
    // Change the live base power while the released trigger is on the stack.
    pool(&mut state, P0, &[ManaColor::U], 1);
    activate(&mut state, curie, 0, &[]);
    pass_until(&mut state, |state| {
        state.stack.len() == 1
            && zone(state, donor) == Zone::Exile
            && engine::effective_base_power(state, curie) == Some(2)
    });
    let mut departed: GameState =
        serde_json::from_slice(&serde_json::to_vec(&state).unwrap()).unwrap();
    let bounce = put(&mut departed, P0, "Echoing Truth", Zone::Hand);
    pool(&mut departed, P0, &[ManaColor::U], 1);
    cast(&mut departed, bounce, &[Target::Object(curie)]);
    pass_until(&mut departed, |state| zone(state, curie) == Zone::Hand);
    put(&mut departed, P1, "Hullbreacher", Zone::Battlefield);
    let thug = put(&mut departed, P0, "Golgari Thug", Zone::Graveyard);
    assert!(
        matches!(settle(&mut departed), Some(Decision::ChooseEffectTargets { legal_targets, .. }) if legal_targets == [Target::Object(thug)])
    );
    act(
        &mut departed,
        Action::ChooseEffectTarget(Target::Object(thug)),
    );
    settled(&mut departed);
    assert_eq!(zone(&departed, thug), Zone::Hand);
    assert!(
        named(&departed, P1, "Treasure Token").is_empty(),
        "the fallback of one was spent on dredge"
    );

    put(&mut state, P1, "Hullbreacher", Zone::Battlefield);
    let thug = put(&mut state, P0, "Golgari Thug", Zone::Graveyard);
    assert!(
        matches!(settle(&mut state), Some(Decision::ChooseEffectTargets { source, legal_targets, .. })
        if source == curie && legal_targets == [Target::Object(thug)])
    );
    act(&mut state, Action::ChooseEffectTarget(Target::Object(thug)));
    let choice = settle(&mut state).expect("second draw after dredging the last four");
    assert_eq!(zone(&state, thug), Zone::Hand);
    assert!(
        matches!(&choice, Decision::ChooseEffectTargets { source, legal_targets, .. }
        if *source == curie && legal_targets == &[Target::Object(jace)])
    );
    let mut win: GameState = serde_json::from_slice(&serde_json::to_vec(&state).unwrap()).unwrap();
    assert_eq!(next(&mut win), choice);
    act(&mut win, Action::ChooseEffectTarget(Target::Object(jace)));
    assert!(matches!(
        next(&mut win),
        Decision::GameOver { winner: Some(P0) }
    ));
    act(&mut state, Action::FinishEffectSelection);
    settled(&mut state);
    assert_eq!(named(&state, P1, "Treasure Token").len(), 1);
}

#[test]
fn curie_draw_uses_departure_base_power_and_replacement_attempts_both_seats() {
    use mtg_kernel::event::CommittedEvent;
    use mtg_kernel::state::StackItemKind;

    for actor in [P0, P1] {
        let opponent = actor.opponent();
        let mut state = islands();
        state.active_player = actor;
        state.priority_player = actor;
        let jace = put(&mut state, actor, "Jace, Wielder of Mysteries", Zone::Hand);
        pool(&mut state, actor, &[ManaColor::U; 3], 1);
        cast(&mut state, jace, &[]);
        settled(&mut state);
        assert_eq!(zone(&state, jace), Zone::Battlefield);
        assert_eq!(mtg_kernel::planeswalker_v1::loyalty(&state, jace), Some(4));
        let curie = put(
            &mut state,
            actor,
            "Curie, Emergent Intelligence",
            Zone::Battlefield,
        );
        let donor = put(
            &mut state,
            actor,
            "Phyrexian Dreadnought",
            Zone::Battlefield,
        );
        let other = put(
            &mut state,
            opponent,
            "Phyrexian Dreadnought",
            Zone::Battlefield,
        );
        let bounce = put(&mut state, actor, "Echoing Truth", Zone::Hand);
        pass_until(&mut state, |state| state.step == Step::DeclareAttackers);
        act(&mut state, Action::DeclareAttackers(vec![curie]));
        pass_until(&mut state, |state| {
            state.stack.last().is_some_and(|row| {
                row.source == curie && row.kind == StackItemKind::TriggeredAbility
            })
        });
        assert_eq!(state.players[opponent.index()].life, 19);
        let combat_at = state
            .engine
            .event_history
            .iter()
            .position(|event| {
                matches!(event,
            CommittedEvent::CombatDamageToPlayer { source, player, amount: 1, .. }
            if *source == curie && *player == opponent)
            })
            .unwrap();
        let trigger = state.stack.last().unwrap().v4.stack_item_id;

        pool(&mut state, actor, &[ManaColor::U], 1);
        activate(&mut state, curie, 0, &[]);
        // The only controlled legal material is selected and exiled by the
        // native cost owner without asking for a redundant choice.
        assert!(matches!(next(&mut state), Decision::CastSpellOrPass {
            player, .. } if player == actor));
        assert_eq!(zone(&state, donor), Zone::Exile);
        pass_until(&mut state, |state| {
            state.stack.len() == 1
                && state.objects.get(curie).card_def == id("Phyrexian Dreadnought")
        });
        assert_eq!(zone(&state, donor), Zone::Exile);
        assert_eq!(state.stack[0].v4.stack_item_id, trigger);
        state.objects.get_mut(curie).counters.plus1_plus1 = 1;
        assert_eq!(power_toughness(&state, curie), (13, 13));
        assert_eq!(engine::effective_base_power(&state, curie), Some(12));

        pool(&mut state, actor, &[ManaColor::U], 1);
        cast(&mut state, bounce, &[Target::Object(other)]);
        pass_until(&mut state, |state| {
            zone(state, curie) == Zone::Hand && zone(state, other) == Zone::Hand
        });
        assert_eq!(
            state.objects.get(curie).card_def,
            id("Curie, Emergent Intelligence")
        );
        assert_eq!(state.stack.last().unwrap().v4.stack_item_id, trigger);
        let departures = state
            .engine
            .event_history
            .iter()
            .skip(combat_at + 1)
            .filter_map(|event| match event {
                CommittedEvent::ZoneChange {
                    object,
                    from: Zone::Battlefield,
                    to: Zone::Hand,
                    ..
                } if [other, curie].contains(object) => Some(*object),
                _ => None,
            })
            .collect::<Vec<_>>();
        assert_eq!(departures, [other, curie]);

        let before = hand_len(&state, actor);
        let mut ordinary: GameState =
            serde_json::from_slice(&serde_json::to_vec(&state).unwrap()).unwrap();
        settled(&mut ordinary);
        assert_eq!(hand_len(&ordinary, actor), before + 12);

        put(&mut state, opponent, "Hullbreacher", Zone::Battlefield);
        let thug = put(&mut state, actor, "Golgari Thug", Zone::Graveyard);
        let library = state.players[actor.index()].library.clone();
        let before_replacements = serde_json::to_vec(&state).unwrap();
        let choice = settle(&mut state).expect("Curie's first actual draw replacement");
        assert!(matches!(&choice, Decision::ChooseEffectTargets {
            player, source, legal_targets, can_finish: true, .. }
            if *player == actor && *source == curie && legal_targets.as_slice() == [Target::Object(thug)]));
        let saved = serde_json::to_vec(&state).unwrap();
        let mut restored: GameState = serde_json::from_slice(&saved).unwrap();
        assert_eq!(next(&mut restored), choice);

        let mut wrong_count = serde_json::to_value(&state).unwrap();
        let count = wrong_count["engine"]["event_history"]
            .as_array_mut()
            .unwrap()
            .iter_mut()
            .find_map(|event| {
                event
                    .get_mut("EternalOwnedDrawV1")?
                    .get_mut("journal")?
                    .get_mut("Started")?
                    .get_mut("total")
            })
            .unwrap();
        assert_eq!(count.as_u64(), Some(12));
        *count = serde_json::json!(13);
        let wrong_count: GameState = serde_json::from_value(wrong_count).unwrap();
        assert!(mtg_kernel::effect::validate_pending_effect_choice(&wrong_count).is_err());

        let mut wrong_lki = serde_json::to_value(&state).unwrap();
        let power = wrong_lki["engine"]["event_history"]
            .as_array_mut()
            .unwrap()
            .iter_mut()
            .find_map(|event| {
                event
                    .get_mut("EternalOwnedDrawV1")?
                    .get_mut("journal")?
                    .get_mut("CurieDeparture")?
                    .get_mut("power")
            })
            .unwrap();
        assert_eq!(power.as_u64(), Some(12));
        *power = serde_json::json!(13);
        let wrong_lki: GameState = serde_json::from_value(wrong_lki).unwrap();
        assert!(mtg_kernel::effect::validate_pending_effect_choice(&wrong_lki).is_err());

        // The genuine count capture remains after removing the active draw
        // start. Restoring the original root cannot start Curie's draws again.
        let mut rewind = serde_json::to_value(&state).unwrap();
        rewind
            .as_object_mut()
            .unwrap()
            .remove("eternal_owned_draw_progress_v1")
            .unwrap();
        let history = rewind["engine"]["event_history"].as_array_mut().unwrap();
        let started_at = history
            .iter()
            .position(|event| {
                event["EternalOwnedDrawV1"]["journal"]
                    .get("Started")
                    .is_some()
            })
            .unwrap();
        history.remove(started_at);
        let pending = &mut rewind["engine"]["pending_effect"];
        let root = pending["resolving_item"]["inline_effect"].clone();
        pending["frames"] = serde_json::json!([{"Program":{"op":root,"path":[]}}]);
        pending["choice"] = serde_json::Value::Null;
        pending["answered_choice_guard"] = serde_json::Value::Null;
        let rewind: GameState = serde_json::from_value(rewind).unwrap();
        assert!(mtg_kernel::effect::validate_pending_effect_choice(&rewind).is_err());

        act(
            &mut restored,
            Action::ChooseEffectTarget(Target::Object(thug)),
        );
        settled(&mut restored);
        assert_eq!(zone(&restored, thug), Zone::Hand);
        assert_eq!(restored.players[actor.index()].library, library[4..]);
        assert_eq!(named(&restored, opponent, "Treasure Token").len(), 11);

        let mut declined: GameState = serde_json::from_slice(&saved).unwrap();
        settle_with(&mut declined, |_, decision| {
            assert!(matches!(decision, Decision::ChooseEffectTargets {
                player, source, can_finish: true, .. } if player == actor && source == curie));
            Action::FinishEffectSelection
        });
        assert_eq!(zone(&declined, thug), Zone::Graveyard);
        assert_eq!(declined.players[actor.index()].library, library);
        assert_eq!(named(&declined, opponent, "Treasure Token").len(), 12);

        // Reuse the paid combat and departure, with an empty library at
        // resolution and both continuous draw replacements active.
        let mut terminal: GameState = serde_json::from_slice(&before_replacements).unwrap();
        let library = terminal.players[actor.index()].library.clone();
        mtg_kernel::event::propose_and_commit_batch(
            &mut terminal,
            library
                .into_iter()
                .map(|card| mtg_kernel::event::ProposedEvent::zone_change(card, Zone::Exile))
                .collect(),
        );
        assert_eq!(zone(&terminal, jace), Zone::Battlefield);
        assert_eq!(
            mtg_kernel::planeswalker_v1::loyalty(&terminal, jace),
            Some(4)
        );
        let prompt = settle(&mut terminal).expect("Curie chooses Jace or Hullbreacher");
        assert!(matches!(&prompt, Decision::ChooseEffectTargets {
            player, source, legal_targets, can_finish: true, .. }
            if *player == actor && *source == curie && legal_targets.as_slice() == [Target::Object(jace)]));
        terminal = serde_json::from_slice(&serde_json::to_vec(&terminal).unwrap()).unwrap();
        assert_eq!(next(&mut terminal), prompt);
        act(
            &mut terminal,
            Action::ChooseEffectTarget(Target::Object(jace)),
        );
        assert!(
            matches!(next(&mut terminal), Decision::GameOver { winner: Some(player) } if player == actor)
        );
        assert!(named(&terminal, opponent, "Treasure Token").is_empty());
    }
}

#[test]
fn phyrexian_dreadnought_is_sacrificed_unless_twelve_power_is() {
    let mut state = islands();
    let dreadnought = put(&mut state, P0, "Phyrexian Dreadnought", Zone::Hand);
    pool(&mut state, P0, &[], 1);
    cast(&mut state, dreadnought, &[]);
    settle_first(&mut state);
    assert_eq!(zone(&state, dreadnought), Zone::Graveyard);

    let mut state = islands();
    let anglers: Vec<ObjectId> = (0..3)
        .map(|_| put(&mut state, P0, "Gurmag Angler", Zone::Battlefield))
        .collect();
    let dreadnought = put(&mut state, P0, "Phyrexian Dreadnought", Zone::Hand);
    pool(&mut state, P0, &[], 1);
    cast(&mut state, dreadnought, &[]);
    settle_with(&mut state, |_, decision| match decision {
        Decision::ChooseEffectTargets { legal_targets, .. } => match anglers
            .iter()
            .find(|&&angler| legal_targets.contains(&Target::Object(angler)))
        {
            Some(&angler) => Action::ChooseEffectTarget(Target::Object(angler)),
            None => Action::FinishEffectSelection,
        },
        other => first_answer(other),
    });
    assert_eq!(zone(&state, dreadnought), Zone::Battlefield);
    assert!(anglers
        .iter()
        .all(|&angler| zone(&state, angler) == Zone::Graveyard));
}

#[test]
fn phyrexian_dragon_engine_rummages_when_unearthed() {
    let mut state = islands();
    let engine_card = put(&mut state, P0, "Phyrexian Dragon Engine", Zone::Graveyard);
    let held = put(&mut state, P0, "Lightning Bolt", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::R, ManaColor::R], 3);
    activate(&mut state, engine_card, 0, &[]);
    settle_with(&mut state, |_, decision| match decision {
        Decision::ChooseEffectOption { option_count, .. } => {
            assert_eq!(option_count, 2, "discard and draw, or not");
            Action::ChooseEffectOption(0)
        }
        other => first_answer(other),
    });
    assert_eq!(zone(&state, engine_card), Zone::Battlefield);
    assert_eq!(zone(&state, held), Zone::Graveyard);
    assert_eq!(hand_len(&state, P0), 3);
    assert!(keyword(&state, engine_card, Keywords::DOUBLE_STRIKE));
    pass_until(&mut state, |state| state.active_player == P1);
    assert_eq!(zone(&state, engine_card), Zone::Exile, "unearth");
}

#[test]
fn unearth_exiles_at_the_first_end_step_through_dress_down() {
    let mut state = islands();
    let dragon = put(&mut state, P0, "Phyrexian Dragon Engine", Zone::Graveyard);
    let dress = put(&mut state, P1, "Dress Down", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::R, ManaColor::R], 3);
    pool(&mut state, P1, &[ManaColor::U], 1);
    activate(&mut state, dragon, 0, &[]);
    settle_first(&mut state);
    assert_eq!(zone(&state, dragon), Zone::Battlefield);
    assert!(keyword(&state, dragon, Keywords::DOUBLE_STRIKE));

    pass_until(&mut state, |state| state.priority_player == P1);
    cast(&mut state, dress, &[]);
    settled(&mut state);
    assert_eq!(zone(&state, dress), Zone::Battlefield);
    assert!(!keyword(&state, dragon, Keywords::DOUBLE_STRIKE));

    pass_until(&mut state, |state| state.step == Step::End);
    assert_eq!(
        state
            .stack
            .iter()
            .filter(|item| item.source == dragon)
            .count(),
        1,
        "Unearth triggers once while Dress Down is still on the battlefield"
    );
    assert_eq!(zone(&state, dress), Zone::Battlefield);
    pass_until(&mut state, |state| state.active_player == P1);
    assert_eq!(zone(&state, dragon), Zone::Exile);
    assert_eq!(zone(&state, dress), Zone::Graveyard);
}

#[test]
fn abhorrent_oculus_exiles_six_and_manifests_dread_each_opponent_upkeep() {
    let mut state = islands();
    let fodder: Vec<ObjectId> = (0..6)
        .map(|_| put(&mut state, P0, "Island", Zone::Graveyard))
        .collect();
    let oculus = put(&mut state, P0, "Abhorrent Oculus", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::U], 2);
    cast(&mut state, oculus, &[]);
    settle_first(&mut state);
    assert_eq!(zone(&state, oculus), Zone::Battlefield);
    assert!(fodder.iter().all(|&card| zone(&state, card) == Zone::Exile));
    assert!(keyword(&state, oculus, Keywords::FLYING));
    pass_until(&mut state, |state| {
        state.active_player == P1 && state.step == Step::Main1
    });
    let face_down: Vec<ObjectId> = state.players[0]
        .battlefield
        .iter()
        .copied()
        .filter(|&object| state.objects.get(object).v4.face_down_v1.is_some())
        .collect();
    assert_eq!(face_down.len(), 1, "manifested one");
    assert_eq!(power_toughness(&state, face_down[0]), (2, 2));
    assert_eq!(state.players[0].graveyard.len(), 1, "the other card");
    assert_eq!(library_len(&state, P0), 18);
}

#[test]
fn abhorrent_oculus_escape_requires_nine_distinct_graveyard_cards() {
    for (order, first_count) in [(0, 6usize), (1, 3usize)] {
        let mut state = islands();
        put(&mut state, P0, "Underworld Breach", Zone::Battlefield);
        let oculus = put(&mut state, P0, "Abhorrent Oculus", Zone::Graveyard);
        let mut fodder: Vec<_> = (0..8)
            .map(|_| put(&mut state, P0, "Island", Zone::Graveyard))
            .collect();
        pool(&mut state, P0, &[ManaColor::U], 2);
        assert!(!castable(&mut state, oculus));
        fodder.push(put(&mut state, P0, "Island", Zone::Graveyard));
        cast(&mut state, oculus, &[]);
        assert!(matches!(
            next(&mut state),
            Decision::ChooseEffectOption {
                option_count: 2,
                ..
            }
        ));
        act(&mut state, Action::ChooseEffectOption(order));
        for (i, &id) in fodder.iter().enumerate() {
            let expected = if i < first_count {
                first_count - i
            } else {
                9 - i
            };
            assert!(
                matches!(next(&mut state), Decision::ChooseCostTargets { candidates, remaining, .. }
                if usize::from(remaining) == expected && candidates.contains(&id) && !candidates.contains(&oculus))
            );
            if i == first_count {
                let before = state.clone();
                assert!(engine::step(&mut state, Action::ChooseCostTarget(fodder[0])).is_err());
                assert_eq!(state, before);
            }
            act(&mut state, Action::ChooseCostTarget(id));
        }
        assert!(matches!(next(&mut state), Decision::CastSpellOrPass { .. }));
        assert_eq!(state.stack.last().unwrap().v4.paid_cost_refs.len(), 9);
        settle_first(&mut state);
        assert_eq!(zone(&state, oculus), Zone::Battlefield);
        assert!(fodder.iter().all(|&id| zone(&state, id) == Zone::Exile));
    }
}

#[test]
fn abhorrent_oculus_retrace_can_exile_the_land_discarded_to_six() {
    let mut state = islands();
    put(&mut state, P0, "Six", Zone::Battlefield);
    let oculus = put(&mut state, P0, "Abhorrent Oculus", Zone::Graveyard);
    let fodder: Vec<_> = (0..5)
        .map(|_| put(&mut state, P0, "Island", Zone::Graveyard))
        .collect();
    pool(&mut state, P0, &[ManaColor::U], 2);
    assert!(!castable(&mut state, oculus));
    let land = put(&mut state, P0, "Island", Zone::Hand);
    cast(&mut state, oculus, &[]);
    assert!(
        matches!(next(&mut state), Decision::ChooseCostTargets { candidates, .. } if candidates == [land])
    );
    act(&mut state, Action::ChooseCostTarget(land));
    let mut restored: GameState =
        serde_json::from_value(serde_json::to_value(&state).unwrap()).unwrap();
    for game in [&mut state, &mut restored] {
        for id in std::iter::once(land).chain(fodder.iter().copied()) {
            assert!(
                matches!(next(game), Decision::ChooseCostTargets { candidates, .. } if candidates.contains(&id))
            );
            act(game, Action::ChooseCostTarget(id));
        }
        assert!(matches!(next(game), Decision::CastSpellOrPass { .. }));
        let paid_land: Vec<_> = game
            .stack
            .last()
            .unwrap()
            .v4
            .paid_cost_refs
            .iter()
            .filter(|r| r.object == land)
            .map(|r| (r.zone, r.zone_change_count))
            .collect();
        assert_eq!(paid_land, [(Zone::Graveyard, 1), (Zone::Exile, 2)]);
        settle_first(game);
        assert_eq!(zone(game, oculus), Zone::Battlefield);
    }
    assert_eq!(state, restored);
}

#[test]
fn archon_of_cruelty_punishes_the_opponent_as_it_enters() {
    let mut state = islands();
    let elves = put(&mut state, P1, "Llanowar Elves", Zone::Battlefield);
    let held = put(&mut state, P1, "Lightning Bolt", Zone::Hand);
    let archon = put(&mut state, P0, "Archon of Cruelty", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::B, ManaColor::B], 6);
    cast(&mut state, archon, &[]);
    settle_first(&mut state);
    assert_eq!(zone(&state, archon), Zone::Battlefield);
    assert_eq!(zone(&state, elves), Zone::Graveyard);
    assert_eq!(zone(&state, held), Zone::Graveyard);
    assert_eq!(state.players[1].life, 17);
    assert_eq!(state.players[0].life, 23);
    assert_eq!(hand_len(&state, P0), 1);
}

#[test]
fn archon_of_cruelty_draw_waits_for_a_first_draw_miracle_between_discard_and_life() {
    // The opponent's discard is done; P0's draw finds Metamorphosis Fanatic
    // as their first draw this turn and waits for its reveal (702.94a) with
    // the life gain still to come. A dredger P0 declines routes the same
    // draw through its replacement choice.
    for (dredger, reveal) in [(false, 0), (false, 1), (true, 0)] {
        let mut state = islands();
        let elves = put(&mut state, P1, "Llanowar Elves", Zone::Battlefield);
        let held = put(&mut state, P1, "Lightning Bolt", Zone::Hand);
        if dredger {
            put(&mut state, P0, "Stinkweed Imp", Zone::Graveyard);
        }
        let fanatic = put(&mut state, P0, "Metamorphosis Fanatic", Zone::Library);
        let archon = put(&mut state, P0, "Archon of Cruelty", Zone::Hand);
        pool(&mut state, P0, &[ManaColor::B, ManaColor::B], 6);
        cast(&mut state, archon, &[]);
        let mut reveals = 0;
        settle_with(&mut state, |s, decision| match decision {
            Decision::ChooseEffectOption {
                player: P0,
                source,
                option_count: 2,
            } if source == fanatic && reveals == 0 => {
                reveals += 1;
                assert!(hand_contains(s, P0, fanatic));
                assert_eq!(
                    zone(s, held),
                    Zone::Graveyard,
                    "the opponent discarded first"
                );
                assert_eq!(s.players[1].life, 17);
                assert_eq!(s.players[0].life, 20, "the life gain comes after the draw");
                assert!(s.engine.pending_effect.is_some());
                Action::ChooseEffectOption(reveal)
            }
            Decision::ChooseEffectOption { .. } => Action::ChooseEffectOption(1),
            other => first_answer(other),
        });
        assert_eq!(reveals, 1);
        assert!(state.engine.halted.is_none());
        assert_eq!(zone(&state, archon), Zone::Battlefield);
        assert_eq!(zone(&state, elves), Zone::Graveyard);
        assert_eq!(zone(&state, fanatic), Zone::Hand);
        assert_eq!(state.players[1].life, 17);
        assert_eq!(state.players[0].life, 23);
    }
}

/// Archon of Cruelty's trigger with Stinkweed Imp in P0's graveyard and two
/// cards in P1's hand, after its trigger is cast and settled.
struct ArchonDredgeLine {
    settled: GameState,
    /// P1's discard waits inside the resolution, before P0's draw.
    discarding: GameState,
    /// P0's dredge is offered at the draw.
    offered: GameState,
    /// The declined dredge's draw found Metamorphosis Fanatic, P0's first
    /// draw this turn, and stops for its reveal before the life gain.
    revealing: Option<GameState>,
    imp: ObjectId,
    fanatic: ObjectId,
}

/// Plays Archon of Cruelty through its trigger: P1's discard, then P0's
/// dredge, taken when `take`, otherwise declined.
fn archon_dredge_line(take: bool) -> ArchonDredgeLine {
    let mut state = islands();
    put(&mut state, P1, "Llanowar Elves", Zone::Battlefield);
    put(&mut state, P1, "Lightning Bolt", Zone::Hand);
    put(&mut state, P1, "Lightning Bolt", Zone::Hand);
    let imp = put(&mut state, P0, "Stinkweed Imp", Zone::Graveyard);
    let fanatic = put(&mut state, P0, "Metamorphosis Fanatic", Zone::Library);
    let archon = put(&mut state, P0, "Archon of Cruelty", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::B, ManaColor::B], 6);
    cast(&mut state, archon, &[]);
    let (mut discarding, mut offered, mut revealing) = (None, None, None);
    settle_with(&mut state, |s, decision| match decision {
        Decision::Discard { player: P1, .. } => {
            discarding.get_or_insert_with(|| s.clone());
            first_answer(decision)
        }
        Decision::ChooseEffectTargets {
            player: P0,
            selected_count: 0,
            ref legal_targets,
            ..
        } if *legal_targets == [Target::Object(imp)] => {
            offered.get_or_insert_with(|| s.clone());
            if take {
                Action::ChooseEffectTarget(Target::Object(imp))
            } else {
                Action::FinishEffectSelection
            }
        }
        Decision::ChooseEffectOption { source, .. } if source == fanatic => {
            revealing.get_or_insert_with(|| s.clone());
            Action::ChooseEffectOption(1)
        }
        other => first_answer(other),
    });
    assert!(state.engine.halted.is_none());
    ArchonDredgeLine {
        settled: state,
        discarding: discarding.expect("P1's discard waits inside the resolution"),
        offered: offered.expect("P0's dredge is offered at the draw"),
        revealing,
        imp,
        fanatic,
    }
}

/// `base` with the resolution stage of `staged` restored over it: its
/// choice, frames and answered guard, and no waiting discard.
fn with_draw_stage(base: &GameState, staged: &GameState) -> GameState {
    let mut forged = base.clone();
    forged.engine.pending_discard = None;
    let stage = staged.engine.pending_effect.as_ref().unwrap();
    let pending = forged.engine.pending_effect.as_mut().unwrap();
    pending.choice = stage.choice.clone();
    pending.frames = stage.frames.clone();
    pending.answered_choice_guard = stage.answered_choice_guard.clone();
    forged
}

/// The validator refuses `forged` naming `reason`; `step` refuses `action`
/// and leaves the state unchanged; advancing halts.
fn assert_refused(forged: &GameState, action: Action, reason: &str) {
    let error = mtg_kernel::effect::validate_pending_effect_choice(forged).unwrap_err();
    assert!(error.contains(reason), "{error}");
    let mut stepped = forged.clone();
    let before = stepped.state_hash();
    assert!(engine::step(&mut stepped, action).is_err());
    assert_eq!(stepped.state_hash(), before);
    let mut advanced = forged.clone();
    assert!(matches!(
        engine::advance_until_decision(&mut advanced),
        Decision::Halted { .. }
    ));
}

#[test]
fn archon_of_cruelty_takes_a_dredge_at_its_draw_between_discard_and_life() {
    let line = archon_dredge_line(true);
    let state = &line.settled;
    assert!(line.revealing.is_none(), "the dredge replaced the draw");
    assert!(hand_contains(state, P0, line.imp));
    assert_eq!(zone(state, line.fanatic), Zone::Graveyard, "milled");
    assert_eq!(state.players[0].draws_this_turn, 0);
    assert_eq!(state.players[1].hand.len(), 1, "the opponent discarded one");
    assert_eq!(state.players[1].life, 17);
    assert_eq!(state.players[0].life, 23);
}

#[test]
fn archon_of_cruelty_refuses_a_restored_dredge_before_its_discard_or_after_its_draw() {
    // The offer is this resolution's receipt that its draw was reached, the
    // sacrifice, discard and life loss done; its answer spends it. A
    // restored dredge, open or answered, staged while P1's discard still
    // waits, or again at the reveal after the draw was made, is refused.
    let line = archon_dredge_line(false);
    let revealing = line
        .revealing
        .expect("the declined dredge's draw is a miracle");
    mtg_kernel::effect::validate_pending_effect_choice(&line.offered).unwrap();
    let mut answered = line.offered.clone();
    act(&mut answered, Action::FinishEffectSelection);
    mtg_kernel::effect::validate_pending_effect_choice(&answered).unwrap();
    mtg_kernel::effect::validate_pending_effect_choice(&revealing).unwrap();
    for staged in [&line.offered, &answered] {
        assert_refused(
            &with_draw_stage(&line.discarding, staged),
            Action::FinishEffectSelection,
            "was not offered by this resolution",
        );
        assert_refused(
            &with_draw_stage(&revealing, staged),
            Action::ChooseEffectOption(1),
            "was already answered",
        );
    }
}

#[test]
fn griselbrand_pays_seven_life_to_draw_seven() {
    let mut state = islands();
    let griselbrand = put(&mut state, P0, "Griselbrand", Zone::Battlefield);
    activate(&mut state, griselbrand, 0, &[]);
    settled(&mut state);
    assert_eq!(state.players[0].life, 13);
    assert_eq!(hand_len(&state, P0), 7);
}

// ---- Reanimation ----------------------------------------------------------------

#[test]
fn reanimate_takes_a_creature_from_any_graveyard_for_its_mana_value_in_life() {
    let mut state = islands();
    let angler = put(&mut state, P1, "Gurmag Angler", Zone::Graveyard);
    let reanimate = put(&mut state, P0, "Reanimate", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::B], 0);
    cast(&mut state, reanimate, &[Target::Object(angler)]);
    settled(&mut state);
    assert_eq!(zone(&state, angler), Zone::Battlefield);
    assert_eq!(state.objects.get(angler).controller, P0);
    assert_eq!(state.players[0].life, 13);
}

#[test]
fn animate_dead_returns_a_creature_weakened_and_takes_it_when_it_leaves() {
    let mut state = islands();
    let angler = put(&mut state, P1, "Gurmag Angler", Zone::Graveyard);
    let animate = put(&mut state, P0, "Animate Dead", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::B], 1);
    cast(&mut state, animate, &[Target::Object(angler)]);
    settled(&mut state);
    assert_eq!(zone(&state, animate), Zone::Battlefield);
    assert_eq!(zone(&state, angler), Zone::Battlefield);
    assert_eq!(state.objects.get(angler).controller, P0);
    assert_eq!(power_toughness(&state, angler), (4, 5));
    event::propose_and_commit(
        &mut state,
        ProposedEvent::zone_change(animate, Zone::Graveyard),
    );
    settled(&mut state);
    assert_eq!(zone(&state, angler), Zone::Graveyard);
    assert!(state.players[1].graveyard.contains(&angler));
}

#[test]
fn shallow_grave_returns_the_top_creature_with_haste_until_the_end_step() {
    let mut state = islands();
    let angler = put(&mut state, P0, "Gurmag Angler", Zone::Graveyard);
    let griselbrand = put(&mut state, P0, "Griselbrand", Zone::Graveyard);
    put(&mut state, P0, "Island", Zone::Graveyard);
    let grave = put(&mut state, P0, "Shallow Grave", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::B], 1);
    cast(&mut state, grave, &[]);
    settled(&mut state);
    assert_eq!(zone(&state, griselbrand), Zone::Battlefield, "the top one");
    assert_eq!(zone(&state, angler), Zone::Graveyard);
    assert!(keyword(&state, griselbrand, Keywords::HASTE));
    pass_until(&mut state, |state| state.active_player == P1);
    assert_eq!(zone(&state, griselbrand), Zone::Exile);
}

// ---- Spells ---------------------------------------------------------------------

/// Cabal Therapy's name choice: the option index of the letter group and of
/// the name within it, mirroring the program's table.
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

#[test]
fn cabal_therapy_discards_every_copy_of_the_named_card_and_flashes_back() {
    let mut state = islands();
    let bolts = [
        put(&mut state, P1, "Lightning Bolt", Zone::Hand),
        put(&mut state, P1, "Lightning Bolt", Zone::Hand),
    ];
    let island = put(&mut state, P1, "Island", Zone::Hand);
    let therapy = put(&mut state, P0, "Cabal Therapy", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::B], 0);
    cast(&mut state, therapy, &[Target::Player(P1)]);
    let (group, within) = therapy_name_options("Lightning Bolt");
    let mut answers = vec![within, group];
    settle_with(&mut state, |_, decision| match decision {
        Decision::ChooseEffectOption { .. } => Action::ChooseEffectOption(answers.pop().unwrap()),
        other => first_answer(other),
    });
    assert!(bolts
        .iter()
        .all(|&bolt| zone(&state, bolt) == Zone::Graveyard));
    assert_eq!(zone(&state, island), Zone::Hand);
    assert_eq!(zone(&state, therapy), Zone::Graveyard);

    // Flashback: sacrifice a creature.
    let elves = put(&mut state, P0, "Llanowar Elves", Zone::Battlefield);
    assert!(castable(&mut state, therapy));
    act(&mut state, Action::CastSpell(therapy));
    settle_with(&mut state, |_, decision| match decision {
        Decision::ChooseTargets { .. } => Action::ChooseTarget(Target::Player(P1)),
        Decision::ChooseCostTargets { candidates, .. } => {
            assert!(candidates.contains(&elves));
            Action::ChooseCostTarget(elves)
        }
        other => first_answer(other),
    });
    assert_eq!(zone(&state, elves), Zone::Graveyard);
    assert_eq!(zone(&state, therapy), Zone::Exile);
}

#[test]
fn cabal_therapy_orders_all_matching_discards_by_their_owner() {
    for caster in [P0, P1] {
        let library = [id("Island"); 20];
        let mut state = GameState::new_from_libraries_with_graveyard_order_v1(
            &library,
            &library,
            |id| CARD_DEFS[id as usize].object_name.into(),
            0x5031_4121_0002,
            caster,
        );
        state.step = Step::Main1;
        let owner = caster.opponent();
        let old = put(&mut state, owner, "Swamp", Zone::Graveyard);
        let first = put(&mut state, owner, "Lightning Bolt", Zone::Hand);
        let other = put(&mut state, owner, "Island", Zone::Hand);
        let second = put(&mut state, owner, "Lightning Bolt", Zone::Hand);
        let therapy = put(&mut state, caster, "Cabal Therapy", Zone::Hand);
        pool(&mut state, caster, &[ManaColor::B], 0);
        cast(&mut state, therapy, &[Target::Player(owner)]);
        let (group, within) = therapy_name_options("Lightning Bolt");
        for choice in [group, within] {
            assert!(matches!(
                settle(&mut state),
                Some(Decision::ChooseEffectOption { player, .. }) if player == caster
            ));
            act(&mut state, Action::ChooseEffectOption(choice));
        }
        let Some(Decision::ChooseEffectTargets {
            player,
            legal_targets,
            can_finish,
            ..
        }) = settle(&mut state)
        else {
            panic!("matching discards must open the owner's ordering prompt");
        };
        assert_eq!(player, owner);
        assert_eq!(
            legal_targets,
            [Target::Object(first), Target::Object(second)]
        );
        assert!(!can_finish);
        assert_eq!(state.players[owner.index()].hand, [other]);
        assert!(state
            .known_hand_cards(caster, owner)
            .iter()
            .any(|entry| entry.object == other));
        assert_eq!(zone(&state, therapy), Zone::Stack);
        let bytes = serde_json::to_vec(&state).unwrap();
        let mut restored: GameState = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(state.state_hash(), restored.state_hash());
        act(
            &mut restored,
            Action::ChooseEffectTarget(Target::Object(second)),
        );
        settled(&mut restored);
        assert_eq!(
            restored.players[owner.index()].graveyard,
            [old, second, first]
        );
        assert_eq!(restored.players[owner.index()].hand, [other]);
        assert_eq!(zone(&restored, therapy), Zone::Graveyard);
        let moved = restored
            .engine
            .event_history
            .iter()
            .filter_map(|event| match event {
                event::CommittedEvent::ZoneChange {
                    object,
                    from: Zone::Hand,
                    to: Zone::Graveyard,
                    ..
                } if [first, second].contains(object) => Some(*object),
                _ => None,
            })
            .collect::<Vec<_>>();
        assert_eq!(moved, [first, second]);
    }
}

#[test]
fn unmask_exiles_a_black_card_instead_of_mana_and_takes_a_nonland_card() {
    let mut state = islands();
    let bolt = put(&mut state, P1, "Lightning Bolt", Zone::Hand);
    let island = put(&mut state, P1, "Island", Zone::Hand);
    let unmask = put(&mut state, P0, "Unmask", Zone::Hand);
    let pitched = put(&mut state, P0, "Reanimate", Zone::Hand);
    assert!(castable(&mut state, unmask));
    act(&mut state, Action::CastSpell(unmask));
    settle_with(&mut state, |_, decision| match decision {
        Decision::ChooseTargets { .. } => Action::ChooseTarget(Target::Player(P1)),
        Decision::ChooseCastMode { .. } => Action::ChooseCastMode(CastMode::Alternative),
        Decision::ChooseCostTargets { candidates, .. } => {
            assert_eq!(candidates, vec![pitched], "only the black card");
            Action::ChooseCostTarget(pitched)
        }
        other => first_answer(other),
    });
    assert_eq!(zone(&state, pitched), Zone::Exile);
    assert_eq!(zone(&state, bolt), Zone::Graveyard);
    assert_eq!(zone(&state, island), Zone::Hand);
}

#[test]
fn echo_of_eons_refills_both_hands_and_flashes_back() {
    let mut state = islands();
    put(&mut state, P0, "Lightning Bolt", Zone::Hand);
    put(&mut state, P0, "Gurmag Angler", Zone::Graveyard);
    put(&mut state, P1, "Lightning Bolt", Zone::Graveyard);
    let echo = put(&mut state, P0, "Echo of Eons", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::U, ManaColor::U], 4);
    cast(&mut state, echo, &[]);
    settled(&mut state);
    assert_eq!(hand_len(&state, P0), 7);
    assert_eq!(hand_len(&state, P1), 7);
    assert_eq!(state.players[0].graveyard, vec![echo]);
    assert!(state.players[1].graveyard.is_empty());
    assert_eq!(library_len(&state, P0), 15);
    assert_eq!(library_len(&state, P1), 14);
    pool(&mut state, P0, &[ManaColor::U], 2);
    cast(&mut state, echo, &[]);
    settled(&mut state);
    assert_eq!(zone(&state, echo), Zone::Exile);
}

#[test]
fn paid_echo_draws_for_the_active_player_first_and_applies_riddler_per_player() {
    use mtg_kernel::event::CommittedEvent;

    for caster in [P0, P1] {
        let active = caster.opponent();
        let mut state = islands();
        state.active_player = caster;
        state.priority_player = caster;
        let teferi = put(&mut state, caster, "Teferi, Time Raveler", Zone::Hand);
        pool(&mut state, caster, &[ManaColor::W, ManaColor::U], 1);
        cast(&mut state, teferi, &[]);
        settled(&mut state);
        activate(&mut state, teferi, 0, &[]);
        settled(&mut state);
        pass_until(&mut state, |s| {
            s.active_player == active && s.step == Step::Main1
        });
        let thug = put(&mut state, active, "Golgari Thug", Zone::Graveyard);
        for player in [caster, active] {
            put(&mut state, player, "Quantum Riddler", Zone::Battlefield);
            put(&mut state, player, "Lightning Bolt", Zone::Hand);
            put(&mut state, player, "Island", Zone::Hand);
        }
        act(&mut state, Action::Pass);
        assert_eq!(state.priority_player, caster);
        let echo = put(&mut state, caster, "Echo of Eons", Zone::Hand);
        pool(&mut state, caster, &[ManaColor::U; 2], 4);
        let start = state.engine.event_history.len();
        cast(&mut state, echo, &[]);
        settled(&mut state);
        assert_eq!(zone(&state, echo), Zone::Graveyard);
        assert_eq!(state.players[caster.index()].mana_pool, [0; 6]);
        assert_ne!(zone(&state, thug), Zone::Graveyard);
        let mut draws =
            state.engine.event_history[start..]
                .iter()
                .filter_map(|event| match event {
                    CommittedEvent::Draw {
                        player,
                        object: Some(_),
                    } => Some(*player),
                    _ => None,
                });
        assert!(draws.by_ref().take(8).eq([active; 8]));
        assert!(draws.eq([caster; 8]));
        assert_eq!(hand_len(&state, caster), 8);
        assert_eq!(hand_len(&state, active), 8);
        assert!(!state.engine.event_history[start..]
            .iter()
            .any(|event| matches!(event, CommittedEvent::EternalOwnedDrawV1 { .. })));
    }
}

#[test]
fn paid_echo_restores_each_draw_leg_without_replaying_either_shuffle() {
    use mtg_kernel::effect::EffectFrame;
    use mtg_kernel::event::CommittedEvent;

    for caster in [P0, P1] {
        for drawer in [caster, caster.opponent()] {
            let other = drawer.opponent();
            let mut state = GameState::new_from_libraries_environment_v2_with_starting_player_v1(
                &[],
                &[],
                |id| CARD_DEFS[id as usize].object_name.into(),
                0x4537_4121_0002,
                caster,
            );
            state.step = Step::Main1;
            for _ in 0..12 {
                put(&mut state, other, "Island", Zone::Library);
            }
            let jace = put(&mut state, drawer, "Jace, Wielder of Mysteries", Zone::Hand);
            // Seed either seat's replacement through native entry so the
            // planeswalker has its printed loyalty before Echo resolves.
            event::propose_and_commit(
                &mut state,
                ProposedEvent::zone_change(jace, Zone::Battlefield),
            );
            assert_eq!(mtg_kernel::planeswalker_v1::loyalty(&state, jace), Some(4));
            put(&mut state, drawer, "Quantum Riddler", Zone::Battlefield);
            put(&mut state, other, "Hullbreacher", Zone::Battlefield);
            if other == caster {
                put(&mut state, other, "Quantum Riddler", Zone::Battlefield);
            }
            let other_draws = if other == caster { 8 } else { 7 };
            let thug = put(&mut state, other, "Golgari Thug", Zone::Graveyard);
            let returned = put(&mut state, other, "Lightning Bolt", Zone::Hand);
            let echo = put(&mut state, caster, "Echo of Eons", Zone::Graveyard);
            pool(&mut state, caster, &[ManaColor::U], 2);
            cast(&mut state, echo, &[]);
            let first = settle(&mut state).expect("Jace competes with Hullbreacher");
            assert!(matches!(&first, Decision::ChooseEffectTargets {
                player, source, legal_targets, can_finish: true, ..
            } if *player == drawer && *source == echo
                && legal_targets.as_slice() == [Target::Object(jace)]));
            assert_eq!(state.players[caster.index()].mana_pool, [0; 6]);
            assert_eq!(zone(&state, echo), Zone::Stack);
            assert_ne!(zone(&state, thug), Zone::Graveyard);
            assert_eq!(
                hand_len(&state, other),
                if drawer == caster { 0 } else { other_draws }
            );
            assert!(state.engine.event_history.iter().any(|event|
                matches!(event, CommittedEvent::ZoneChange { object, from: Zone::Hand, to: Zone::Library, .. }
                    if *object == returned)));
            let saved = serde_json::to_value(&state).unwrap();
            let shuffle_ordinals = |saved: &serde_json::Value| {
                saved["environment_randomization_v2"]["next_live_shuffle_ordinal"].clone()
            };
            assert_eq!(shuffle_ordinals(&saved), serde_json::json!([1, 1]));
            let (marker_at, marker) = saved["engine"]["event_history"]
                .as_array()
                .unwrap()
                .iter()
                .enumerate()
                .find_map(|(at, row)| {
                    row.get("EternalOwnedDrawV1")?
                        .get("journal")?
                        .get("EchoShuffledV1")
                        .map(|marker| (at, marker))
                })
                .expect("Echo's native shuffle marker");
            let shuffles = [
                marker["shuffles"][0].as_u64().unwrap() as usize,
                marker["shuffles"][1].as_u64().unwrap() as usize,
            ];
            for [missing, substitute] in [shuffles, [shuffles[1], shuffles[0]]] {
                let mut replaced = saved.clone();
                let events = replaced["engine"]["event_history"].as_array_mut().unwrap();
                events[missing] = events[substitute].clone();
                let replaced: GameState = serde_json::from_value(replaced).unwrap();
                assert!(mtg_kernel::effect::validate_pending_effect_choice(&replaced).is_err());
            }

            let mut rewound = state.clone();
            let pending = rewound.engine.pending_effect.as_mut().unwrap();
            pending.choice = None;
            pending.frames = vec![EffectFrame::Program {
                op: mtg_kernel::eternal_legacy_e7a_v1::echo_of_eons(),
                path: Vec::new(),
            }];
            let mut rewound = serde_json::to_value(&rewound).unwrap();
            rewound
                .as_object_mut()
                .unwrap()
                .remove("eternal_owned_draw_progress_v1");
            rewound["engine"]["event_history"]
                .as_array_mut()
                .unwrap()
                .retain(|event| {
                    let journal = &event["EternalOwnedDrawV1"]["journal"];
                    journal.get("Started").is_none()
                        && journal.get("StartedWithRiddlerV1").is_none()
                        && journal.get("EchoShuffledV1").is_none()
                });
            assert_eq!(
                rewound["engine"]["event_history"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .filter(|event| event["EternalOwnedDrawV1"]["journal"]
                        .get("EchoShuffleCommittedV1")
                        .is_some())
                    .count(),
                2
            );
            let rewound: GameState = serde_json::from_value(rewound).unwrap();
            assert!(mtg_kernel::effect::validate_pending_effect_choice(&rewound)
                .unwrap_err()
                .contains("already started"));

            if drawer != caster {
                let mut changed_count = saved.clone();
                let extra = &mut changed_count["engine"]["event_history"][marker_at]
                    ["EternalOwnedDrawV1"]["journal"]["EchoShuffledV1"]["first_extra"];
                assert_eq!(*extra, serde_json::json!(1));
                *extra = serde_json::json!(0);
                let changed_count: GameState = serde_json::from_value(changed_count).unwrap();
                assert!(
                    mtg_kernel::effect::validate_pending_effect_choice(&changed_count).is_err()
                );

                let mut skipped = saved.clone();
                let completed = skipped["engine"]["event_history"]
                    .as_array_mut()
                    .unwrap()
                    .iter_mut()
                    .find_map(|event| {
                        event
                            .get_mut("EternalOwnedDrawV1")?
                            .get_mut("journal")?
                            .get_mut("Completed")?
                            .get_mut("ordinal")
                    })
                    .expect("the active player's actual completed attempts");
                *completed = serde_json::json!(1);
                let skipped: GameState = serde_json::from_value(skipped).unwrap();
                assert!(mtg_kernel::effect::validate_pending_effect_choice(&skipped).is_err());
            }

            let mut restored: GameState = serde_json::from_value(saved).unwrap();
            assert_eq!(next(&mut restored), first);
            act(&mut restored, Action::FinishEffectSelection);
            let mut answered: GameState =
                serde_json::from_slice(&serde_json::to_vec(&restored).unwrap()).unwrap();
            for branch in [&mut restored, &mut answered] {
                assert_eq!(next(branch), first);
                assert_eq!(named(branch, other, "Treasure Token").len(), 1);
                act(branch, Action::ChooseEffectTarget(Target::Object(jace)));
                assert!(
                    matches!(next(branch), Decision::GameOver { winner: Some(p) } if p == drawer)
                );
                assert_eq!(named(branch, other, "Treasure Token").len(), 1);
                assert_eq!(
                    shuffle_ordinals(&serde_json::to_value(&*branch).unwrap()),
                    serde_json::json!([1, 1])
                );
                assert_eq!(
                    hand_len(branch, other),
                    if drawer == caster { 0 } else { other_draws }
                );
            }
            assert_eq!(restored.state_hash(), answered.state_hash());

            for completed in 1..=8 {
                act(&mut state, Action::FinishEffectSelection);
                assert_eq!(
                    settle(&mut state).as_ref(),
                    (completed < 8).then_some(&first)
                );
                assert_eq!(named(&state, other, "Treasure Token").len(), completed);
            }
            assert_eq!(zone(&state, echo), Zone::Exile);
            assert_eq!(hand_len(&state, drawer), 0);
            assert_eq!(hand_len(&state, other), other_draws);
            assert_eq!(
                shuffle_ordinals(&serde_json::to_value(&state).unwrap()),
                serde_json::json!([1, 1])
            );
        }
    }
}

#[test]
fn burning_wish_exiles_itself() {
    let mut state = islands();
    let wish = put(&mut state, P0, "Burning Wish", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::R], 1);
    cast(&mut state, wish, &[]);
    settled(&mut state);
    assert_eq!(zone(&state, wish), Zone::Exile);
}

#[test]
fn gamble_tutors_a_card_then_discards_one_at_random() {
    let mut state = islands();
    let wanted = put(&mut state, P0, "Griselbrand", Zone::Library);
    put(&mut state, P0, "Lightning Bolt", Zone::Hand);
    let gamble = put(&mut state, P0, "Gamble", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::R], 0);
    cast(&mut state, gamble, &[]);
    settle_choosing(&mut state, wanted);
    assert_eq!(hand_len(&state, P0), 1, "found one, discarded one");
    assert_eq!(state.players[0].graveyard.len(), 2);
    assert_eq!(library_len(&state, P0), 20);
}

#[test]
fn galvanic_relay_storms_and_its_cards_are_playable_next_turn() {
    let mut state = islands();
    let bolt = put(&mut state, P0, "Lightning Bolt", Zone::Hand);
    let relay = put(&mut state, P0, "Galvanic Relay", Zone::Hand);
    let top = put(&mut state, P0, "Lightning Bolt", Zone::Library);
    pool(&mut state, P0, &[ManaColor::R, ManaColor::R], 2);
    cast(&mut state, bolt, &[Target::Player(P1)]);
    settled(&mut state);
    cast(&mut state, relay, &[]);
    settled(&mut state);
    assert_eq!(zone(&state, top), Zone::Exile);
    assert_eq!(library_len(&state, P0), 19, "storm copied it once");
    assert_eq!(state.exile.len(), 2);
    pool(&mut state, P0, &[ManaColor::R], 0);
    assert!(!castable(&mut state, top), "not this turn");
    to_next_own_main(&mut state);
    pool(&mut state, P0, &[ManaColor::R], 0);
    cast(&mut state, top, &[Target::Player(P1)]);
    settled(&mut state);
    assert_eq!(state.players[1].life, 14);
}

#[test]
fn gaeas_will_is_suspended_and_lets_lands_be_played_from_the_graveyard() {
    let mut state = islands();
    let will = put(&mut state, P0, "Gaea's Will", Zone::Hand);
    let taiga = put(&mut state, P0, "Taiga", Zone::Graveyard);
    assert!(!castable(&mut state, will), "no mana cost");
    pool(&mut state, P0, &[ManaColor::G], 0);
    activate(&mut state, will, 0, &[]);
    assert_eq!(zone(&state, will), Zone::Exile);
    assert_eq!(state.objects.get(will).v4.time_counters_v1, 4);
    assert_eq!(mana(&state, P0, ManaColor::G), 0);
    assert!(!land_drop(&mut state, taiga));
    for counters in [3, 2, 1] {
        to_next_own_main(&mut state);
        assert_eq!(
            state.objects.get(will).v4.time_counters_v1,
            counters,
            "one removed each upkeep"
        );
    }
    to_next_own_main(&mut state);
    assert_eq!(state.objects.get(will).v4.time_counters_v1, 0);
    assert!(
        land_drop(&mut state, taiga),
        "cast as the last counter left"
    );
    act(&mut state, Action::PlayLand(taiga));
    assert_eq!(zone(&state, taiga), Zone::Battlefield);
}

#[test]
fn life_from_the_loam_returns_lands_and_dredges_on_the_draw() {
    let mut state = islands();
    let lands = [
        put(&mut state, P0, "Taiga", Zone::Graveyard),
        put(&mut state, P0, "Badlands", Zone::Graveyard),
    ];
    let loam = put(&mut state, P0, "Life from the Loam", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::G], 1);
    act(&mut state, Action::CastSpell(loam));
    for land in lands {
        choose_target(&mut state, Target::Object(land));
    }
    settle_first(&mut state);
    assert!(lands.iter().all(|&land| hand_contains(&state, P0, land)));
    assert_eq!(zone(&state, loam), Zone::Graveyard);

    // Dredge 3 instead of the draw-step draw.
    let hand = hand_len(&state, P0);
    pass_until(&mut state, |state| state.active_player == P1);
    run_until(
        &mut state,
        |state| state.active_player == P0 && state.step == Step::Main1,
        |_, decision| match decision {
            Decision::ChooseEffectOption {
                source,
                option_count,
                ..
            } if *source == loam => {
                assert_eq!(*option_count, 2);
                Some(Action::ChooseEffectOption(1))
            }
            _ => None,
        },
    );
    assert!(hand_contains(&state, P0, loam));
    assert_eq!(hand_len(&state, P0), hand + 1, "no card drawn");
    assert_eq!(library_len(&state, P0), 17);
    assert_eq!(state.players[0].graveyard.len(), 3);
}

// ---- Enchantments ---------------------------------------------------------------

#[test]
fn dress_down_draws_removes_creature_abilities_and_leaves_at_the_end_step() {
    let mut state = islands();
    let griselbrand = put(&mut state, P1, "Griselbrand", Zone::Battlefield);
    let dress = put(&mut state, P0, "Dress Down", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::U], 1);
    cast(&mut state, dress, &[]);
    settled(&mut state);
    assert_eq!(hand_len(&state, P0), 1, "drew a card");
    assert!(!keyword(&state, griselbrand, Keywords::FLYING));
    pass_until(&mut state, |state| state.active_player == P1);
    assert_eq!(zone(&state, dress), Zone::Graveyard);
    assert!(keyword(&state, griselbrand, Keywords::FLYING));
}

#[test]
fn song_of_creation_draws_two_per_spell_and_discards_the_hand_at_end_step() {
    let mut state = islands();
    put(&mut state, P0, "Song of Creation", Zone::Battlefield);
    let first = put(&mut state, P0, "Island", Zone::Hand);
    let second = put(&mut state, P0, "Island", Zone::Hand);
    act(&mut state, Action::PlayLand(first));
    assert!(land_drop(&mut state, second), "an additional land");
    let bolt = put(&mut state, P0, "Lightning Bolt", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::R], 0);
    cast(&mut state, bolt, &[Target::Player(P1)]);
    settled(&mut state);
    assert_eq!(hand_len(&state, P0), 3, "the Island and two draws");
    pass_until(&mut state, |state| state.active_player == P1);
    assert_eq!(hand_len(&state, P0), 0, "discarded at the end step");
}

// ---- The ward a face-down creature is shown with ----------------------------------

/// Both players are shown `object` with a generic ward of `ward` (0 is no
/// ward), in this game and after a reload.
fn assert_shown_ward(state: &GameState, object: ObjectId, ward: u16) {
    let restored: GameState = serde_json::from_value(serde_json::to_value(state).unwrap()).unwrap();
    for (world, label) in [(state, "live"), (&restored, "reloaded")] {
        for viewer in [P0, P1] {
            let shown = observe(world, viewer)
                .projection
                .surface
                .battlefield
                .iter()
                .flatten()
                .find(|card| card.stable.arena_id == object.0)
                .expect("a public battlefield row")
                .characteristics
                .effective_keywords
                .ward_generic;
            assert_eq!(shown, ward, "{label}, shown to {viewer:?}");
        }
    }
}

fn observe(state: &GameState, viewer: PlayerId) -> ObservationV5 {
    observe_policy_v5(state, &PolicySurfaceV5::new(), viewer, 0, 0, 0, 1).unwrap()
}

/// `player`'s first main phase, holding priority, under the public contract.
fn public_main_of(player: PlayerId) -> GameState {
    let mut state = islands();
    enable_public_shroud_v1(&mut state);
    state.active_player = player;
    state.priority_player = player;
    state
}

/// `owner`'s Abhorrent Oculus manifests `hidden` at the opponent's upkeep.
/// Stops in that opponent's first main phase.
fn manifested_by_oculus(owner: PlayerId, hidden: &str) -> (GameState, ObjectId) {
    let mut state = public_main_of(owner);
    put(&mut state, owner, "Abhorrent Oculus", Zone::Battlefield);
    let card = put(&mut state, owner, hidden, Zone::Library);
    run_until(
        &mut state,
        |state| state.active_player == owner.opponent() && state.step == Step::Main1,
        |_, decision| match decision {
            Decision::ChooseEffectTargets { legal_targets, .. }
                if legal_targets.contains(&Target::Object(card)) =>
            {
                Some(Action::ChooseEffectTarget(Target::Object(card)))
            }
            _ => None,
        },
    );
    assert_eq!(zone(&state, card), Zone::Battlefield);
    assert!(state.objects.get(card).v4.face_down_v1.is_some());
    assert_eq!(power_toughness(&state, card), (2, 2));
    (state, card)
}

#[test]
fn a_manifested_creature_is_shown_without_ward() {
    for owner in [P0, P1] {
        let mut opposing: Option<ObservationV5> = None;
        // Kappa Cannoneer's printed ward {4} is as hidden as its name.
        for hidden in ["Island", "Llanowar Elves", "Kappa Cannoneer"] {
            let (state, card) = manifested_by_oculus(owner, hidden);
            assert_shown_ward(&state, card, 0);
            // The opponent sees the same game whatever the hidden card is.
            let view = observe(&state, owner.opponent());
            assert!(view.known_face_down_cards.is_empty());
            if let Some(other) = opposing.replace(view.clone()) {
                assert_eq!(other, view, "{hidden}");
            }
        }
    }
}

#[test]
fn a_manifested_card_turned_face_up_is_shown_with_its_printed_ward() {
    for owner in [P0, P1] {
        let (mut state, kappa) = manifested_by_oculus(owner, "Kappa Cannoneer");
        pass_until(&mut state, |state| {
            state.active_player == owner && state.step == Step::Main1
        });
        pool(&mut state, owner, &[ManaColor::U], 5);
        assert!(activatable(&mut state, kappa, 255));
        act(&mut state, Action::ActivateAbility(kappa, 255));
        settled(&mut state);
        assert!(state.objects.get(kappa).v4.face_down_v1.is_none());
        assert_eq!(power_toughness(&state, kappa), (4, 4));
        assert_shown_ward(&state, kappa, 4);
    }
}

/// Morph gives no ward (702.37a), so a creature cast face down with it is shown
/// without. The opponent sees the same game whichever card it is.
#[test]
fn a_creature_cast_face_down_with_morph_is_shown_without_ward() {
    for owner in [P0, P1] {
        let mut opposing: Option<ObservationV5> = None;
        for hidden in [
            "Exalted Angel",
            "Bane of the Living",
            "Birchlore Rangers",
            "Nantuko Vigilante",
        ] {
            let mut state = public_main_of(owner);
            let card = put(&mut state, owner, hidden, Zone::Hand);
            pool(&mut state, owner, &[], 3);
            cast(&mut state, card, &[]);
            settle_with(&mut state, |_, decision| match decision {
                Decision::ChooseCastMode { .. } => Action::ChooseCastMode(CastMode::Alternative),
                other => first_answer(other),
            });
            assert_eq!(zone(&state, card), Zone::Battlefield);
            assert!(state.objects.get(card).v4.face_down_v1.is_some());
            assert_shown_ward(&state, card, 0);
            let view = observe(&state, owner.opponent());
            assert!(view.known_face_down_cards.is_empty());
            if let Some(other) = opposing.replace(view.clone()) {
                assert_eq!(other, view, "{hidden}");
            }
        }
    }
}

#[test]
fn a_disguised_creature_is_shown_with_ward_two_until_it_loses_its_abilities() {
    for owner in [P0, P1] {
        let mut state = public_main_of(owner);
        let bloom = put(&mut state, owner, "Flourishing Bloom-Kin", Zone::Hand);
        pool(&mut state, owner, &[], 3);
        cast(&mut state, bloom, &[]);
        settle_with(&mut state, |_, decision| match decision {
            Decision::ChooseCastMode { .. } => Action::ChooseCastMode(CastMode::Alternative),
            other => first_answer(other),
        });
        assert_eq!(zone(&state, bloom), Zone::Battlefield);
        assert!(state.objects.get(bloom).v4.face_down_v1.is_some());
        assert_shown_ward(&state, bloom, 2);

        let dress = put(&mut state, owner, "Dress Down", Zone::Hand);
        pool(&mut state, owner, &[ManaColor::U], 1);
        cast(&mut state, dress, &[]);
        settled(&mut state);
        assert_eq!(zone(&state, dress), Zone::Battlefield);
        assert_shown_ward(&state, bloom, 0);
    }
}
