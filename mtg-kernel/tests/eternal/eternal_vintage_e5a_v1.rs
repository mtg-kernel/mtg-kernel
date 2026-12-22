//! Eternal wave E5a: native rules tests for the cards that complete Vintage
//! Raker Shops, Oath of Druids, Paradoxical Outcome, Blue Tinker and Beseech
//! Storm, and Legacy Mystic Forge.
#![cfg(feature = "eternal-fixtures")]

use mtg_kernel::card_def::{
    card_id_by_name, CardCapability, CardDef, CardType, Keywords, Subtype, Supertype, CARD_DEFS,
};
use mtg_kernel::engine::{self, Action, Decision};
use mtg_kernel::event::CommittedEvent;
use mtg_kernel::ids::{ObjectId, PlayerId};
use mtg_kernel::mana::ManaColor;
use mtg_kernel::state::{GameObject, GameState, ObjectStateV4, StackItemKind, Step, Target, Zone};

#[path = "eternal_vintage_e5a_v1/library_colors.rs"]
mod library_colors;

const P0: PlayerId = PlayerId::P0;
const P1: PlayerId = PlayerId::P1;

const E5A_CARDS: [&str; 28] = [
    "Beseech the Mirror",
    "Bolas's Citadel",
    "Chalice of the Void",
    "Council of Reeds",
    "Extrapolate the Impossible",
    "Flash",
    "Forbidden Orchard",
    "Glaring Fleshraker",
    "Grim Monolith",
    "Inventors' Fair",
    "Kozilek's Command",
    "Mystic Forge",
    "Oath of Druids",
    "Oko, Thief of Crowns",
    "Planar Nexus",
    "Scrawling Crawler",
    "Sensei's Divining Top",
    "Serra's Emissary",
    "Suplex",
    "Talon Gates of Madara",
    "Tendrils of Agony",
    "The Endstone",
    "The Fantasticar",
    "Ugin, Eye of the Storms",
    "Urza's Workshop",
    "Vampiric Tutor",
    "Voltaic Key",
    "Yawgmoth's Will",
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
        0x4535_4141,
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
        Zone::Library => seat.library.insert(0, object),
        Zone::Exile => state.exile.push(object),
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

fn next(state: &mut GameState) -> Decision {
    let decision = engine::advance_until_decision(state);
    assert!(
        !matches!(decision, Decision::Halted { .. }),
        "{decision:?}
stack {:?}
pending cast {:?}
pending effect {:?}
pending triggers {:?}
recent events {:?}",
        state.stack,
        state.engine.pending_cast,
        state.engine.pending_effect,
        state.engine.pending_triggers,
        state
            .engine
            .event_history
            .iter()
            .rev()
            .take(12)
            .collect::<Vec<_>>()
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
    for _ in 0..300 {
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
            can_finish: true, ..
        } => Action::FinishEffectSelection,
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

/// Passes every priority window, declaring no attackers or blockers, until
/// `stop` holds before a decision.
fn pass_until(state: &mut GameState, stop: impl Fn(&GameState) -> bool) {
    for _ in 0..600 {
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

/// Passes to `player`'s next first main phase with an empty stack.
fn to_main(state: &mut GameState, player: PlayerId) {
    pass_until(state, |state| state.active_player != player);
    pass_until(state, |state| {
        state.active_player == player
            && state.step == Step::Main1
            && state.stack.is_empty()
            && state.engine.pending_triggers.is_empty()
    });
}

/// P1 becomes the active player in its first main phase, holding priority.
fn opponents_main_phase(state: &mut GameState) {
    state.active_player = P1;
    state.priority_player = P1;
    state.step = Step::Main1;
}

fn controls(state: &GameState, player: PlayerId, name: &str) -> usize {
    state.players[player.index()]
        .battlefield
        .iter()
        .filter(|&&object| name_of(state, object) == name)
        .count()
}

fn loyalty(state: &GameState, planeswalker: ObjectId) -> Option<u32> {
    mtg_kernel::planeswalker_v1::loyalty(state, planeswalker)
}

// ---- Characteristics -----------------------------------------------------------

#[test]
fn e5a_cards_are_full_with_their_printed_characteristics() {
    for name in E5A_CARDS {
        assert_eq!(def(name).capability, CardCapability::Full, "{name}");
        assert!(!def(name).is_token, "{name}");
    }
    let construct = def("Fantasticar Construct Token");
    assert_eq!(construct.capability, CardCapability::Full);
    assert!(construct.is_token);
    assert_eq!(construct.object_name, "Construct Token");
    assert_eq!((construct.power, construct.toughness), (Some(4), Some(4)));
    assert!(construct.keywords.has(Keywords::FLYING) && construct.keywords.has(Keywords::HASTE));
    assert_eq!(construct.types, &[CardType::Artifact, CardType::Creature]);

    let nexus = def("Planar Nexus");
    for subtype in [
        Subtype::Urzas,
        Subtype::Mine,
        Subtype::PowerPlant,
        Subtype::Tower,
        Subtype::Gate,
        Subtype::Cave,
        Subtype::Locus,
    ] {
        assert!(nexus.subtypes.contains(&subtype), "{subtype:?}");
    }
    assert_eq!(def("Chalice of the Void").cost.x_count, 2);
    assert_eq!(def("Chalice of the Void").mana_value, 0);
    assert_eq!(def("Kozilek's Command").cost.x_count, 1);
    assert_eq!(def("Kozilek's Command").cost.pips.len(), 2);
    assert!(def("Kozilek's Command").mode2.is_some() && def("Kozilek's Command").mode3.is_some());
    assert_eq!(def("Kozilek's Command").additional_modes.len(), 3);
    assert!(def("Suplex").mode2.is_some());
    assert!(def("Serra's Emissary").keywords.has(Keywords::FLYING));
    assert!(def("The Fantasticar").keywords.has(Keywords::FLYING));
    assert_eq!(def("The Fantasticar").subtypes, &[Subtype::Vehicle]);
    assert_eq!(def("Oko, Thief of Crowns").starting_loyalty, Some(4));
    assert_eq!(def("Ugin, Eye of the Storms").starting_loyalty, Some(7));
    assert_eq!(def("Oko, Thief of Crowns").activated_abilities.len(), 3);
    assert_eq!(def("Ugin, Eye of the Storms").activated_abilities.len(), 3);
    assert_eq!(def("Council of Reeds").supertypes, &[Supertype::Legendary]);
    assert!(def("Beseech the Mirror").optional_additional_cost.is_some());
    assert_eq!(
        def("Talon Gates of Madara").activated_abilities[0].activation_zone,
        Zone::Hand
    );
    assert!(def("Glaring Fleshraker").colors.is_empty());
}

// ---- Mana and artifacts --------------------------------------------------------

#[test]
fn grim_monolith_taps_for_three_stays_tapped_and_untaps_for_four() {
    let mut state = islands();
    let monolith = put(&mut state, P0, "Grim Monolith", Zone::Battlefield);
    next(&mut state);
    act(&mut state, Action::ActivateManaAbility(monolith));
    assert_eq!(mana(&state, P0, ManaColor::C), 3);
    assert!(state.objects.get(monolith).tapped);
    to_main(&mut state, P0);
    assert!(state.objects.get(monolith).tapped, "it doesn't untap");
    pool(&mut state, P0, &[], 4);
    activate(&mut state, monolith, 0, &[]);
    settled(&mut state);
    assert!(!state.objects.get(monolith).tapped);
}

#[test]
fn voltaic_key_untaps_target_artifact() {
    let mut state = islands();
    let key = put(&mut state, P0, "Voltaic Key", Zone::Battlefield);
    let monolith = put(&mut state, P0, "Grim Monolith", Zone::Battlefield);
    state.objects.get_mut(monolith).tapped = true;
    pool(&mut state, P0, &[], 1);
    activate(&mut state, key, 0, &[Target::Object(monolith)]);
    settled(&mut state);
    assert!(!state.objects.get(monolith).tapped);
    assert!(state.objects.get(key).tapped);
}

#[test]
fn senseis_divining_top_reorders_the_top_three_and_draws_then_goes_on_top() {
    let mut state = game(&["Island", "Swamp", "Mountain", "Forest", "Plains"]);
    let top = put(&mut state, P0, "Sensei's Divining Top", Zone::Battlefield);
    let before = state.players[0].library[..3].to_vec();
    pool(&mut state, P0, &[], 1);
    activate(&mut state, top, 0, &[]);
    settle_first(&mut state);
    let mut after = state.players[0].library[..3].to_vec();
    let mut expected = before.clone();
    after.sort();
    expected.sort();
    assert_eq!(after, expected, "the same three cards stay on top");

    let hand = state.players[0].hand.len();
    let library = state.players[0].library.len();
    activate(&mut state, top, 1, &[]);
    settled(&mut state);
    assert_eq!(state.players[0].hand.len(), hand + 1);
    assert_eq!(zone(&state, top), Zone::Library);
    assert_eq!(state.players[0].library[0], top);
    assert_eq!(state.players[0].library.len(), library);
}

#[test]
fn inventors_fair_gains_life_with_three_artifacts_and_searches_for_an_artifact() {
    let mut state = islands();
    let fair = put(&mut state, P0, "Inventors' Fair", Zone::Battlefield);
    let monolith = put(&mut state, P0, "Grim Monolith", Zone::Library);
    put(&mut state, P0, "Voltaic Key", Zone::Battlefield);
    put(&mut state, P0, "Sensei's Divining Top", Zone::Battlefield);
    pool(&mut state, P0, &[], 4);
    assert!(!activatable(&mut state, fair, 0), "two artifacts");
    put(&mut state, P0, "Mystic Forge", Zone::Battlefield);
    assert!(activatable(&mut state, fair, 0));
    activate(&mut state, fair, 0, &[]);
    settle_with(&mut state, |_, decision| match decision {
        Decision::ChooseEffectTargets { legal_targets, .. }
            if legal_targets.contains(&Target::Object(monolith)) =>
        {
            Action::ChooseEffectTarget(Target::Object(monolith))
        }
        other => first_answer(other),
    });
    assert_eq!(zone(&state, monolith), Zone::Hand);
    assert_eq!(zone(&state, fair), Zone::Graveyard);

    // At the beginning of P0's upkeep with three artifacts: 1 life.
    let mut state = islands();
    put(&mut state, P0, "Inventors' Fair", Zone::Battlefield);
    for name in ["Voltaic Key", "Sensei's Divining Top", "Mystic Forge"] {
        put(&mut state, P0, name, Zone::Battlefield);
    }
    to_main(&mut state, P0);
    assert_eq!(state.players[0].life, 21);
}

#[test]
fn urzas_workshop_taps_for_its_urzas_lands_with_metalcraft() {
    let mut state = islands();
    let workshop = put(&mut state, P0, "Urza's Workshop", Zone::Battlefield);
    put(&mut state, P0, "Planar Nexus", Zone::Battlefield);
    next(&mut state);
    act(&mut state, Action::ActivateManaAbility(workshop));
    assert_eq!(mana(&state, P0, ManaColor::C), 1, "no metalcraft");

    let mut state = islands();
    let workshop = put(&mut state, P0, "Urza's Workshop", Zone::Battlefield);
    put(&mut state, P0, "Planar Nexus", Zone::Battlefield);
    for name in ["Voltaic Key", "Sensei's Divining Top", "Grim Monolith"] {
        put(&mut state, P0, name, Zone::Battlefield);
    }
    next(&mut state);
    act(&mut state, Action::ActivateManaAbility(workshop));
    assert_eq!(mana(&state, P0, ManaColor::C), 2, "two Urza's lands");
}

#[test]
fn planar_nexus_is_every_nonbasic_land_type_and_taps_for_any_color() {
    let mut state = islands();
    let tower = put(&mut state, P0, "Urza's Tower", Zone::Battlefield);
    let nexus = put(&mut state, P0, "Planar Nexus", Zone::Battlefield);
    assert!(engine::has_effective_subtype(&state, nexus, Subtype::Mine));
    assert!(engine::has_effective_subtype(
        &state,
        nexus,
        Subtype::PowerPlant
    ));
    next(&mut state);
    act(&mut state, Action::ActivateManaAbility(tower));
    assert_eq!(
        mana(&state, P0, ManaColor::C),
        3,
        "the Nexus is an Urza's Mine and Power-Plant"
    );
    // "{1}, {T}: Add one mana of any color."
    act(
        &mut state,
        Action::ActivateManaAbilityChoice(nexus, ManaColor::G),
    );
    assert_eq!(mana(&state, P0, ManaColor::G), 1);
    assert_eq!(mana(&state, P0, ManaColor::C), 2);
}

#[test]
fn forbidden_orchard_gives_the_opponent_a_spirit_when_tapped_for_mana() {
    let mut state = islands();
    let orchard = put(&mut state, P0, "Forbidden Orchard", Zone::Battlefield);
    next(&mut state);
    act(
        &mut state,
        Action::ActivateManaAbilityChoice(orchard, ManaColor::G),
    );
    assert_eq!(mana(&state, P0, ManaColor::G), 1);
    settled(&mut state);
    assert_eq!(controls(&state, P1, "Colorless Spirit Token"), 1);
    assert_eq!(controls(&state, P0, "Colorless Spirit Token"), 0);
}

// ---- Library and graveyard permissions ------------------------------------------

#[test]
fn mystic_forge_casts_artifact_and_colorless_spells_from_the_top_and_exiles_it() {
    let mut state = islands();
    put(&mut state, P0, "Mystic Forge", Zone::Battlefield);
    let monolith = put(&mut state, P0, "Grim Monolith", Zone::Library);
    pool(&mut state, P0, &[], 2);
    cast(&mut state, monolith, &[]);
    settled(&mut state);
    assert_eq!(zone(&state, monolith), Zone::Battlefield);

    let raker = put(&mut state, P0, "Glaring Fleshraker", Zone::Library);
    pool(&mut state, P0, &[ManaColor::C], 2);
    assert!(castable(&mut state, raker), "a colorless creature spell");
    let bolt = put(&mut state, P0, "Lightning Bolt", Zone::Library);
    pool(&mut state, P0, &[ManaColor::R], 0);
    assert!(!castable(&mut state, bolt), "red and not an artifact");
    let under = state.players[0].library[1];
    assert_eq!(under, raker);

    // "{T}, Pay 1 life: Exile the top card of your library."
    let mut state = islands();
    let forge = put(&mut state, P0, "Mystic Forge", Zone::Battlefield);
    let top = state.players[0].library[0];
    activate(&mut state, forge, 0, &[]);
    settled(&mut state);
    assert_eq!(zone(&state, top), Zone::Exile);
    assert_eq!(state.players[0].life, 19);
}

#[test]
fn bolas_citadel_casts_from_the_top_paying_life_and_plays_lands_from_it() {
    let mut state = islands();
    put(&mut state, P0, "Bolas's Citadel", Zone::Battlefield);
    let ritual = put(&mut state, P0, "Dark Ritual", Zone::Library);
    assert!(castable(&mut state, ritual), "no mana needed");
    cast(&mut state, ritual, &[]);
    settled(&mut state);
    assert_eq!(state.players[0].life, 19, "life equal to its mana value");
    assert_eq!(mana(&state, P0, ManaColor::B), 3);
    assert_eq!(zone(&state, ritual), Zone::Graveyard);

    // The top card is a land: it can be played.
    let top = state.players[0].library[0];
    assert_eq!(name_of(&state, top), "Island");
    assert!(playable_land(&mut state, top));
    act(&mut state, Action::PlayLand(top));
    assert_eq!(zone(&state, top), Zone::Battlefield);

    // "{T}, Sacrifice ten nonland permanents: Each opponent loses 10 life."
    let mut state = islands();
    let citadel = put(&mut state, P0, "Bolas's Citadel", Zone::Battlefield);
    for _ in 0..8 {
        put(&mut state, P0, "Voltaic Key", Zone::Battlefield);
    }
    put(&mut state, P0, "Island", Zone::Battlefield);
    assert!(
        !activatable(&mut state, citadel, 0),
        "the Citadel, eight others and a land"
    );
    put(&mut state, P0, "Sensei's Divining Top", Zone::Battlefield);
    activate(&mut state, citadel, 0, &[]);
    settle_first(&mut state);
    assert_eq!(state.players[1].life, 10);
}

mod citadel_bitter_triumph {
    use super::*;
    use mtg_kernel::engine::CastMode::{Alternative, Normal};
    use mtg_kernel::rl::{self, ActionSemanticV1};
    use mtg_kernel::state::{
        CastMethodV4, PaidCostRefV4, SpellCastRouteV4, StackSourceContractV4, StackTargetContractV4,
    };
    use mtg_kernel::surface::SurfaceDecision;

    const CITADEL: &str = "Bolas's Citadel";

    fn setup(
        player: PlayerId,
        life: i32,
        grant: &str,
        hand: &[&str],
    ) -> (GameState, ObjectId, ObjectId) {
        let mut state = first_main(player);
        state.players[player.index()].life = life;
        put(&mut state, player, grant, Zone::Battlefield);
        let target = put(
            &mut state,
            player.opponent(),
            "Gurmag Angler",
            Zone::Battlefield,
        );
        let spell = put(&mut state, player, "Bitter Triumph", Zone::Library);
        for name in hand {
            put(&mut state, player, name, Zone::Hand);
        }
        (state, spell, target)
    }

    // Keep one uninterrupted game. Reload at each issued decision and again
    // after the answer, before the driver commits any forced choices.
    fn answer(state: &mut GameState, action: Action) -> Decision {
        let offered = next(state);
        let mut restored = reload(state);
        assert_eq!(next(&mut restored), offered);
        engine::step(state, action.clone()).unwrap();
        engine::step(&mut restored, action).unwrap();
        assert_eq!(*state, restored);
        let mut restored = reload(&restored);
        let decision = next(state);
        assert_eq!(next(&mut restored), decision);
        assert_eq!(*state, restored);
        decision
    }

    fn payments(state: &GameState) -> Vec<CommittedEvent> {
        state
            .engine
            .event_history
            .iter()
            .filter(|event| {
                matches!(
                    event,
                    CommittedEvent::LifeLoss { .. }
                        | CommittedEvent::ManaAdded { .. }
                        | CommittedEvent::ZoneChange {
                            from: Zone::Hand,
                            ..
                        }
                )
            })
            .cloned()
            .collect()
    }

    fn check_stack(
        state: &GameState,
        player: PlayerId,
        spell: ObjectId,
        target: ObjectId,
        discard: Option<ObjectId>,
    ) {
        assert!(state.engine.pending_cast.is_none() && state.engine.pending_discard.is_none());
        let [item] = state.stack.as_slice() else {
            panic!("expected one finalized spell")
        };
        assert_eq!(item.kind, StackItemKind::Spell);
        assert_eq!((item.source, item.controller), (spell, player));
        assert_eq!(item.targets, [Target::Object(target)]);
        assert_eq!(
            item.v4.target_contracts,
            [StackTargetContractV4::of_object(state, target)]
        );
        assert_eq!(item.v4.cast_method, Some(CastMethodV4::Normal));
        let contract = StackSourceContractV4::capture(state, spell, CastMethodV4::Normal);
        assert_eq!(item.v4.source_contract, Some(contract));
        let origin = contract.spell_cast_origin.unwrap();
        assert_eq!(origin.origin_zone, Zone::Library);
        assert_eq!(origin.finalized_method, Some(CastMethodV4::Normal));
        assert_eq!(
            origin.route,
            SpellCastRouteV4::LibraryPermissionV1 {
                holder: player,
                permission_zone_change_count: origin.origin_zone_change_count,
            }
        );
        let casts = &state.eternal_v1.as_ref().unwrap().e5a.library_casts;
        assert_eq!(casts.len(), 1);
        assert_eq!(casts[0].card.object, spell);
        assert_eq!(
            casts[0].card.zone_change_count,
            origin.origin_zone_change_count
        );
        assert_eq!(casts[0].holder, player);
        assert!(casts[0].pay_life);
        assert_eq!(item.v4.mana_spent.0, 0);
        assert_eq!(item.discarded, discard.as_slice());
        assert_eq!(
            item.v4.paid_cost_refs,
            discard
                .map(|card| PaidCostRefV4::capture(state, card))
                .as_slice()
        );
        let history = &state.engine.event_history;
        let mut published = history.iter().filter_map(|event| match event {
            CommittedEvent::PublishedCastIdentityV1 { receipt } => Some(receipt),
            _ => None,
        });
        let receipt = published.next().unwrap();
        assert!(published.next().is_none());
        assert_eq!((receipt.spell, receipt.controller), (spell, player));
        assert_eq!(
            receipt.public_identity,
            mtg_kernel::cast_identity_v1::PublicIdentityV1::Known {
                card_def: id("Bitter Triumph")
            }
        );
        assert_eq!(receipt.origin_zone, Zone::Library);
        assert_eq!(
            receipt.origin_zone_change_count,
            origin.origin_zone_change_count
        );
        assert_eq!(receipt.stack_zone_change_count, contract.zone_change_count);
        assert_eq!(receipt.stack_item_id, item.v4.stack_item_id);
        assert_eq!(
            history
                .iter()
                .filter(|event| matches!(event, CommittedEvent::SpellCast { .. }))
                .count(),
            1
        );
        assert_eq!(
            history.get(receipt.spell_cast_history_index as usize),
            Some(&CommittedEvent::SpellCast {
                spell,
                controller: player
            })
        );
        assert_eq!(state.players[player.index()].spells_cast_this_turn, 1);
    }

    #[test]
    fn forced_and_explicit_payments_keep_the_normal_library_cast() {
        for player in [P0, P1] {
            for (life, hand_count, mode) in [
                (6, 0, Alternative),
                (5, 0, Alternative),
                (6, 1, Alternative),
                (5, 1, Alternative),
                (6, 1, Normal),
                (5, 1, Normal),
                (4, 1, Normal),
                (6, 2, Normal),
                (4, 2, Normal),
            ] {
                let (mut state, spell, target) = setup(
                    player,
                    life,
                    CITADEL,
                    &["Lightning Bolt", "Brainstorm"][..hand_count],
                );
                let hand = state.players[player.index()].hand.clone();
                assert_eq!(state.players[player.index()].mana_pool, [0; 6]);
                assert!(matches!(next(&mut state), Decision::CastSpellOrPass {
                    player: actor, castable_spells, ..
                } if actor == player && castable_spells == [spell]));
                assert_eq!(
                    answer(&mut state, Action::CastSpell(spell)),
                    Decision::ChooseTargets {
                        player,
                        spell,
                        remaining: 1,
                        legal_targets: vec![Target::Object(target)],
                        can_finish: false,
                    }
                );
                let pending = state.engine.pending_cast.as_ref().unwrap();
                assert_eq!(pending.cast_mode, None);
                assert_eq!(pending.source_contract.cast_method, CastMethodV4::Normal);
                let stack_id = state.stack[0].v4.stack_item_id;
                let mut result = answer(&mut state, Action::ChooseTarget(Target::Object(target)));
                if life >= 5 && !hand.is_empty() {
                    assert_eq!(
                        result,
                        Decision::ChooseCastMode {
                            player,
                            spell,
                            options: vec![Normal, Alternative]
                        }
                    );
                    assert!(payments(&state).is_empty());
                    result = answer(&mut state, Action::ChooseCastMode(mode));
                }
                if hand_count == 2 {
                    assert_eq!(
                        result,
                        Decision::Discard {
                            player,
                            count: 1,
                            choices: hand.clone()
                        }
                    );
                    assert!(payments(&state).is_empty());
                    result = answer(&mut state, Action::Discard(vec![hand[1]]));
                }
                let discard = (mode == Normal).then(|| *hand.last().unwrap());
                let additional = match discard {
                    Some(object) => CommittedEvent::ZoneChange {
                        object,
                        from: Zone::Hand,
                        to: Zone::Graveyard,
                        controller_before: player,
                    },
                    None => CommittedEvent::LifeLoss { player, amount: 3 },
                };
                let expected = [additional, CommittedEvent::LifeLoss { player, amount: 2 }];
                assert_eq!(payments(&state), expected);
                assert_eq!(state.stack[0].v4.stack_item_id, stack_id);
                check_stack(&state, player, spell, target, discard);
                let remaining = life - if discard.is_some() { 2 } else { 5 };
                let caster = &state.players[player.index()];
                assert_eq!(caster.life, remaining);
                assert_eq!(caster.mana_pool, [0; 6]);
                assert_eq!(
                    caster.hand,
                    hand[..hand_count - usize::from(discard.is_some())]
                );
                assert_eq!(caster.graveyard, discard.as_slice());
                assert_eq!(zone(&state, target), Zone::Battlefield);
                if remaining == 0 {
                    assert_eq!(
                        result,
                        Decision::GameOver {
                            winner: Some(player.opponent())
                        }
                    );
                    assert!(caster.has_lost);
                    assert_eq!(zone(&state, spell), Zone::Stack);
                    continue;
                }
                assert!(
                    matches!(result, Decision::CastSpellOrPass { player: p, .. } if p == player)
                );
                assert!(
                    matches!(answer(&mut state, Action::Pass), Decision::CastSpellOrPass { player: p, .. } if p == player.opponent())
                );
                assert!(matches!(
                    answer(&mut state, Action::Pass),
                    Decision::CastSpellOrPass { .. }
                ));
                assert!(state.stack.is_empty());
                assert_eq!(zone(&state, spell), Zone::Graveyard);
                assert_eq!(zone(&state, target), Zone::Graveyard);
                assert_eq!(state.players[player.index()].life, remaining);
                assert_eq!(payments(&state), expected);
            }
        }
    }

    #[test]
    fn insufficient_combined_life_or_missing_permission_refuses_before_announcement() {
        for player in [P0, P1] {
            for (life, grant, hand) in [
                (4, CITADEL, false),
                (1, CITADEL, true),
                (6, "Future Sight", false),
                (6, "Mystic Forge", true),
            ] {
                let (mut state, spell, _) = setup(
                    player,
                    life,
                    grant,
                    if hand { &["Lightning Bolt"] } else { &[] },
                );
                if grant != CITADEL {
                    pool(&mut state, player, &[ManaColor::B], 1);
                }
                assert!(!castable(&mut state, spell));
                let mut restored = reload(&state);
                assert_eq!(next(&mut restored), next(&mut state));
                for game in [&mut state, &mut restored] {
                    let before = game.clone();
                    assert!(engine::step(game, Action::CastSpell(spell)).is_err());
                    assert_eq!(*game, before);
                    assert_eq!(game.players[player.index()].library[0], spell);
                    assert!(payments(game).is_empty());
                }
            }
        }
    }

    fn view(state: &GameState, player: PlayerId) -> rl::ObservationV5 {
        let mut state = state.clone();
        rl::enable_public_shroud_v1(&mut state);
        let surface = mtg_kernel::policy_surface_v5::PolicySurfaceV5::new();
        rl::observe_policy_v5(&state, &surface, player, 0, 0, 0, 1).unwrap()
    }

    #[test]
    fn mode_actions_bind_the_caster_and_hidden_cards_stay_private() {
        for player in [P0, P1] {
            for mode in [Normal, Alternative] {
                check_hidden_cards(player, mode);
            }
        }
    }

    fn check_hidden_cards(player: PlayerId, mode: engine::CastMode) {
        let (mut state, spell, target) = setup(player, 6, CITADEL, &["Lightning Bolt", "Swamp"]);
        let (mut other, _, _) = setup(player, 6, CITADEL, &["Brainstorm", "Swamp"]);
        let discard = state.players[player.index()].hand[1];
        let opponent = player.opponent();
        let mut decision = next(&mut state);
        assert_eq!(next(&mut other), decision);
        assert_eq!(
            view(&state, player).known_library_cards[player.index()][0]
                .card
                .stable
                .arena_id,
            spell.0
        );
        assert!(view(&state, opponent).known_library_cards[player.index()].is_empty());
        let mut actions = vec![
            Action::CastSpell(spell),
            Action::ChooseTarget(Target::Object(target)),
            Action::ChooseCastMode(mode),
        ];
        if mode == Normal {
            actions.push(Action::Discard(vec![discard]));
        }
        for action in actions {
            assert_eq!(view(&state, opponent), view(&other, opponent));
            assert_ne!(view(&state, player).own_hand, view(&other, player).own_hand);
            if matches!(action, Action::ChooseCastMode(_)) {
                let prompt = SurfaceDecision::Decision(decision.clone());
                let actions = rl::legal_action_candidates_v1(&prompt, &state).unwrap();
                assert_eq!(
                    actions,
                    rl::legal_action_candidates_v1(&prompt, &reload(&state)).unwrap()
                );
                assert_eq!(actions.len(), 2);
                for (index, mode) in [Normal, Alternative].into_iter().enumerate() {
                    let record = &actions[index].record;
                    assert_eq!(record.selected_index as usize, index);
                    let ActionSemanticV1::ChooseCastMode {
                        actor,
                        source,
                        mode: offered,
                    } = &record.semantic
                    else {
                        panic!("expected cost choice")
                    };
                    assert_eq!(*actor, rl::PlayerSeatV1::from(player));
                    assert_eq!(source.arena_id, spell.0);
                    assert_eq!(*offered, mode);
                    assert_eq!(record.display_text, None);
                    rl::validate_selected_action(&actions, index, &record.stable_id).unwrap();
                    let wrong = rl::make_legal_action_v1(
                        record.selected_index,
                        ActionSemanticV1::ChooseCastMode {
                            actor: opponent.into(),
                            source: source.clone(),
                            mode,
                        },
                        None,
                    )
                    .unwrap();
                    assert!(
                        rl::validate_selected_action(&actions, index, &wrong.stable_id).is_err()
                    );
                }
            }
            decision = answer(&mut state, action.clone());
            act(&mut other, action);
            assert_eq!(next(&mut other), decision);
        }
        assert_eq!(view(&state, opponent), view(&other, opponent));
        assert_ne!(view(&state, player).own_hand, view(&other, player).own_hand);
        assert_eq!(
            zone(&state, discard),
            if mode == Normal {
                Zone::Graveyard
            } else {
                Zone::Hand
            }
        );
    }

    fn rejects_restored(state: &GameState, change: impl FnOnce(&mut GameState)) {
        let mut changed = state.clone();
        change(&mut changed);
        let mut restored = reload(&changed);
        assert!(matches!(
            engine::advance_until_decision(&mut restored),
            Decision::Halted { .. }
        ));
        assert_eq!(restored.players, changed.players);
        assert_eq!(restored.stack, changed.stack);
        assert_eq!(restored.engine.event_history, changed.engine.event_history);
    }

    #[test]
    fn restored_choices_require_the_original_grant_actor_and_payable_branch() {
        for player in [P0, P1] {
            let (mut empty, spell, _) = setup(player, 6, CITADEL, &[]);
            cast(&mut empty, spell, &[]);
            // A legacy discard seed must still have a card to pay with.
            rejects_restored(&empty, |s| {
                s.engine.pending_cast.as_mut().unwrap().cast_mode = Some(Normal)
            });
            let (mut state, spell, target) =
                setup(player, 6, CITADEL, &["Lightning Bolt", "Brainstorm"]);
            cast(&mut state, spell, &[]);
            assert!(matches!(next(&mut state), Decision::ChooseTargets { .. }));
            rejects_restored(&state, |s| {
                s.engine.pending_cast.as_mut().unwrap().cast_mode = Some(Alternative)
            });
            // The previous Citadel announcement already selected discard.
            let mut old = reload(&state);
            old.engine.pending_cast.as_mut().unwrap().cast_mode = Some(Normal);
            choose_target(&mut old, Target::Object(target));
            assert!(matches!(next(&mut old), Decision::Discard { .. }));
            rejects_restored(&old, |s| {
                s.engine.pending_cast.as_mut().unwrap().cast_mode = Some(Alternative)
            });
            rejects_restored(&old, |s| {
                s.engine.pending_discard.as_mut().unwrap().player = player.opponent()
            });
            let discard = old.players[player.index()].hand[0];
            assert!(matches!(
                answer(&mut old, Action::Discard(vec![discard])),
                Decision::CastSpellOrPass { .. }
            ));
            check_stack(&old, player, spell, target, Some(discard));
            assert_eq!(old.players[player.index()].life, 4);

            choose_target(&mut state, Target::Object(target));
            assert!(matches!(next(&mut state), Decision::ChooseCastMode { .. }));
            rejects_restored(&state, |s| {
                s.engine.pending_cast.as_mut().unwrap().controller = player.opponent()
            });
            rejects_restored(&state, |s| {
                s.eternal_v1.as_mut().unwrap().e5a.library_casts.clear()
            });
            rejects_restored(&state, |s| {
                s.eternal_v1.as_mut().unwrap().e5a.library_casts[0].holder = player.opponent()
            });
            rejects_restored(&state, |s| {
                s.eternal_v1.as_mut().unwrap().e5a.library_casts[0]
                    .card
                    .zone_change_count += 1
            });
            engine::step(&mut state, Action::ChooseCastMode(Alternative)).unwrap();
            assert!(payments(&state).is_empty());
            rejects_restored(&state, |s| s.players[player.index()].life = 4);
            rejects_restored(&state, |s| {
                s.eternal_v1.as_mut().unwrap().e5a.library_casts[0].pay_life = false
            });
            rejects_restored(&state, |s| {
                s.engine
                    .pending_cast
                    .as_mut()
                    .unwrap()
                    .additional_cost_discarded = Some(vec![discard])
            });
            assert!(matches!(next(&mut state), Decision::CastSpellOrPass { .. }));
            check_stack(&state, player, spell, target, None);
            rejects_restored(&state, |s| {
                let item = &mut s.stack[0].v4;
                item.cast_method = Some(CastMethodV4::Alternative);
                let contract = item.source_contract.as_mut().unwrap();
                contract.cast_method = CastMethodV4::Alternative;
                contract
                    .spell_cast_origin
                    .as_mut()
                    .unwrap()
                    .finalized_method = item.cast_method;
                s.objects.get_mut(spell).v4.spell_cast_origin = contract.spell_cast_origin;
            });
        }
    }

    #[test]
    fn an_available_mana_permission_does_not_replace_citadels_payment() {
        for player in [P0, P1] {
            let (mut state, spell, target) = setup(player, 6, CITADEL, &["Lightning Bolt"]);
            put(&mut state, player, "Future Sight", Zone::Battlefield);
            pool(&mut state, player, &[ManaColor::B], 1);
            let mana = state.players[player.index()].mana_pool;
            cast(&mut state, spell, &[Target::Object(target)]);
            assert!(matches!(next(&mut state), Decision::ChooseCastMode { .. }));
            // Even a payable discard and enough floating mana cannot change
            // the normal permission selected when the spell was announced.
            rejects_restored(&state, |s| {
                s.engine.pending_cast.as_mut().unwrap().cast_mode = Some(Normal);
                s.eternal_v1.as_mut().unwrap().e5a.library_casts[0].pay_life = false;
            });
            assert!(matches!(
                answer(&mut state, Action::ChooseCastMode(Alternative)),
                Decision::CastSpellOrPass { .. }
            ));
            check_stack(&state, player, spell, target, None);
            assert_eq!(state.players[player.index()].life, 1);
            assert_eq!(state.players[player.index()].mana_pool, mana);
        }
    }

    #[test]
    fn ordinary_library_mana_permission_cannot_substitute_the_life_branch() {
        for player in [P0, P1] {
            let (mut state, spell, target) = setup(player, 6, "Future Sight", &["Lightning Bolt"]);
            let discard = state.players[player.index()].hand[0];
            pool(&mut state, player, &[ManaColor::B], 1);
            cast(&mut state, spell, &[Target::Object(target)]);
            rejects_restored(&state, |s| {
                s.engine.pending_cast.as_mut().unwrap().cast_mode = Some(Alternative)
            });
            rejects_restored(&state, |s| {
                s.engine.pending_cast.as_mut().unwrap().cast_mode = Some(Alternative);
                s.eternal_v1.as_mut().unwrap().e5a.library_casts[0].pay_life = true;
            });
            let mut restored = reload(&state);
            settled(&mut state);
            settled(&mut restored);
            assert_eq!(state, restored);
            assert_eq!(state.players[player.index()].life, 6);
            assert_eq!(state.players[player.index()].mana_pool, [0; 6]);
            assert_eq!(zone(&state, discard), Zone::Graveyard);
            assert_eq!(zone(&state, target), Zone::Graveyard);
        }
    }
}

#[test]
fn citadel_life_payment_does_not_offer_a_printed_library_tap_payment() {
    use mtg_kernel::state::CastMethodV4;

    for (name, payer, color) in [
        ("Martyr's Soul", "Thraben Inspector", ManaColor::W),
        ("Kappa Cannoneer", "Voltaic Key", ManaColor::U),
    ] {
        let mut state = islands();
        put(&mut state, P0, "Bolas's Citadel", Zone::Battlefield);
        let tapper = put(&mut state, P0, payer, Zone::Battlefield);
        let spell = put(&mut state, P0, name, Zone::Library);
        // Either printed tap payment would be affordable with an ordinary
        // permission. The Citadel alone only permits the life payment.
        pool(&mut state, P0, &[color], 4);
        let mana_before = state.players[0].mana_pool;
        let life_after = state.players[0].life - i32::from(def(name).mana_value);
        cast(&mut state, spell, &[]);
        assert!(matches!(next(&mut state), Decision::CastSpellOrPass { .. }));
        assert_eq!(state.stack[0].v4.cast_method, Some(CastMethodV4::Normal));
        assert_eq!(state.players[0].life, life_after);
        assert_eq!(state.players[0].mana_pool, mana_before);
        assert!(!state.objects.get(tapper).tapped);

        // Keep the recorded life payment and relabel every live copy of
        // the method. A printed tap cost cannot justify this cast.
        let mut changed = state.clone();
        let item = &mut changed.stack[0].v4;
        item.cast_method = Some(CastMethodV4::Alternative);
        let contract = item.source_contract.as_mut().unwrap();
        contract.cast_method = CastMethodV4::Alternative;
        contract
            .spell_cast_origin
            .as_mut()
            .unwrap()
            .finalized_method = item.cast_method;
        changed
            .objects
            .get_mut(spell)
            .v4
            .spell_cast_origin
            .as_mut()
            .unwrap()
            .finalized_method = item.cast_method;
        assert!(matches!(
            engine::advance_until_decision(&mut changed),
            Decision::Halted { .. }
        ));

        let mut restored: GameState =
            serde_json::from_slice(&serde_json::to_vec(&state).unwrap()).unwrap();
        settled(&mut restored);
        assert_eq!(zone(&restored, spell), Zone::Battlefield);
        assert_eq!(restored.players[0].mana_pool, mana_before);
        assert_eq!(restored.players[0].life, life_after);
    }
}

#[test]
fn future_sight_and_citadel_keep_library_convoke_and_life_as_separate_choices() {
    use mtg_kernel::engine::CastMode;
    use mtg_kernel::state::CastMethodV4;
    for player in [P0, P1] {
        let mut state = islands();
        state.active_player = player;
        state.priority_player = player;
        put(&mut state, player, "Bolas's Citadel", Zone::Battlefield);
        put(&mut state, player, "Future Sight", Zone::Battlefield);
        let inspector = put(&mut state, player, "Thraben Inspector", Zone::Battlefield);
        let soul = put(&mut state, player, "Martyr's Soul", Zone::Library);
        pool(&mut state, player, &[ManaColor::W], 1);
        let before = state.players[player.index()].mana_pool;
        cast(&mut state, soul, &[]);
        let prompt = next(&mut state);
        assert!(matches!(&prompt, Decision::ChooseCastMode { options, .. }
            if options == &[CastMode::Normal, CastMode::Alternative]));
        let mut normal: GameState =
            serde_json::from_slice(&serde_json::to_vec(&state).unwrap()).unwrap();
        assert_eq!(next(&mut normal), prompt);
        act(&mut normal, Action::ChooseCastMode(CastMode::Normal));
        settled(&mut normal);
        assert_eq!(normal.players[player.index()].life, 17);
        assert_eq!(normal.players[player.index()].mana_pool, before);
        assert!(!normal.objects.get(inspector).tapped);
        assert_eq!(zone(&normal, soul), Zone::Battlefield);

        act(&mut state, Action::ChooseCastMode(CastMode::Alternative));
        assert!(matches!(next(&mut state), Decision::ChooseEffectTargets {
            legal_targets, can_finish: false, ..
        } if legal_targets.contains(&Target::Object(inspector))));
        act(
            &mut state,
            Action::ChooseEffectTarget(Target::Object(inspector)),
        );
        act(&mut state, Action::FinishEffectSelection);
        assert!(matches!(next(&mut state), Decision::CastSpellOrPass { .. }));
        assert_eq!(
            state.stack[0].v4.cast_method,
            Some(CastMethodV4::Alternative)
        );
        assert!(state.objects.get(inspector).tapped);
        assert_eq!(state.players[player.index()].life, 20);
        assert_eq!(state.players[player.index()].mana_pool, [0; 6]);
        let mut restored: GameState =
            serde_json::from_slice(&serde_json::to_vec(&state).unwrap()).unwrap();
        settled(&mut restored);
        assert_eq!(zone(&restored, soul), Zone::Battlefield);
    }
}

#[test]
fn future_sight_restores_force_of_will_before_targeting_and_charges_full_mana() {
    use mtg_kernel::engine::CastMode;
    use mtg_kernel::state::CastMethodV4;

    for blue_in_hand in [false, true] {
        let mut state = islands();
        put(&mut state, P0, "Future Sight", Zone::Battlefield);
        let force = put(&mut state, P0, "Force of Will", Zone::Library);
        if blue_in_hand {
            put(&mut state, P0, "Brainstorm", Zone::Hand);
        }
        state.priority_player = P1;
        let bolt = put(&mut state, P1, "Lightning Bolt", Zone::Hand);
        pool(&mut state, P1, &[ManaColor::R], 0);
        cast(&mut state, bolt, &[Target::Player(P0)]);
        act(&mut state, Action::Pass);
        pool(&mut state, P0, &[ManaColor::U; 2], 3);
        cast(&mut state, force, &[]);
        assert!(
            matches!(next(&mut state), Decision::ChooseTargets { spell, .. } if spell == force)
        );
        // The original announcement records None before target selection.
        assert_eq!(state.engine.pending_cast.as_ref().unwrap().cast_mode, None);
        let bytes = serde_json::to_vec(&state).unwrap();
        let mut forged: GameState = serde_json::from_slice(&bytes).unwrap();
        forged.engine.pending_cast.as_mut().unwrap().cast_mode = Some(CastMode::Alternative);
        assert!(matches!(
            engine::advance_until_decision(&mut forged),
            Decision::Halted { .. }
        ));

        let mut restored: GameState = serde_json::from_slice(&bytes).unwrap();
        choose_target(&mut restored, Target::Object(bolt));
        assert!(matches!(
            next(&mut restored),
            Decision::CastSpellOrPass { .. }
        ));
        assert_eq!(
            restored.stack.last().unwrap().v4.cast_method,
            Some(CastMethodV4::Normal)
        );
        assert_eq!(restored.players[0].mana_pool, [0; 6]);
        settled(&mut restored);
        assert_eq!(zone(&restored, force), Zone::Graveyard);
        assert_eq!(zone(&restored, bolt), Zone::Graveyard);
        assert_eq!(restored.players[0].life, 20);
        assert_eq!(restored.players[0].hand.len(), usize::from(blue_in_hand));
    }
}

/// A spell with its own alternative cost (Force of Will) cast from the top
/// through Bolas's Citadel pays life equal to its mana value, with no cost
/// choice, and keeps its target through the cast.
#[test]
fn bolas_citadel_casts_force_of_will_from_the_top_for_life() {
    let mut state = islands();
    put(&mut state, P0, "Bolas's Citadel", Zone::Battlefield);
    let force = put(&mut state, P0, "Force of Will", Zone::Library);
    put(&mut state, P0, "Brainstorm", Zone::Hand);
    state.priority_player = P1;
    let bolt = put(&mut state, P1, "Lightning Bolt", Zone::Hand);
    pool(&mut state, P1, &[ManaColor::R], 0);
    cast(&mut state, bolt, &[Target::Player(P0)]);
    assert!(matches!(
        next(&mut state),
        Decision::CastSpellOrPass { player: P1, .. }
    ));
    act(&mut state, Action::Pass);
    cast(&mut state, force, &[Target::Object(bolt)]);
    settled(&mut state);
    assert_eq!(zone(&state, force), Zone::Graveyard);
    assert_eq!(
        zone(&state, bolt),
        Zone::Graveyard,
        "the Bolt was countered"
    );
    assert_eq!(
        state.players[0].life, 15,
        "five life for Force of Will and no Bolt damage"
    );
    assert_eq!(state.players[0].hand.len(), 1, "no blue card was exiled");
}

#[test]
fn yawgmoths_will_casts_and_plays_from_the_graveyard_and_exiles_instead() {
    let mut state = islands();
    let will = put(&mut state, P0, "Yawgmoth's Will", Zone::Hand);
    let ritual = put(&mut state, P0, "Dark Ritual", Zone::Graveyard);
    let land = put(&mut state, P0, "Swamp", Zone::Graveyard);
    pool(&mut state, P0, &[ManaColor::B], 2);
    cast(&mut state, will, &[]);
    settled(&mut state);
    assert_eq!(zone(&state, will), Zone::Exile, "it exiles itself");
    pool(&mut state, P0, &[ManaColor::B], 0);
    cast(&mut state, ritual, &[]);
    settled(&mut state);
    assert_eq!(zone(&state, ritual), Zone::Exile);
    assert!(playable_land(&mut state, land));
    act(&mut state, Action::PlayLand(land));
    assert_eq!(zone(&state, land), Zone::Battlefield);
    // Another card put into the graveyard is exiled instead.
    let key = put(&mut state, P0, "Voltaic Key", Zone::Battlefield);
    mtg_kernel::event::propose_and_commit(
        &mut state,
        mtg_kernel::event::ProposedEvent::zone_change(key, Zone::Graveyard),
    );
    assert_eq!(zone(&state, key), Zone::Exile);
    // Next turn the permission and the replacement are over.
    to_main(&mut state, P1);
    let other = put(&mut state, P0, "Voltaic Key", Zone::Battlefield);
    mtg_kernel::event::propose_and_commit(
        &mut state,
        mtg_kernel::event::ProposedEvent::zone_change(other, Zone::Graveyard),
    );
    assert_eq!(zone(&state, other), Zone::Graveyard);
}

#[test]
fn vampiric_tutor_puts_the_card_on_top_known_only_to_its_controller() {
    let mut state = islands();
    let tutor = put(&mut state, P0, "Vampiric Tutor", Zone::Hand);
    let wanted = state.players[0].library[10];
    pool(&mut state, P0, &[ManaColor::B], 0);
    cast(&mut state, tutor, &[]);
    settle_with(&mut state, |_, decision| match decision {
        Decision::ChooseEffectTargets { legal_targets, .. }
            if legal_targets.contains(&Target::Object(wanted)) =>
        {
            Action::ChooseEffectTarget(Target::Object(wanted))
        }
        other => first_answer(other),
    });
    assert_eq!(state.players[0].library[0], wanted);
    assert_eq!(state.players[0].life, 18);
    assert!(state
        .known_library_cards(P0, P0)
        .iter()
        .any(|entry| entry.object == wanted && entry.position == 0));
    assert!(!state
        .known_library_cards(P1, P0)
        .iter()
        .any(|entry| entry.object == wanted));
}

#[test]
fn vampiric_tutor_and_beseech_the_mirror_must_find_a_card_in_a_nonempty_library() {
    // "Search your library for a card": a library with a card in it always
    // has one to find (701.23d), so the search cannot finish with nothing.
    let mut state = islands();
    let tutor = put(&mut state, P0, "Vampiric Tutor", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::B], 0);
    cast(&mut state, tutor, &[]);
    match settle(&mut state) {
        Some(Decision::ChooseEffectTargets {
            player,
            min_targets,
            can_finish,
            ..
        }) => {
            assert_eq!(player, P0);
            assert_eq!(min_targets, 1);
            assert!(!can_finish);
        }
        other => panic!("expected Vampiric Tutor's search, got {other:?}"),
    }
    assert!(engine::step(&mut state, Action::FinishEffectSelection).is_err());
    settle_first(&mut state);
    assert_eq!(state.players[0].life, 18);

    let mut state = islands();
    let beseech = put(&mut state, P0, "Beseech the Mirror", Zone::Hand);
    let ritual = put(&mut state, P0, "Dark Ritual", Zone::Library);
    pool(
        &mut state,
        P0,
        &[ManaColor::B, ManaColor::B, ManaColor::B],
        1,
    );
    act(&mut state, Action::CastSpell(beseech));
    let mut searched = false;
    settle_with(&mut state, |_, decision| match decision {
        Decision::ChooseEffectTargets {
            legal_targets,
            min_targets,
            can_finish,
            ..
        } if legal_targets.contains(&Target::Object(ritual)) => {
            assert_eq!(min_targets, 1);
            assert!(!can_finish, "Beseech the Mirror's search must find a card");
            searched = true;
            Action::ChooseEffectTarget(Target::Object(ritual))
        }
        other => first_answer(other),
    });
    assert!(searched);
    assert_eq!(zone(&state, ritual), Zone::Hand);
}

#[test]
fn beseech_the_mirror_finds_a_card_and_casts_it_free_when_bargained() {
    // Not bargained: the card goes to the hand.
    let mut state = islands();
    let beseech = put(&mut state, P0, "Beseech the Mirror", Zone::Hand);
    let ritual = put(&mut state, P0, "Dark Ritual", Zone::Library);
    pool(
        &mut state,
        P0,
        &[ManaColor::B, ManaColor::B, ManaColor::B],
        1,
    );
    act(&mut state, Action::CastSpell(beseech));
    settle_with(&mut state, |_, decision| match decision {
        Decision::ChooseEffectTargets { legal_targets, .. }
            if legal_targets.contains(&Target::Object(ritual)) =>
        {
            Action::ChooseEffectTarget(Target::Object(ritual))
        }
        other => first_answer(other),
    });
    assert_eq!(zone(&state, ritual), Zone::Hand);

    // Bargained (a sacrificed artifact): the card may be cast for free.
    let mut state = islands();
    let beseech = put(&mut state, P0, "Beseech the Mirror", Zone::Hand);
    let key = put(&mut state, P0, "Voltaic Key", Zone::Battlefield);
    let ritual = put(&mut state, P0, "Dark Ritual", Zone::Library);
    pool(
        &mut state,
        P0,
        &[ManaColor::B, ManaColor::B, ManaColor::B],
        1,
    );
    act(&mut state, Action::CastSpell(beseech));
    let mut cast_offered = false;
    settle_with(&mut state, |state, decision| match decision {
        // Pay the bargain.
        Decision::ChooseEffectOption { source, .. } if source == beseech => {
            Action::ChooseEffectOption(1)
        }
        Decision::ChooseCostTargets { candidates, .. } => {
            assert!(candidates.contains(&key));
            Action::ChooseCostTarget(key)
        }
        Decision::ChooseEffectTargets { legal_targets, .. }
            if legal_targets.contains(&Target::Object(ritual)) =>
        {
            if zone(state, ritual) == Zone::Hand {
                cast_offered = true;
            }
            Action::ChooseEffectTarget(Target::Object(ritual))
        }
        other => first_answer(other),
    });
    assert!(cast_offered, "the free cast was offered");
    assert_eq!(zone(&state, key), Zone::Graveyard);
    assert_eq!(zone(&state, ritual), Zone::Graveyard, "cast and resolved");
    assert_eq!(mana(&state, P0, ManaColor::B), 3);
}

#[test]
fn beseech_the_mirror_bargains_while_leyline_of_the_void_exiles_the_sacrifice() {
    // An opponent's Leyline of the Void exiles the sacrificed artifact
    // instead; the bargain is still paid (a seeded best-of-three game halted
    // here when the payment record had to name a graveyard).
    let mut state = islands();
    put(&mut state, P1, "Leyline of the Void", Zone::Battlefield);
    let beseech = put(&mut state, P0, "Beseech the Mirror", Zone::Hand);
    let key = put(&mut state, P0, "Voltaic Key", Zone::Battlefield);
    let ritual = put(&mut state, P0, "Dark Ritual", Zone::Library);
    pool(
        &mut state,
        P0,
        &[ManaColor::B, ManaColor::B, ManaColor::B],
        1,
    );
    act(&mut state, Action::CastSpell(beseech));
    let mut cast_offered = false;
    settle_with(&mut state, |state, decision| match decision {
        Decision::ChooseEffectOption { source, .. } if source == beseech => {
            Action::ChooseEffectOption(1)
        }
        Decision::ChooseCostTargets { candidates, .. } => {
            assert!(candidates.contains(&key));
            Action::ChooseCostTarget(key)
        }
        Decision::ChooseEffectTargets { legal_targets, .. }
            if legal_targets.contains(&Target::Object(ritual)) =>
        {
            if zone(state, ritual) == Zone::Hand {
                cast_offered = true;
            }
            Action::ChooseEffectTarget(Target::Object(ritual))
        }
        other => first_answer(other),
    });
    assert_eq!(
        zone(&state, key),
        Zone::Exile,
        "Leyline exiled the sacrifice"
    );
    assert!(cast_offered, "the bargained free cast was offered");
    // Leyline exiles the resolved Ritual and Beseech too.
    assert_eq!(zone(&state, ritual), Zone::Exile, "cast and resolved");
    assert_eq!(mana(&state, P0, ManaColor::B), 3);
}

#[test]
fn extrapolate_the_impossible_finds_nothing_outside_a_best_of_one_game() {
    let mut state = islands();
    let extrapolate = put(&mut state, P0, "Extrapolate the Impossible", Zone::Hand);
    let hand = state.players[0].hand.len();
    pool(&mut state, P0, &[ManaColor::B], 1);
    cast(&mut state, extrapolate, &[]);
    settled(&mut state);
    assert_eq!(zone(&state, extrapolate), Zone::Graveyard);
    assert_eq!(state.players[0].hand.len(), hand - 1);
}

// ---- Spells --------------------------------------------------------------------

#[test]
fn chalice_of_the_void_enters_with_x_counters_and_counters_matching_spells() {
    let mut state = islands();
    let chalice = put(&mut state, P0, "Chalice of the Void", Zone::Hand);
    pool(&mut state, P0, &[], 2);
    act(&mut state, Action::CastSpell(chalice));
    match next(&mut state) {
        Decision::ChooseEffectOption { option_count, .. } => {
            assert_eq!(option_count, 2, "X is 0 or 1");
            act(&mut state, Action::ChooseEffectOption(1));
        }
        other => panic!("expected the X choice, got {other:?}"),
    }
    settled(&mut state);
    assert_eq!(zone(&state, chalice), Zone::Battlefield);
    assert_eq!(state.objects.get(chalice).counters.charge, 1);

    // P1's mana value 1 spell is countered; a mana value 2 spell is not.
    state.priority_player = P1;
    let bolt = put(&mut state, P1, "Lightning Bolt", Zone::Hand);
    pool(&mut state, P1, &[ManaColor::R], 0);
    cast(&mut state, bolt, &[Target::Player(P0)]);
    settled(&mut state);
    assert_eq!(zone(&state, bolt), Zone::Graveyard);
    assert_eq!(state.players[0].life, 20, "countered");
    state.priority_player = P1;
    let monolith = put(&mut state, P1, "Grim Monolith", Zone::Hand);
    pool(&mut state, P1, &[], 2);
    state.active_player = P1;
    cast(&mut state, monolith, &[]);
    settled(&mut state);
    assert_eq!(zone(&state, monolith), Zone::Battlefield);
}

#[test]
fn flash_puts_a_creature_onto_the_battlefield_and_sacrifices_it_unless_paid() {
    for pay in [true, false] {
        let mut state = islands();
        let flash = put(&mut state, P0, "Flash", Zone::Hand);
        let raker = put(&mut state, P0, "Glaring Fleshraker", Zone::Hand);
        pool(&mut state, P0, &[ManaColor::U, ManaColor::C], 1);
        cast(&mut state, flash, &[]);
        settle_with(&mut state, |_, decision| match decision {
            Decision::ChooseEffectTargets { legal_targets, .. }
                if legal_targets.contains(&Target::Object(raker)) =>
            {
                Action::ChooseEffectTarget(Target::Object(raker))
            }
            Decision::ChooseEffectOption { option_count, .. } => {
                assert_eq!(option_count, 2);
                Action::ChooseEffectOption(if pay { 0 } else { 1 })
            }
            other => first_answer(other),
        });
        let expected = if pay {
            Zone::Battlefield
        } else {
            Zone::Graveyard
        };
        assert_eq!(zone(&state, raker), expected, "pay {pay}");
        if pay {
            assert_eq!(mana(&state, P0, ManaColor::C), 0, "{{2}}{{C}} less {{2}}");
        }
    }
}

// ---- Flash's sacrifice keeps the creature's entry triggers (#1207) -------------

/// How P0 answers Flash's payment choice.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum FlashAnswer {
    /// Pays the reduced cost with mana in the pool.
    Pay,
    /// Chooses the sacrifice.
    Sacrifice,
    /// Chooses to pay without the mana: the creature is sacrificed.
    PayUnaffordable,
}

/// P1, the active player, has just cast a spell. P1 passes, P0 casts Flash
/// in response and lets it resolve, putting `creature` onto the
/// battlefield, up to Flash's payment choice. `creature_mana` (colored,
/// colorless) is added to P0's pool once Flash is on the stack. Checks that no trigger of the
/// creature was chosen or placed before the payment, then answers it.
/// Returns Flash and the creature's battlefield generation.
fn flash_in_response(
    state: &mut GameState,
    creature: ObjectId,
    creature_mana: (&[ManaColor], u8),
    answer: FlashAnswer,
    reload: bool,
) -> (ObjectId, u32) {
    let flash = put(state, P0, "Flash", Zone::Hand);
    match next(state) {
        Decision::CastSpellOrPass { player, .. } => assert_eq!(player, P1),
        other => panic!("expected P1's priority after its cast, got {other:?}"),
    }
    act(state, Action::Pass);
    pool(state, P0, &[ManaColor::U], 1);
    cast(state, flash, &[]);
    pool(state, P0, creature_mana.0, creature_mana.1);
    let mut chosen = false;
    let mut offered = false;
    for _ in 0..12 {
        match next(state) {
            Decision::CastSpellOrPass { .. } if !chosen => act(state, Action::Pass),
            Decision::ChooseEffectTargets {
                player,
                source,
                legal_targets,
                ..
            } if !chosen => {
                assert_eq!((player, source), (P0, flash));
                assert!(legal_targets.contains(&Target::Object(creature)));
                act(state, Action::ChooseEffectTarget(Target::Object(creature)));
                chosen = true;
            }
            Decision::ChooseEffectTargets {
                source,
                can_finish: true,
                ..
            } if chosen && source == flash => act(state, Action::FinishEffectSelection),
            Decision::ChooseEffectOption {
                player,
                source,
                option_count,
            } if chosen => {
                assert_eq!((player, source, option_count), (P0, flash, 2));
                offered = true;
                break;
            }
            other => panic!("unexpected decision while Flash resolves: {other:?}"),
        }
    }
    assert!(offered, "Flash never offered its payment choice");
    // The creature is on the battlefield; its entry trigger waits for Flash
    // to finish: nothing is chosen or placed before the payment choice.
    assert_eq!(zone(state, creature), Zone::Battlefield);
    assert_eq!(state.objects.get(creature).controller, P0);
    assert!(state.engine.pending_triggers.is_empty());
    assert!(state.stack.iter().all(|row| row.source != creature));
    let generation = state.objects.get(creature).zone_change_count;
    if reload {
        let saved = serde_json::to_vec(&*state).unwrap();
        *state = serde_json::from_slice(&saved).unwrap();
    }
    act(
        state,
        Action::ChooseEffectOption(match answer {
            FlashAnswer::Pay | FlashAnswer::PayUnaffordable => 0,
            FlashAnswer::Sacrifice => 1,
        }),
    );
    (flash, generation)
}

/// The stack, bottom first, as (source, controller, kind).
fn stack_rows(state: &GameState) -> Vec<(ObjectId, PlayerId, StackItemKind)> {
    state
        .stack
        .iter()
        .map(|row| (row.source, row.controller, row.kind))
        .collect()
}

/// After Flash's payment choice, the next decision is P0's target choice
/// for `source`'s entry trigger: no priority window comes first. Answers
/// `target`, then checks P1 receives priority with the trigger above
/// `spell`, keeping its battlefield source incarnation.
fn entry_trigger_above(
    state: &mut GameState,
    source: ObjectId,
    generation: u32,
    spell: ObjectId,
    target: ObjectId,
) -> Vec<Target> {
    let legal = match next(state) {
        Decision::ChooseTargets {
            player,
            spell: chooser,
            legal_targets,
            ..
        } => {
            assert_eq!((player, chooser), (P0, source));
            legal_targets
        }
        other => panic!("expected the entry trigger's target choice, got {other:?}"),
    };
    assert!(legal.contains(&Target::Object(target)), "{legal:?}");
    act(state, Action::ChooseTarget(Target::Object(target)));
    match next(state) {
        Decision::CastSpellOrPass { player, .. } => assert_eq!(player, P1),
        other => panic!("expected the active player's priority, got {other:?}"),
    }
    assert_eq!(
        stack_rows(state),
        vec![
            (spell, P1, StackItemKind::Spell),
            (source, P0, StackItemKind::TriggeredAbility),
        ]
    );
    let trigger = &state.stack[1];
    assert_eq!(trigger.targets, vec![Target::Object(target)]);
    let origin = trigger
        .v4
        .ability_source_contract
        .expect("the entry trigger keeps its source incarnation");
    assert_eq!(
        (
            origin.source,
            origin.controller,
            origin.zone,
            origin.zone_change_count
        ),
        (source, P0, Zone::Battlefield, generation)
    );
    legal
}

/// P1 casts Reanimate on P0's Dryad Arbor; P0 answers with Flash for
/// Karmic Guide. Returns Reanimate, the Arbor and the Guide.
fn reanimate_on_arbor(torpor_orb: bool) -> (GameState, ObjectId, ObjectId, ObjectId) {
    let mut state = islands();
    opponents_main_phase(&mut state);
    if torpor_orb {
        put(&mut state, P1, "Torpor Orb", Zone::Battlefield);
    }
    let arbor = put(&mut state, P0, "Dryad Arbor", Zone::Graveyard);
    let guide = put(&mut state, P0, "Karmic Guide", Zone::Hand);
    let reanimate = put(&mut state, P1, "Reanimate", Zone::Hand);
    pool(&mut state, P1, &[ManaColor::B], 0);
    cast(&mut state, reanimate, &[Target::Object(arbor)]);
    (state, reanimate, arbor, guide)
}

fn karmic_guide_over_reanimate(answer: FlashAnswer, reload: bool) {
    let label = format!("{answer:?}, reload {reload}");
    let (mut state, reanimate, arbor, guide) = reanimate_on_arbor(false);
    // Karmic Guide costs {3}{W}{W}; Flash reduces it by {2}.
    const WW: [ManaColor; 2] = [ManaColor::W, ManaColor::W];
    let creature_mana = if answer == FlashAnswer::Pay {
        (&WW[..], 1)
    } else {
        (&WW[..0], 0)
    };
    let (flash, generation) = flash_in_response(&mut state, guide, creature_mana, answer, reload);
    let legal = entry_trigger_above(&mut state, guide, generation, reanimate, arbor);
    assert_eq!(zone(&state, flash), Zone::Graveyard, "{label}");
    if answer == FlashAnswer::Pay {
        // The paid Guide stays, so only the Arbor is a creature card in
        // P0's graveyard.
        assert_eq!(zone(&state, guide), Zone::Battlefield, "{label}");
        assert_eq!(legal, vec![Target::Object(arbor)], "{label}");
        assert_eq!(mana(&state, P0, ManaColor::W), 0, "{label}");
        assert_eq!(mana(&state, P0, ManaColor::C), 0, "{label}");
    } else {
        // The sacrificed Guide is a newly legal target of its own trigger,
        // chosen only after Flash finishes.
        assert_eq!(zone(&state, guide), Zone::Graveyard, "{label}");
        assert_eq!(legal.len(), 2, "{label}: {legal:?}");
        assert!(legal.contains(&Target::Object(guide)), "{label}");
    }
    settled(&mut state);
    // The Guide's trigger returns the Arbor to P0, so Reanimate's only
    // target is gone and it does nothing.
    assert_eq!(zone(&state, arbor), Zone::Battlefield, "{label}");
    assert_eq!(state.objects.get(arbor).controller, P0, "{label}");
    assert_eq!(controls(&state, P1, "Dryad Arbor"), 0, "{label}");
    assert_eq!(zone(&state, reanimate), Zone::Graveyard, "{label}");
    let guide_zone = if answer == FlashAnswer::Pay {
        Zone::Battlefield
    } else {
        Zone::Graveyard
    };
    assert_eq!(zone(&state, guide), guide_zone, "{label}");
}

#[test]
fn flash_sacrifice_keeps_karmic_guides_entry_trigger_above_reanimate() {
    for reload in [false, true] {
        karmic_guide_over_reanimate(FlashAnswer::Sacrifice, reload);
    }
}

#[test]
fn flash_unpayable_cost_keeps_karmic_guides_entry_trigger_above_reanimate() {
    for reload in [false, true] {
        karmic_guide_over_reanimate(FlashAnswer::PayUnaffordable, reload);
    }
}

#[test]
fn flash_paid_karmic_guide_targets_once_flash_finishes() {
    for reload in [false, true] {
        karmic_guide_over_reanimate(FlashAnswer::Pay, reload);
    }
}

/// P1 casts Show and Tell; P0 answers with Flash for Karmic Guide and
/// sacrifices it, by choice or for want of mana. With Show and Tell on top
/// once Flash leaves the stack, a linked operation is possible, and the
/// Guide's entry must still trigger: P0 chooses between the Arbor and the
/// newly dead Guide before any priority, the trigger sits above Show and
/// Tell and returns the Arbor, and Show and Tell is still waiting.
#[test]
fn flash_sacrifice_over_show_and_tell_keeps_karmic_guides_entry_trigger() {
    for answer in [FlashAnswer::Sacrifice, FlashAnswer::PayUnaffordable] {
        for reload in [false, true] {
            let label = format!("{answer:?}, reload {reload}");
            let mut state = islands();
            opponents_main_phase(&mut state);
            let arbor = put(&mut state, P0, "Dryad Arbor", Zone::Graveyard);
            let guide = put(&mut state, P0, "Karmic Guide", Zone::Hand);
            let show = put(&mut state, P1, "Show and Tell", Zone::Hand);
            pool(&mut state, P1, &[ManaColor::U], 2);
            cast(&mut state, show, &[]);
            let (flash, generation) =
                flash_in_response(&mut state, guide, (&[], 0), answer, reload);
            let legal = entry_trigger_above(&mut state, guide, generation, show, arbor);
            assert_eq!(legal.len(), 2, "{label}: {legal:?}");
            assert!(legal.contains(&Target::Object(guide)), "{label}");
            assert_eq!(zone(&state, guide), Zone::Graveyard, "{label}");
            assert_eq!(zone(&state, flash), Zone::Graveyard, "{label}");
            pass_until(&mut state, |s| s.stack.len() == 1);
            assert_eq!(zone(&state, arbor), Zone::Battlefield, "{label}");
            assert_eq!(state.objects.get(arbor).controller, P0, "{label}");
            assert_eq!(
                stack_rows(&state),
                vec![(show, P1, StackItemKind::Spell)],
                "{label}"
            );
            assert_eq!(zone(&state, show), Zone::Stack, "{label}");
        }
    }
}

#[test]
fn torpor_orb_still_stops_the_entry_trigger_of_a_creature_flash_sacrifices() {
    for answer in [FlashAnswer::Sacrifice, FlashAnswer::PayUnaffordable] {
        let (mut state, reanimate, arbor, guide) = reanimate_on_arbor(true);
        flash_in_response(&mut state, guide, (&[], 0), answer, false);
        match next(&mut state) {
            Decision::CastSpellOrPass { player, .. } => assert_eq!(player, P1, "{answer:?}"),
            other => panic!("{answer:?}: expected priority with no trigger, got {other:?}"),
        }
        assert_eq!(
            stack_rows(&state),
            vec![(reanimate, P1, StackItemKind::Spell)],
            "{answer:?}"
        );
        assert!(state.engine.pending_triggers.is_empty(), "{answer:?}");
        assert_eq!(zone(&state, guide), Zone::Graveyard, "{answer:?}");
        settled(&mut state);
        assert_eq!(zone(&state, arbor), Zone::Battlefield, "{answer:?}");
        assert_eq!(state.objects.get(arbor).controller, P1, "{answer:?}");
    }
}

/// P1 casts Mental Note; P0 answers with Flash for Spellstutter Sprite and
/// sacrifices it. With another Faerie, the Sprite's trigger counts one
/// Faerie as its target is chosen after Flash, and counters the one-mana
/// spell; without one, it counts none and has no legal target.
#[test]
fn flash_sacrificed_spellstutter_sprite_counts_the_faeries_that_remain() {
    for (other_faerie, reload) in [(true, false), (true, true), (false, false), (false, true)] {
        let label = format!("other Faerie {other_faerie}, reload {reload}");
        let mut state = islands();
        opponents_main_phase(&mut state);
        if other_faerie {
            put(&mut state, P0, "Spellstutter Sprite", Zone::Battlefield);
        }
        let sprite = put(&mut state, P0, "Spellstutter Sprite", Zone::Hand);
        let note = put(&mut state, P1, "Mental Note", Zone::Hand);
        pool(&mut state, P1, &[ManaColor::U], 0);
        cast(&mut state, note, &[]);
        let draws = state.players[P1.index()].draws_this_turn;
        // Mental Note mills P1's top two cards, then draws the third.
        let library = state.players[P1.index()].library.clone();
        let (milled, drawn) = ([library[0], library[1]], library[2]);
        let first = usize::from(reload);
        let (_, generation) =
            flash_in_response(&mut state, sprite, (&[], 0), FlashAnswer::Sacrifice, reload);
        if other_faerie {
            let legal = entry_trigger_above(&mut state, sprite, generation, note, note);
            assert_eq!(legal, vec![Target::Object(note)], "{label}");
        } else {
            match next(&mut state) {
                Decision::CastSpellOrPass { player, .. } => assert_eq!(player, P1, "{label}"),
                other => panic!("{label}: expected priority with no trigger, got {other:?}"),
            }
            assert_eq!(
                stack_rows(&state),
                vec![(note, P1, StackItemKind::Spell)],
                "{label}"
            );
        }
        assert_eq!(zone(&state, sprite), Zone::Graveyard, "{label}");
        if !other_faerie {
            // Mental Note resolves: P1 orders the two milled cards into
            // the graveyard, the one choice this resolution makes.
            match settle(&mut state) {
                Some(Decision::ChooseEffectTargets {
                    player,
                    source,
                    selected_count: 0,
                    min_targets: 2,
                    max_targets: 2,
                    legal_targets,
                    can_finish: false,
                }) => {
                    assert_eq!((player, source), (P1, note), "{label}");
                    assert_eq!(legal_targets.len(), 2, "{label}: {legal_targets:?}");
                    for card in milled {
                        assert!(
                            legal_targets.contains(&Target::Object(card)),
                            "{label}: {legal_targets:?}"
                        );
                    }
                }
                other => panic!("{label}: expected the milled cards' order, got {other:?}"),
            }
            // The selection is ordered and the last card is forced, so one
            // answer orders both: each reload variant picks a different one.
            choose_target(&mut state, Target::Object(milled[first]));
        }
        settled(&mut state);
        let expected = if other_faerie { draws } else { draws + 1 };
        assert_eq!(
            state.players[P1.index()].draws_this_turn,
            expected,
            "{label}"
        );
        // P1's graveyard starts empty and every Flash card is P0's.
        let graveyard = &state.players[P1.index()].graveyard;
        if other_faerie {
            // Countered: nothing is milled or drawn.
            assert_eq!(*graveyard, vec![note], "{label}");
            assert_eq!(state.players[P1.index()].library, library, "{label}");
        } else {
            assert_eq!(
                *graveyard,
                vec![milled[first], milled[1 - first], note],
                "{label}"
            );
            assert_eq!(zone(&state, drawn), Zone::Hand, "{label}");
            assert_eq!(
                state.players[P1.index()].library[..],
                library[3..],
                "{label}"
            );
        }
    }
}

#[test]
fn suplex_exiles_a_creature_that_would_die_or_exiles_an_artifact() {
    // With no artifact on the battlefield, only the damage mode can be
    // chosen, so it is chosen without a prompt.
    let mut state = islands();
    let suplex = put(&mut state, P0, "Suplex", Zone::Hand);
    let raker = put(&mut state, P1, "Glaring Fleshraker", Zone::Battlefield);
    pool(&mut state, P0, &[ManaColor::R], 1);
    cast(&mut state, suplex, &[Target::Object(raker)]);
    settled(&mut state);
    assert_eq!(zone(&state, raker), Zone::Exile, "exiled instead of dying");

    let mut state = islands();
    let suplex = put(&mut state, P0, "Suplex", Zone::Hand);
    let key = put(&mut state, P1, "Voltaic Key", Zone::Battlefield);
    pool(&mut state, P0, &[ManaColor::R], 1);
    cast(&mut state, suplex, &[Target::Object(key)]);
    settled(&mut state);
    assert_eq!(zone(&state, key), Zone::Exile);
}

#[test]
fn tendrils_of_agony_drains_two_for_each_copy() {
    let mut state = islands();
    for _ in 0..2 {
        let ritual = put(&mut state, P0, "Dark Ritual", Zone::Hand);
        pool(&mut state, P0, &[ManaColor::B], 0);
        cast(&mut state, ritual, &[]);
        settled(&mut state);
    }
    let tendrils = put(&mut state, P0, "Tendrils of Agony", Zone::Hand);
    cast(&mut state, tendrils, &[Target::Player(P1)]);
    settle_first(&mut state);
    assert_eq!(state.players[1].life, 14, "the spell and two copies");
    assert_eq!(state.players[0].life, 26);
}

#[test]
fn kozilek_command_makes_spawn_and_scries_or_exiles_a_creature_and_cards() {
    // Spawn tokens for X and scry X then draw, both for P0, X = 2.
    let mut state = islands();
    let command = put(&mut state, P0, "Kozilek's Command", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::C, ManaColor::C], 2);
    let hand = state.players[0].hand.len();
    act(&mut state, Action::CastSpell(command));
    match next(&mut state) {
        Decision::ChooseSpellMode { legal_modes, .. } => {
            // No creature is on the battlefield, so only the three pairs
            // without "exile target creature" can be chosen.
            assert_eq!(legal_modes, vec![0, 2, 4]);
            act(&mut state, Action::ChooseSpellMode(0));
        }
        other => panic!("expected the modes, got {other:?}"),
    }
    choose_target(&mut state, Target::Player(P0));
    choose_target(&mut state, Target::Player(P0));
    match next(&mut state) {
        Decision::ChooseEffectOption { option_count, .. } => {
            assert_eq!(option_count, 3, "X is 0, 1 or 2");
            act(&mut state, Action::ChooseEffectOption(2));
        }
        other => panic!("expected the X choice, got {other:?}"),
    }
    settle_first(&mut state);
    assert_eq!(controls(&state, P0, "Eldrazi Spawn Token"), 2);
    assert_eq!(state.players[0].hand.len(), hand, "cast one, drew one");

    // Exile a creature with mana value X or less and X graveyard cards: X
    // must cover both.
    let mut state = islands();
    let command = put(&mut state, P0, "Kozilek's Command", Zone::Hand);
    let raker = put(&mut state, P1, "Glaring Fleshraker", Zone::Battlefield);
    let first = put(&mut state, P1, "Lightning Bolt", Zone::Graveyard);
    let second = put(&mut state, P0, "Dark Ritual", Zone::Graveyard);
    pool(&mut state, P0, &[ManaColor::C, ManaColor::C], 4);
    act(&mut state, Action::CastSpell(command));
    match next(&mut state) {
        Decision::ChooseSpellMode { .. } => act(&mut state, Action::ChooseSpellMode(5)),
        other => panic!("expected the modes, got {other:?}"),
    }
    choose_target(&mut state, Target::Object(raker));
    choose_target(&mut state, Target::Object(first));
    choose_target(&mut state, Target::Object(second));
    match next(&mut state) {
        Decision::ChooseTargets {
            can_finish: true, ..
        } => act(&mut state, Action::FinishEffectSelection),
        other => panic!("expected more optional targets, got {other:?}"),
    }
    match next(&mut state) {
        Decision::ChooseEffectOption { option_count, .. } => {
            assert_eq!(option_count, 2, "X is 3 or 4");
            act(&mut state, Action::ChooseEffectOption(0));
        }
        other => panic!("expected the X choice, got {other:?}"),
    }
    settle_first(&mut state);
    assert_eq!(zone(&state, raker), Zone::Exile);
    assert_eq!(zone(&state, first), Zone::Exile);
    assert_eq!(zone(&state, second), Zone::Exile);
}

fn kozilek_draw_and_exile(
    state: &mut GameState,
    active: PlayerId,
    draw_player: PlayerId,
    targets: &[ObjectId],
) {
    let command = put(state, active, "Kozilek's Command", Zone::Hand);
    pool(
        state,
        active,
        &[ManaColor::C; 2],
        u8::try_from(targets.len()).unwrap(),
    );
    act(state, Action::CastSpell(command));
    assert!(
        matches!(next(state), Decision::ChooseSpellMode { legal_modes, .. } if legal_modes.contains(&4))
    );
    act(state, Action::ChooseSpellMode(4));
    choose_target(state, Target::Player(draw_player));
    for &target in targets {
        choose_target(state, Target::Object(target));
    }
    let mut decision = next(state);
    if matches!(
        decision,
        Decision::ChooseTargets {
            can_finish: true,
            ..
        }
    ) {
        act(state, Action::FinishEffectSelection);
        decision = next(state);
    }
    if matches!(
        decision,
        Decision::ChooseEffectOption {
            option_count: 1,
            ..
        }
    ) {
        act(state, Action::ChooseEffectOption(0));
        decision = next(state);
    }
    assert!(
        matches!(decision, Decision::CastSpellOrPass { .. }),
        "{decision:?}"
    );
    assert_eq!(
        usize::from(state.stack.last().unwrap().v4.x_value),
        targets.len()
    );
    for _ in 0..24 {
        let decision = next(state);
        if zone(state, command) == Zone::Graveyard {
            break;
        }
        let action = match decision {
            Decision::CastSpellOrPass { .. } => Action::Pass,
            other => first_answer(other),
        };
        act(state, action);
    }
    assert_eq!(zone(state, command), Zone::Graveyard);
}

#[test]
fn kozilek_command_draws_the_third_card_before_exiling_sneaky_snacker() {
    for player in [P0, P1] {
        let mut state = islands();
        state.active_player = player;
        state.priority_player = player;
        state.players[player.index()].draws_this_turn = 2;
        let snacker = put(&mut state, player, "Sneaky Snacker", Zone::Graveyard);
        let graveyard_generation = state.objects.get(snacker).zone_change_count;
        kozilek_draw_and_exile(&mut state, player, player, &[snacker]);
        assert_eq!(state.players[player.index()].draws_this_turn, 3);
        assert_eq!(zone(&state, snacker), Zone::Exile);
        let [trigger] = state.stack.as_slice() else {
            panic!(
                "expected one Snacker trigger after Command, got {:?}",
                state.stack
            );
        };
        assert_eq!(trigger.source, snacker);
        let source = trigger.v4.ability_source_contract.unwrap();
        assert_eq!(
            (source.zone, source.zone_change_count),
            (Zone::Graveyard, graveyard_generation)
        );
        settle_first(&mut state);
        assert_eq!(zone(&state, snacker), Zone::Exile);
    }
}

fn kozilek_third_draw_apnap(active: PlayerId) {
    let draw_player = active.opponent();
    let mut state = islands();
    state.active_player = active;
    state.priority_player = active;
    let skimmer = put(&mut state, active, "Kishla Skimmer", Zone::Hand);
    pool(&mut state, active, &[ManaColor::G, ManaColor::U], 0);
    cast(&mut state, skimmer, &[]);
    settled(&mut state);
    let snacker = put(&mut state, draw_player, "Sneaky Snacker", Zone::Graveyard);
    let graveyard_generation = state.objects.get(snacker).zone_change_count;
    let active_graveyard_card = put(&mut state, active, "Island", Zone::Graveyard);
    for draw_number in 1..=2 {
        let cantrip = put(&mut state, draw_player, "Mental Note", Zone::Hand);
        pool(&mut state, draw_player, &[ManaColor::U], 0);
        pass_until(&mut state, |s| s.priority_player == draw_player);
        cast(&mut state, cantrip, &[]);
        settle_first(&mut state);
        assert_eq!(
            state.players[draw_player.index()].draws_this_turn,
            draw_number
        );
    }
    assert_eq!(state.active_player, active);
    let active_draws_before = state.players[active.index()].draws_this_turn;
    kozilek_draw_and_exile(
        &mut state,
        active,
        draw_player,
        &[snacker, active_graveyard_card],
    );
    assert_eq!(zone(&state, active_graveyard_card), Zone::Exile);
    assert_eq!(zone(&state, snacker), Zone::Exile);
    assert_eq!(state.players[draw_player.index()].draws_this_turn, 3);
    let actual: Vec<_> = state
        .stack
        .iter()
        .map(|row| (row.source, row.controller))
        .collect();
    let snackers: Vec<_> = state
        .stack
        .iter()
        .filter(|row| row.source == snacker)
        .collect();
    let [snacker_trigger] = snackers.as_slice() else {
        panic!("expected one historical Snacker in stack (bottom to top) {actual:?} for active {active:?}; Skimmer {skimmer:?}, Snacker {snacker:?}");
    };
    let origin = snacker_trigger.v4.ability_source_contract.unwrap();
    assert_eq!(
        (origin.zone, origin.zone_change_count),
        (Zone::Graveyard, graveyard_generation)
    );
    assert_eq!(
        actual,
        vec![(skimmer, active), (snacker, draw_player)],
        "active {active:?}: order of the draw and graveyard-exile triggers",
    );
    pass_until(&mut state, |s| s.stack.len() == 1);
    assert_eq!(state.stack[0].source, skimmer);
    assert_eq!(zone(&state, snacker), Zone::Exile);
    assert_eq!(
        state.players[active.index()].draws_this_turn,
        active_draws_before
    );
    settle_first(&mut state);
    assert_eq!(
        state.players[active.index()].draws_this_turn,
        active_draws_before + 1
    );
    assert_eq!(zone(&state, snacker), Zone::Exile);
}

#[test]
fn kozilek_third_draw_and_graveyard_exile_apnap_p0() {
    kozilek_third_draw_apnap(P0);
}
#[test]
fn kozilek_third_draw_and_graveyard_exile_apnap_p1() {
    kozilek_third_draw_apnap(P1);
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum TamiyoFate {
    ExiledByCommand,
    RemainsInPlay,
    ExiledInResponse,
}

fn kozilek_third_draw_and_creature_exile(player: PlayerId, fate: TamiyoFate) {
    let mut state = islands();
    state.active_player = player;
    state.priority_player = player;
    let tamiyo = put(
        &mut state,
        player,
        "Tamiyo, Inquisitive Student",
        Zone::Hand,
    );
    pool(&mut state, player, &[ManaColor::U], 0);
    cast(&mut state, tamiyo, &[]);
    settled(&mut state);
    assert_eq!(zone(&state, tamiyo), Zone::Battlefield);
    let generation = state.objects.get(tamiyo).zone_change_count;

    let exile_target = if fate == TamiyoFate::ExiledByCommand {
        tamiyo
    } else {
        let delver = put(&mut state, player, "Delver of Secrets", Zone::Hand);
        pool(&mut state, player, &[ManaColor::U], 0);
        cast(&mut state, delver, &[]);
        settled(&mut state);
        delver
    };
    for draw_count in 1..=2 {
        let cantrip = put(&mut state, player, "Mental Note", Zone::Hand);
        pool(&mut state, player, &[ManaColor::U], 0);
        cast(&mut state, cantrip, &[]);
        settle_first(&mut state);
        assert_eq!(state.players[player.index()].draws_this_turn, draw_count);
        assert_eq!(state.objects.get(tamiyo).v4.face_index, 0);
    }

    let command = put(&mut state, player, "Kozilek's Command", Zone::Hand);
    let drawn_card = state.players[player.index()].library[0];
    let history_start = state.engine.event_history.len();
    assert_eq!(state.objects.get(exile_target).controller, player);
    assert_eq!(engine::object_mana_value(&state, exile_target), 1);
    pool(&mut state, player, &[], 3);
    cast(&mut state, command, &[]);
    assert!(matches!(
        next(&mut state),
        Decision::ChooseSpellMode { legal_modes, .. } if legal_modes.contains(&3)
    ));
    act(&mut state, Action::ChooseSpellMode(3));
    choose_target(&mut state, Target::Player(player));
    choose_target(&mut state, Target::Object(exile_target));
    let mut decision = next(&mut state);
    if matches!(decision, Decision::ChooseEffectOption { source, option_count: 1, .. } if source == command)
    {
        act(&mut state, Action::ChooseEffectOption(0));
        decision = next(&mut state);
    }
    assert!(
        matches!(decision, Decision::CastSpellOrPass { .. }),
        "{decision:?}"
    );
    let [spell] = state.stack.as_slice() else {
        panic!("expected only Command, got {:?}", state.stack);
    };
    assert_eq!(spell.source, command);
    assert_eq!(spell.v4.x_value, 1);
    assert_eq!(
        spell.targets,
        vec![Target::Player(player), Target::Object(exile_target)]
    );

    pass_until(&mut state, |state| state.engine.pending_effect.is_some());
    match next(&mut state) {
        Decision::ChooseEffectTargets {
            player: chooser,
            source,
            max_targets: 1,
            legal_targets,
            ..
        } => {
            assert_eq!((chooser, source), (player, command));
            assert_eq!(legal_targets, vec![Target::Object(drawn_card)]);
        }
        other => panic!("expected the scry choice, got {other:?}"),
    }
    act(
        &mut state,
        Action::ChooseEffectTarget(Target::Object(drawn_card)),
    );
    pass_until(&mut state, |state| zone(state, command) == Zone::Graveyard);
    assert_eq!(state.players[player.index()].draws_this_turn, 3);
    assert!(state.players[player.index()].hand.contains(&drawn_card));
    assert_eq!(zone(&state, exile_target), Zone::Exile);
    let history = state.engine.event_history.range_v2(history_start..);
    let draw = history.iter().position(|event| {
        matches!(event, CommittedEvent::Draw { player: drawer, object: Some(card) }
            if *drawer == player && *card == drawn_card)
    });
    let exile = history.iter().position(|event| {
        matches!(event, CommittedEvent::ZoneChange { object, from: Zone::Battlefield, to: Zone::Exile, .. }
            if *object == exile_target)
    });
    assert!(draw.expect("third draw") < exile.expect("creature exile"));

    let [trigger] = state.stack.as_slice() else {
        panic!("expected one Tamiyo trigger, got {:?}", state.stack);
    };
    assert_eq!(trigger.kind, StackItemKind::TriggeredAbility);
    assert_eq!((trigger.source, trigger.controller), (tamiyo, player));
    let source = trigger.v4.ability_source_contract.unwrap();
    assert_eq!(
        (source.zone, source.zone_change_count),
        (Zone::Battlefield, generation)
    );
    assert_eq!(state.objects.get(tamiyo).v4.face_index, 0);

    if fate == TamiyoFate::ExiledInResponse {
        let swords = put(&mut state, player, "Swords to Plowshares", Zone::Hand);
        pool(&mut state, player, &[ManaColor::W], 0);
        cast(&mut state, swords, &[Target::Object(tamiyo)]);
        pass_until(&mut state, |state| zone(state, swords) == Zone::Graveyard);
        assert_eq!(zone(&state, tamiyo), Zone::Exile);
        assert_eq!(state.stack.len(), 1);
        assert_eq!(state.stack[0].source, tamiyo);
    }

    let before_trigger = state.objects.get(tamiyo).zone_change_count;
    settled(&mut state);
    let live = state.objects.get(tamiyo);
    if fate == TamiyoFate::RemainsInPlay {
        assert_eq!(
            (live.zone, live.v4.face_index, live.controller),
            (Zone::Battlefield, 1, player)
        );
        assert!(engine::object_has_type(
            &state,
            tamiyo,
            CardType::Planeswalker
        ));
        assert_eq!(
            mtg_kernel::planeswalker_v1::loyalty(&state, tamiyo),
            Some(2)
        );
    } else {
        assert_eq!((live.zone, live.v4.face_index), (Zone::Exile, 0));
        assert_eq!(live.zone_change_count, before_trigger);
    }
}

#[test]
fn kozilek_third_draw_then_exiles_tamiyo_p0() {
    kozilek_third_draw_and_creature_exile(P0, TamiyoFate::ExiledByCommand);
}

#[test]
fn kozilek_third_draw_then_exiles_tamiyo_p1() {
    kozilek_third_draw_and_creature_exile(P1, TamiyoFate::ExiledByCommand);
}

#[test]
fn kozilek_third_draw_transforms_live_tamiyo_p0() {
    kozilek_third_draw_and_creature_exile(P0, TamiyoFate::RemainsInPlay);
}

#[test]
fn kozilek_third_draw_transforms_live_tamiyo_p1() {
    kozilek_third_draw_and_creature_exile(P1, TamiyoFate::RemainsInPlay);
}

#[test]
fn kozilek_third_draw_tamiyo_exiled_in_response_p0() {
    kozilek_third_draw_and_creature_exile(P0, TamiyoFate::ExiledInResponse);
}

#[test]
fn kozilek_third_draw_tamiyo_exiled_in_response_p1() {
    kozilek_third_draw_and_creature_exile(P1, TamiyoFate::ExiledInResponse);
}

// ---- Triggered abilities -------------------------------------------------------

#[test]
fn glaring_fleshraker_makes_spawn_on_colorless_spells_and_pings_on_colorless_creatures() {
    let mut state = islands();
    put(&mut state, P0, "Glaring Fleshraker", Zone::Battlefield);
    let key = put(&mut state, P0, "Voltaic Key", Zone::Hand);
    pool(&mut state, P0, &[], 1);
    cast(&mut state, key, &[]);
    settled(&mut state);
    assert_eq!(controls(&state, P0, "Eldrazi Spawn Token"), 1);
    assert_eq!(state.players[1].life, 19, "the colorless Spawn entered");
    let ritual = put(&mut state, P0, "Dark Ritual", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::B], 0);
    cast(&mut state, ritual, &[]);
    settled(&mut state);
    assert_eq!(
        controls(&state, P0, "Eldrazi Spawn Token"),
        1,
        "a black spell"
    );
}

#[test]
fn scrawling_crawler_makes_each_player_draw_and_punishes_opponent_draws() {
    let mut state = islands();
    put(&mut state, P0, "Scrawling Crawler", Zone::Battlefield);
    let hands = [state.players[0].hand.len(), state.players[1].hand.len()];
    to_main(&mut state, P1);
    assert_eq!(state.players[1].life, 19, "P1's draw step");
    to_main(&mut state, P0);
    assert_eq!(state.players[1].life, 18, "P0's upkeep: each player draws");
    assert_eq!(state.players[0].hand.len(), hands[0] + 2);
    assert_eq!(state.players[1].hand.len(), hands[1] + 2);
    assert_eq!(state.players[0].life, 20);
}

/// P0's first main phase with P0's library empty and P1's holding
/// `p1_library` Islands; Scrawling Crawler and Jace, Wielder of Mysteries
/// on P0's side.
fn crawler_with_jace(p1_library: usize) -> GameState {
    let island = id("Island");
    let mut state = GameState::new_from_libraries(
        &[],
        &vec![island; p1_library],
        |id| CARD_DEFS[id as usize].object_name.into(),
        0x4535_4141,
    );
    state.active_player = P0;
    state.priority_player = P0;
    state.step = Step::Main1;
    put(&mut state, P0, "Scrawling Crawler", Zone::Battlefield);
    jace_enters(&mut state, P0);
    state
}

/// Jace, Wielder of Mysteries enters under `player`'s control with its
/// loyalty.
fn jace_enters(state: &mut GameState, player: PlayerId) {
    let jace = put(state, player, "Jace, Wielder of Mysteries", Zone::Hand);
    mtg_kernel::event::propose_and_commit(
        state,
        mtg_kernel::event::ProposedEvent::zone_change(jace, Zone::Battlefield),
    );
}

/// Passes until a player has lost, then returns the next decision.
fn decision_after_a_loss(state: &mut GameState) -> Decision {
    pass_until(state, |s| s.players.iter().any(|p| p.has_lost));
    next(state)
}

#[test]
fn scrawling_crawler_stops_once_the_first_draw_wins_the_game() {
    // Both players control Jace, Wielder of Mysteries and both libraries are
    // empty at P0's upkeep. P0 draws first and wins the game instead; the
    // game is over at once (104.1), so P1's draw, which P1's Jace would
    // also have turned into a win, never happens.
    let mut state = crawler_with_jace(1);
    jace_enters(&mut state, P1);
    to_main(&mut state, P1);
    assert!(state.players[1].library.is_empty(), "P1 drew its last card");
    let hand = state.players[1].hand.len();
    assert_eq!(
        decision_after_a_loss(&mut state),
        Decision::GameOver { winner: Some(P0) }
    );
    assert!(!state.players[0].has_lost);
    assert_eq!(state.players[1].hand.len(), hand);
}

#[test]
fn a_resumable_program_stops_once_a_draw_wins_the_game() {
    // A dredge card in P1's graveyard moves the trigger to the resumable
    // interpreter. P0's draw from an empty library wins with Jace; P1 is
    // not asked whether to dredge the draw that no longer happens.
    let mut state = crawler_with_jace(6);
    to_main(&mut state, P1);
    put(&mut state, P1, "Golgari Thug", Zone::Graveyard);
    let (hand, library) = (state.players[1].hand.len(), state.players[1].library.len());
    assert!(library >= 4, "the Thug can dredge");
    assert_eq!(
        decision_after_a_loss(&mut state),
        Decision::GameOver { winner: Some(P0) }
    );
    assert!(state.players[1].has_lost);
    // The game-over check would hide a continuation still waiting at P1's
    // dredge choice; none must be left.
    assert!(
        state.engine.pending_effect.is_none(),
        "no dredge choice for a draw that never happens"
    );
    assert_eq!(state.players[1].hand.len(), hand);
    assert_eq!(state.players[1].library.len(), library);
}

#[test]
fn the_endstone_draws_for_spells_and_lands_and_sets_life_at_the_end_step() {
    let mut state = islands();
    put(&mut state, P0, "The Endstone", Zone::Battlefield);
    let hand = state.players[0].hand.len();
    let key = put(&mut state, P0, "Voltaic Key", Zone::Hand);
    pool(&mut state, P0, &[], 1);
    cast(&mut state, key, &[]);
    settled(&mut state);
    assert_eq!(state.players[0].hand.len(), hand + 1);
    let land = put(&mut state, P0, "Swamp", Zone::Hand);
    next(&mut state);
    act(&mut state, Action::PlayLand(land));
    settled(&mut state);
    assert_eq!(state.players[0].hand.len(), hand + 2);
    pass_until(&mut state, |state| state.active_player == P1);
    assert_eq!(state.players[0].life, 10);
}

#[test]
fn council_of_reeds_copies_itself_after_a_noncreature_spell_and_ignores_the_legend_rule() {
    let mut state = islands();
    put(&mut state, P0, "Council of Reeds", Zone::Battlefield);
    pass_until(&mut state, |state| state.step == Step::Main2);
    assert_eq!(controls(&state, P0, "Council of Reeds"), 1, "no spell yet");

    let mut state = islands();
    put(&mut state, P0, "Council of Reeds", Zone::Battlefield);
    let key = put(&mut state, P0, "Voltaic Key", Zone::Hand);
    pool(&mut state, P0, &[], 1);
    cast(&mut state, key, &[]);
    settled(&mut state);
    pass_until(&mut state, |state| state.step == Step::Main2);
    assert_eq!(controls(&state, P0, "Council of Reeds"), 2);
    let copy = *state.players[0]
        .battlefield
        .iter()
        .find(|&&object| {
            name_of(&state, object) == "Council of Reeds" && state.objects.get(object).v4.is_token
        })
        .expect("a token copy");
    assert!(engine::object_has_type(&state, copy, CardType::Creature));
}

/// The Council leaves in response to its trigger, and Memory Jar exiles it face down. The token
/// still copies the Council as it last was on the battlefield (CR 608.2h).
#[test]
fn council_of_reeds_copies_itself_after_memory_jar_exiled_it_face_down() {
    let mut tokens = Vec::new();
    for actor in [P0, P1] {
        for doubled in [false, true] {
            let mut state = first_main(actor);
            let council = put(&mut state, actor, "Council of Reeds", Zone::Battlefield);
            let jar = put(&mut state, actor, "Memory Jar", Zone::Battlefield);
            let boomerang = put(&mut state, actor, "Boomerang", Zone::Hand);
            if doubled {
                let elspeth = put(&mut state, actor, "Elspeth, Storm Slayer", Zone::Hand);
                pool(&mut state, actor, &[ManaColor::W; 2], 3);
                cast(&mut state, elspeth, &[]);
                settled(&mut state);
            }
            resolve_key(&mut state, actor);
            pass_until(&mut state, |state| {
                state.step == Step::BeginCombat && !state.stack.is_empty()
            });
            pool(&mut state, actor, &[ManaColor::U; 2], 0);
            cast(&mut state, boomerang, &[Target::Object(council)]);
            pass_until(&mut state, |state| zone(state, council) == Zone::Hand);
            activate(&mut state, jar, 0, &[]);
            pass_until(&mut state, |state| zone(state, council) == Zone::Exile);
            assert!(state.objects.get(council).v4.face_down_v1.is_some());
            settled(&mut state);
            tokens.push((actor, doubled, controls(&state, actor, "Council of Reeds")));
        }
    }
    assert_eq!(
        tokens,
        [(P0, false, 1), (P0, true, 2), (P1, false, 1), (P1, true, 2)]
    );
}

fn first_main(actor: PlayerId) -> GameState {
    let mut state = islands();
    state.active_player = actor;
    state.priority_player = actor;
    state
}

fn reload(state: &GameState) -> GameState {
    let restored: GameState = serde_json::from_slice(&serde_json::to_vec(state).unwrap()).unwrap();
    assert_eq!(state.state_hash(), restored.state_hash());
    restored
}

fn resolve_stomp(state: &mut GameState, actor: PlayerId) -> ObjectId {
    let giant = put(state, actor, "Bonecrusher Giant", Zone::Hand);
    pool(state, actor, &[ManaColor::R], 1);
    cast(state, giant, &[]);
    // Untapped artifacts such as Bonder's Ornament can pay for the
    // creature as well. With only the floating mana, Stomp is forced.
    if let Decision::ChooseSpellMode { legal_modes, .. } = next(state) {
        assert!(legal_modes.contains(&1));
        act(state, Action::ChooseSpellMode(1));
    }
    choose_target(state, Target::Player(actor.opponent()));
    settle_first(state);
    assert_eq!(zone(state, giant), Zone::Exile);
    assert!(state.objects.get(giant).v4.on_adventure);
    giant
}

#[test]
fn council_counts_stomp_before_entry_even_after_the_giant_is_cast_again() {
    for actor in [P0, P1] {
        let mut state = first_main(actor);
        let council = put(&mut state, actor, "Council of Reeds", Zone::Hand);
        let giant = resolve_stomp(&mut state, actor);
        let mut state = reload(&state);
        pool(&mut state, actor, &[ManaColor::R], 2);
        cast(&mut state, giant, &[]);
        settled(&mut state);
        assert_eq!(zone(&state, giant), Zone::Battlefield);
        pool(&mut state, actor, &[ManaColor::U], 2);
        cast(&mut state, council, &[]);
        settled(&mut state);
        pass_until(&mut state, |state| state.step == Step::Main2);
        assert_eq!(controls(&state, actor, "Council of Reeds"), 2);
        to_main(&mut state, actor);
        pass_until(&mut state, |state| state.step == Step::Main2);
        assert_eq!(controls(&state, actor, "Council of Reeds"), 2);
    }
}

#[test]
fn council_counts_each_player_separately_across_an_opponents_stomp() {
    for actor in [P0, P1] {
        let opponent = actor.opponent();
        for earlier_key in [false, true] {
            let mut state = first_main(actor);
            for player in [actor, opponent] {
                put(&mut state, player, "Council of Reeds", Zone::Battlefield);
            }
            if earlier_key {
                resolve_key(&mut state, actor);
            }
            act(&mut state, Action::Pass);
            resolve_stomp(&mut state, opponent);
            pass_until(&mut state, |state| state.step == Step::Main2);
            assert_eq!(
                controls(&state, actor, "Council of Reeds"),
                1 + usize::from(earlier_key)
            );
            to_main(&mut state, opponent);
            pass_until(&mut state, |state| state.step == Step::Main2);
            assert_eq!(controls(&state, opponent, "Council of Reeds"), 1);
        }
    }
}

#[test]
fn stomp_records_a_count_only_when_a_card_can_use_it() {
    let mut ordinary = islands();
    let mut outside = ordinary.clone();
    mtg_kernel::eternal_outside_game_v1::set_outside_the_game(
        &mut outside,
        [vec![], vec![id("Council of Reeds")]],
    );
    resolve_stomp(&mut ordinary, P0);
    resolve_stomp(&mut outside, P0);
    assert!(ordinary
        .eternal_v1
        .as_ref()
        .is_none_or(|e| e.s1b.cast_turn.is_none()));
    assert_eq!(
        outside.eternal_v1.as_ref().unwrap().s1b.noncreature_casts,
        [1, 0]
    );
}

#[test]
fn council_counts_an_omen_shuffled_away_and_a_bestowed_creature_card() {
    for actor in [P0, P1] {
        let mut state = first_main(actor);
        let council = put(&mut state, actor, "Council of Reeds", Zone::Battlefield);
        let mut omen = state.clone();
        let wildling = put(&mut omen, actor, "Sagu Wildling", Zone::Hand);
        pool(&mut omen, actor, &[ManaColor::G], 0);
        cast(&mut omen, wildling, &[]);
        settle_first(&mut omen);
        assert_eq!(zone(&omen, wildling), Zone::Library);

        let hydra = put(&mut state, actor, "Nyxborn Hydra", Zone::Hand);
        pool(&mut state, actor, &[ManaColor::G, ManaColor::G], 2);
        cast(&mut state, hydra, &[]);
        act(&mut state, Action::ChooseSpellMode(1));
        choose_target(&mut state, Target::Object(council));
        act(&mut state, Action::ChooseEffectOption(2));
        settled(&mut state);
        assert_eq!(
            state.objects.get(hydra).v4.attached_to.unwrap().object,
            council
        );
        for game in [&mut state, &mut omen] {
            pass_until(game, |state| state.step == Step::Main2);
            assert_eq!(controls(game, actor, "Council of Reeds"), 2);
        }
    }
}

fn resolve_key(state: &mut GameState, actor: PlayerId) {
    let key = put(state, actor, "Voltaic Key", Zone::Hand);
    pool(state, actor, &[], 1);
    cast(state, key, &[]);
    settle_first(state);
    assert_eq!(zone(state, key), Zone::Battlefield);
}

fn copy_ornament_with_metamorph(state: &mut GameState, actor: PlayerId) {
    let donor = put(state, actor, "Bonder's Ornament", Zone::Battlefield);
    let metamorph = put(state, actor, "Phyrexian Metamorph", Zone::Hand);
    pool(state, actor, &[ManaColor::U], 3);
    cast(state, metamorph, &[]);
    assert!(
        matches!(settle(state), Some(Decision::ChooseEffectTargets { legal_targets, .. })
            if legal_targets.contains(&Target::Object(donor)))
    );
    act(state, Action::ChooseEffectTarget(Target::Object(donor)));
    settled(state);
    assert_eq!(zone(state, metamorph), Zone::Battlefield);
    assert_eq!(name_of(state, metamorph), "Bonder's Ornament");
}

#[test]
fn veil_counts_a_blue_metamorph_even_after_it_copies_a_colorless_artifact() {
    for caster in [P0, P1] {
        let drawer = caster.opponent();
        let mut state = first_main(caster);
        let veil = put(&mut state, drawer, "Veil of Summer", Zone::Hand);
        copy_ornament_with_metamorph(&mut state, caster);
        let mut state = reload(&state);
        let top = state.players[drawer.index()].library[0];
        act(&mut state, Action::Pass);
        pool(&mut state, drawer, &[ManaColor::G], 0);
        cast(&mut state, veil, &[]);
        settled(&mut state);
        assert_eq!(state.players[drawer.index()].hand, vec![top]);
    }
}

#[test]
fn silence_allows_a_first_noncreature_after_metamorph_copies_an_artifact_and_the_opponent_casts() {
    for actor in [P0, P1] {
        let opponent = actor.opponent();
        let mut state = first_main(actor);
        put(&mut state, actor, "Deafening Silence", Zone::Battlefield);
        copy_ornament_with_metamorph(&mut state, actor);
        let bolt = put(&mut state, opponent, "Lightning Bolt", Zone::Hand);
        pool(&mut state, opponent, &[ManaColor::R], 0);
        act(&mut state, Action::Pass);
        cast(&mut state, bolt, &[Target::Player(actor)]);
        settled(&mut state);

        let mut state = reload(&state);
        let counts = state.eternal_v1.as_ref().unwrap().s1b.noncreature_casts;
        assert_eq!(counts[opponent.index()], 1);
        assert_eq!(counts[actor.index()], 0);
        resolve_key(&mut state, actor);
        let second = put(&mut state, actor, "Voltaic Key", Zone::Hand);
        pool(&mut state, actor, &[], 1);
        assert!(!castable(&mut state, second));
    }
}

#[test]
fn council_and_fantasticar_count_metamorph_as_cast_even_after_it_copies_an_artifact() {
    for actor in [P0, P1] {
        let mut state = first_main(actor);
        put(&mut state, actor, "Council of Reeds", Zone::Battlefield);
        let car = put(&mut state, actor, "The Fantasticar", Zone::Battlefield);
        copy_ornament_with_metamorph(&mut state, actor);
        let mut state = reload(&state);
        pass_until(&mut state, |state| state.step == Step::Main2);
        assert_eq!(controls(&state, actor, "Council of Reeds"), 1);

        // Exercise both ordinary history and the transition to a saved
        // count after a noncreature Adventure.
        for adventure in [false, true] {
            let mut game = state.clone();
            if adventure {
                resolve_stomp(&mut game, actor);
            } else {
                resolve_key(&mut game, actor);
            }
            resolve_key(&mut game, actor);
            resolve_key(&mut game, actor);
            assert_eq!(zone(&game, car), Zone::Battlefield);
            assert_eq!(controls(&game, actor, "Fantasticar Construct Token"), 0);
            resolve_key(&mut game, actor);
            assert_eq!(zone(&game, car), Zone::Graveyard);
            assert_eq!(controls(&game, actor, "Fantasticar Construct Token"), 4);
        }
    }
}

#[test]
fn fantasticar_counts_stomp_while_saheeli_has_made_it_a_copy() {
    for actor in [P0, P1] {
        let mut state = first_main(actor);
        let saheeli = put(&mut state, actor, "Saheeli, Sublime Artificer", Zone::Hand);
        pool(&mut state, actor, &[ManaColor::U, ManaColor::R], 1);
        cast(&mut state, saheeli, &[]);
        settled(&mut state);
        to_main(&mut state, actor);

        let car = put(&mut state, actor, "The Fantasticar", Zone::Battlefield);
        let key = put(&mut state, actor, "Voltaic Key", Zone::Battlefield);
        activate(
            &mut state,
            saheeli,
            0,
            &[Target::Object(car), Target::Object(key)],
        );
        settled(&mut state);
        assert_eq!(name_of(&state, car), "Voltaic Key");
        resolve_stomp(&mut state, actor);
        let mut state = reload(&state);

        let chain = put(&mut state, actor, "Chain of Vapor", Zone::Hand);
        pool(&mut state, actor, &[ManaColor::U], 0);
        cast(&mut state, chain, &[Target::Object(car)]);
        settle_first(&mut state);
        assert_eq!(zone(&state, car), Zone::Hand);
        assert_eq!(name_of(&state, car), "The Fantasticar");
        pool(&mut state, actor, &[], 3);
        cast(&mut state, car, &[]);
        settled(&mut state);
        assert_eq!(zone(&state, car), Zone::Battlefield);
        // Stomp, Chain, The Fantasticar, then a fourth noncreature spell.
        resolve_key(&mut state, actor);
        assert_eq!(zone(&state, car), Zone::Graveyard);
        assert_eq!(controls(&state, actor, "Fantasticar Construct Token"), 4);
    }
}

#[test]
fn fantasticar_counts_stomp_as_first_third_or_fourth_without_counting_the_giant() {
    for actor in [P0, P1] {
        for keys_before in [0, 2, 3] {
            let mut state = first_main(actor);
            let car = put(&mut state, actor, "The Fantasticar", Zone::Battlefield);
            for _ in 0..keys_before {
                resolve_key(&mut state, actor);
            }
            // Ordinary casts have the same saved shape as older games
            // without Deafening Silence. Recover these from cast history.
            assert!(state
                .eternal_v1
                .as_ref()
                .is_none_or(|e| e.s1b.cast_turn.is_none()));
            let mut state = reload(&state);
            let giant = resolve_stomp(&mut state, actor);
            let mut state = reload(&state);
            if keys_before < 3 {
                pool(&mut state, actor, &[ManaColor::R], 2);
                cast(&mut state, giant, &[]);
                settled(&mut state);
                assert_eq!(zone(&state, giant), Zone::Battlefield);
                for _ in keys_before..3 {
                    assert_eq!(zone(&state, car), Zone::Battlefield);
                    assert_eq!(controls(&state, actor, "Fantasticar Construct Token"), 0);
                    resolve_key(&mut state, actor);
                }
            }
            assert_eq!(zone(&state, car), Zone::Graveyard);
            assert_eq!(controls(&state, actor, "Fantasticar Construct Token"), 4);
        }
    }
}

#[test]
fn the_fantasticar_becomes_a_creature_and_turns_into_four_constructs() {
    let mut state = islands();
    let car = put(&mut state, P0, "The Fantasticar", Zone::Battlefield);
    assert!(!engine::object_has_type(&state, car, CardType::Creature));
    let mut casts = 0;
    for _ in 0..4 {
        let key = put(&mut state, P0, "Voltaic Key", Zone::Hand);
        pool(&mut state, P0, &[], 1);
        cast(&mut state, key, &[]);
        casts += 1;
        // Animate it; on the fourth spell, sacrifice it.
        settle_with(&mut state, |_, decision| match decision {
            Decision::ChooseEffectOption { .. } => Action::ChooseEffectOption(0),
            other => first_answer(other),
        });
        if casts < 4 {
            assert!(engine::object_has_type(&state, car, CardType::Creature));
            assert_eq!(engine::effective_power(&state, car), 4);
        }
    }
    assert_ne!(zone(&state, car), Zone::Battlefield);
    assert_eq!(controls(&state, P0, "Fantasticar Construct Token"), 4);

    // Until end of turn only.
    let mut state = islands();
    let car = put(&mut state, P0, "The Fantasticar", Zone::Battlefield);
    let key = put(&mut state, P0, "Voltaic Key", Zone::Hand);
    pool(&mut state, P0, &[], 1);
    cast(&mut state, key, &[]);
    settle_first(&mut state);
    assert!(engine::object_has_type(&state, car, CardType::Creature));
    to_main(&mut state, P1);
    assert!(!engine::object_has_type(&state, car, CardType::Creature));
}

#[test]
fn oath_of_druids_reveals_until_a_creature_for_the_player_with_fewer_creatures() {
    let mut state = game(&[
        "Island",
        "Island",
        "Glaring Fleshraker",
        "Island",
        "Island",
        "Island",
        "Island",
        "Island",
    ]);
    put(&mut state, P0, "Oath of Druids", Zone::Battlefield);
    put(&mut state, P1, "Glaring Fleshraker", Zone::Battlefield);
    let mut answered = false;
    // P1's upkeep: P1 has more creatures, so no trigger. P0's upkeep: P0
    // reveals.
    pass_until(&mut state, |state| state.active_player == P1);
    assert_eq!(controls(&state, P1, "Glaring Fleshraker"), 1);
    for _ in 0..400 {
        match next(&mut state) {
            Decision::ChooseEffectOption {
                player,
                option_count,
                ..
            } => {
                assert_eq!(player, P0);
                assert_eq!(option_count, 2);
                act(&mut state, Action::ChooseEffectOption(0));
                answered = true;
            }
            Decision::CastSpellOrPass { .. } if answered && state.stack.is_empty() => break,
            Decision::CastSpellOrPass { .. } => act(&mut state, Action::Pass),
            Decision::DeclareAttackers { .. } => {
                act(&mut state, Action::DeclareAttackers(Vec::new()))
            }
            Decision::DeclareBlockers { .. } => {
                act(&mut state, Action::DeclareBlockers(Vec::new()))
            }
            Decision::OrderTriggers { pending, .. } => act(
                &mut state,
                Action::OrderTriggers((0..pending.len()).collect()),
            ),
            other => panic!("unexpected decision: {other:?}"),
        }
    }
    assert!(answered);
    assert_eq!(controls(&state, P0, "Glaring Fleshraker"), 1);
    assert!(state.players[0]
        .graveyard
        .iter()
        .any(|&card| name_of(&state, card) == "Island"));
}

#[test]
fn ugin_exiles_colored_permanents_on_casts_and_uses_its_loyalty() {
    let mut state = islands();
    let ugin = put(&mut state, P0, "Ugin, Eye of the Storms", Zone::Hand);
    let oath = put(&mut state, P1, "Oath of Druids", Zone::Battlefield);
    let key = put(&mut state, P1, "Voltaic Key", Zone::Battlefield);
    pool(&mut state, P0, &[], 7);
    act(&mut state, Action::CastSpell(ugin));
    let seen = settle_targeting_seen(&mut state, Target::Object(oath));
    assert!(seen
        .iter()
        .all(|legal| !legal.contains(&Target::Object(key))));
    assert_eq!(zone(&state, oath), Zone::Exile);
    assert_eq!(loyalty(&state, ugin), Some(7));

    // A colorless spell triggers it again.
    let second_oath = put(&mut state, P1, "Oath of Druids", Zone::Battlefield);
    let top = put(&mut state, P0, "Sensei's Divining Top", Zone::Hand);
    pool(&mut state, P0, &[], 1);
    cast(&mut state, top, &[]);
    settle_targeting_seen(&mut state, Target::Object(second_oath));
    assert_eq!(zone(&state, second_oath), Zone::Exile);

    // +2: gain 3 life and draw. 0 (next turn): add {C}{C}{C}.
    let hand = state.players[0].hand.len();
    activate(&mut state, ugin, 0, &[]);
    settled(&mut state);
    assert_eq!(state.players[0].life, 23);
    assert_eq!(state.players[0].hand.len(), hand + 1);
    assert_eq!(loyalty(&state, ugin), Some(9));
    to_main(&mut state, P0);
    activate(&mut state, ugin, 0, &[]);
    settled(&mut state);
    assert_eq!(loyalty(&state, ugin), Some(11));
    to_main(&mut state, P0);
    // -11: exile colorless nonland cards and cast them free this turn.
    let monolith = put(&mut state, P0, "Grim Monolith", Zone::Library);
    activate(&mut state, ugin, 2, &[]);
    settle_with(&mut state, |_, decision| match decision {
        Decision::ChooseEffectTargets { legal_targets, .. }
            if legal_targets.contains(&Target::Object(monolith)) =>
        {
            Action::ChooseEffectTarget(Target::Object(monolith))
        }
        other => first_answer(other),
    });
    assert_eq!(zone(&state, monolith), Zone::Exile);
    assert!(
        castable(&mut state, monolith),
        "without paying its mana cost"
    );
    cast(&mut state, monolith, &[]);
    settled(&mut state);
    assert_eq!(zone(&state, monolith), Zone::Battlefield);

    let mut zero = islands();
    let ugin = put(&mut zero, P0, "Ugin, Eye of the Storms", Zone::Hand);
    pool(&mut zero, P0, &[], 7);
    act(&mut zero, Action::CastSpell(ugin));
    settle_first(&mut zero);
    activate(&mut zero, ugin, 1, &[]);
    settled(&mut zero);
    assert_eq!(mana(&zero, P0, ManaColor::C), 3);
}

/// Settles, answering each target prompt with `target` when it is legal
/// and any other choice with `first_answer`. Returns the legal target lists
/// it saw.
fn settle_targeting_seen(state: &mut GameState, target: Target) -> Vec<Vec<Target>> {
    let mut seen = Vec::new();
    while let Some(decision) = settle(state) {
        match decision {
            Decision::ChooseTargets { legal_targets, .. } if legal_targets.contains(&target) => {
                seen.push(legal_targets);
                act(state, Action::ChooseTarget(target));
            }
            other => act(state, first_answer(other)),
        }
    }
    seen
}

// ---- Planeswalker, protection and phasing --------------------------------------

#[test]
fn oko_makes_food_turns_a_permanent_into_an_elk_and_exchanges_control() {
    let mut state = islands();
    let oko = put(&mut state, P0, "Oko, Thief of Crowns", Zone::Hand);
    let monolith = put(&mut state, P1, "Grim Monolith", Zone::Battlefield);
    pool(&mut state, P0, &[ManaColor::G, ManaColor::U], 1);
    cast(&mut state, oko, &[]);
    settled(&mut state);
    activate(&mut state, oko, 0, &[]);
    settled(&mut state);
    assert_eq!(loyalty(&state, oko), Some(6));
    assert_eq!(controls(&state, P0, "Food Token"), 1);

    // +1: P1's Grim Monolith becomes a green 3/3 Elk without abilities.
    to_main(&mut state, P0);
    activate(&mut state, oko, 1, &[Target::Object(monolith)]);
    settled(&mut state);
    assert!(engine::object_has_type(
        &state,
        monolith,
        CardType::Creature
    ));
    assert!(!engine::object_has_type(
        &state,
        monolith,
        CardType::Artifact
    ));
    assert!(engine::has_effective_subtype(
        &state,
        monolith,
        Subtype::Elk
    ));
    assert_eq!(
        (
            engine::effective_power(&state, monolith),
            engine::effective_toughness(&state, monolith)
        ),
        (3, 3)
    );
    assert_ne!(engine::object_color_mask(&state, monolith), 0);
    opponents_main_phase(&mut state);
    next(&mut state);
    assert!(
        engine::step(&mut state, Action::ActivateManaAbility(monolith)).is_err(),
        "no mana ability"
    );

    // -5: exchange P0's Food for P1's creature with power 3 or less.
    let mut state = islands();
    let oko = put(&mut state, P0, "Oko, Thief of Crowns", Zone::Hand);
    let raker = put(&mut state, P1, "Glaring Fleshraker", Zone::Battlefield);
    pool(&mut state, P0, &[ManaColor::G, ManaColor::U], 1);
    cast(&mut state, oko, &[]);
    settled(&mut state);
    activate(&mut state, oko, 0, &[]);
    settled(&mut state);
    let food = state.players[0]
        .battlefield
        .iter()
        .copied()
        .find(|&object| name_of(&state, object) == "Food Token")
        .unwrap();
    to_main(&mut state, P0);
    activate(
        &mut state,
        oko,
        2,
        &[Target::Object(food), Target::Object(raker)],
    );
    settled(&mut state);
    assert_eq!(state.objects.get(raker).controller, P0);
    assert_eq!(state.objects.get(food).controller, P1);
    assert_eq!(loyalty(&state, oko), Some(1));
}

#[test]
fn serras_emissary_gives_its_controller_and_creatures_protection_from_the_chosen_type() {
    let mut state = islands();
    let emissary = put(&mut state, P0, "Serra's Emissary", Zone::Hand);
    let raker = put(&mut state, P0, "Glaring Fleshraker", Zone::Battlefield);
    pool(
        &mut state,
        P0,
        &[ManaColor::W, ManaColor::W, ManaColor::W],
        4,
    );
    cast(&mut state, emissary, &[]);
    settle_with(&mut state, |_, decision| match decision {
        Decision::ChooseEffectOption { option_count, .. } => {
            assert_eq!(option_count, 8);
            // Instant.
            Action::ChooseEffectOption(3)
        }
        other => first_answer(other),
    });
    assert_eq!(zone(&state, emissary), Zone::Battlefield);
    state.priority_player = P1;
    let bolt = put(&mut state, P1, "Lightning Bolt", Zone::Hand);
    pool(&mut state, P1, &[ManaColor::R], 0);
    act(&mut state, Action::CastSpell(bolt));
    match next(&mut state) {
        Decision::ChooseTargets { legal_targets, .. } => {
            assert!(!legal_targets.contains(&Target::Player(P0)));
            assert!(!legal_targets.contains(&Target::Object(raker)));
            assert!(!legal_targets.contains(&Target::Object(emissary)));
            assert!(legal_targets.contains(&Target::Player(P1)));
        }
        other => panic!("expected targets, got {other:?}"),
    }
    // Damage from an instant is prevented.
    let damage = mtg_kernel::event::ProposedEvent::damage(bolt, Target::Player(P0), 3);
    mtg_kernel::event::propose_and_commit(&mut state, damage);
    assert_eq!(state.players[0].life, 20);
}

#[test]
fn talon_gates_enters_from_hand_and_phases_a_creature_out_until_its_controllers_untap() {
    let mut state = islands();
    let gates = put(&mut state, P0, "Talon Gates of Madara", Zone::Hand);
    let raker = put(&mut state, P1, "Glaring Fleshraker", Zone::Battlefield);
    pool(&mut state, P0, &[], 4);
    activate(&mut state, gates, 0, &[]);
    let seen = settle_targeting_seen(&mut state, Target::Object(raker));
    assert!(!seen.is_empty(), "the entry trigger targets");
    assert_eq!(zone(&state, gates), Zone::Battlefield);
    assert_eq!(
        state.players[0].lands_played_this_turn, 0,
        "not a land play"
    );
    assert!(!state.players[1].battlefield.contains(&raker), "phased out");
    let incarnation = state.objects.get(raker).zone_change_count;
    to_main(&mut state, P1);
    assert!(state.players[1].battlefield.contains(&raker), "phased in");
    assert_eq!(zone(&state, raker), Zone::Battlefield);
    assert_eq!(state.objects.get(raker).zone_change_count, incarnation);

    // Its mana abilities: {T}: Add {C}, and {1}, {T}: Add any color.
    let mut state = islands();
    let gates = put(&mut state, P0, "Talon Gates of Madara", Zone::Battlefield);
    pool(&mut state, P0, &[], 1);
    next(&mut state);
    act(
        &mut state,
        Action::ActivateManaAbilityChoice(gates, ManaColor::B),
    );
    assert_eq!(mana(&state, P0, ManaColor::B), 1);
    assert_eq!(mana(&state, P0, ManaColor::C), 0);
}
