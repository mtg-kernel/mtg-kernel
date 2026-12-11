//! Native action tests for December 2026 coverage, lane 1.
#![cfg(feature = "popular-202612-fixtures")]

use mtg_kernel::card_def::{card_id_by_name, CardDef, Subtype, CARD_DEFS};
use mtg_kernel::engine::{self, Action, Decision, OptionalCostChoice};
use mtg_kernel::ids::{ObjectId, PlayerId};
use mtg_kernel::mana::ManaColor;
use mtg_kernel::state::{GameObject, GameState, ObjectStateV4, Step, Target, Zone};

const P0: PlayerId = PlayerId::P0;
const P1: PlayerId = PlayerId::P1;
const KIRK: &str = "Captain James T. Kirk";
const ENCAMPMENT: &str = "Dalkovan Encampment";

fn def(name: &str) -> &'static CardDef {
    &CARD_DEFS[id(name) as usize]
}

fn id(name: &str) -> u16 {
    card_id_by_name(name).unwrap_or_else(|| panic!("{name}"))
}

fn game(library: &[&str]) -> GameState {
    let ids: Vec<u16> = library.iter().map(|name| id(name)).collect();
    let mut state = GameState::new_from_libraries(
        &ids,
        &ids,
        |id| CARD_DEFS[id as usize].object_name.into(),
        0x2026_1210_0001,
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

fn mana(state: &GameState, player: PlayerId, color: ManaColor) -> u8 {
    state.players[player.index()].mana_pool[color.pool_index()]
}

fn zone(state: &GameState, object: ObjectId) -> Zone {
    state.objects.get(object).zone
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
    // The driver pays the costs on the next advance. Stop before resolution.
    priority(state);
    assert_eq!(state.stack.last().map(|row| row.source), Some(source));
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
    panic!("did not reach target state");
}

fn to_next_turn(state: &mut GameState) {
    let turn = state.turn;
    let active = state.active_player;
    run_until(
        state,
        |s| (s.turn != turn || s.active_player != active) && s.step == Step::Main1,
        |_, _| None,
    );
}

fn ours(state: &GameState, name: &str) -> Vec<ObjectId> {
    state.players[0]
        .battlefield
        .iter()
        .copied()
        .filter(|&object| state.objects.get(object).card_def == id(name))
        .collect()
}

#[test]
fn kirk_announces_a_single_mode_with_cards_and_discards_before_drawing() {
    let mut s = plains();
    let kirk = put(&mut s, P0, KIRK, Zone::Hand);
    let discard = put(&mut s, P0, "Mountain", Zone::Hand);
    let keep = put(&mut s, P0, "Forest", Zone::Hand);
    pool(&mut s, P0, &[ManaColor::R], 2);
    cast(&mut s, kirk, &[]);
    assert!(
        matches!(settle(&mut s), Some(Decision::ChooseTriggerMode { legal_modes, source, .. }) if legal_modes == vec![0,1,2] && source == kirk)
    );
    act(&mut s, Action::ChooseTriggerMode(0));
    assert!(
        matches!(settle(&mut s),Some(Decision::Discard { choices, count:1,.. }) if choices == vec![discard,keep])
    );
    act(&mut s, Action::Discard(vec![discard]));
    settled(&mut s);
    assert_eq!(zone(&s, discard), Zone::Graveyard);
    assert_eq!(zone(&s, keep), Zone::Hand);
    assert_eq!(s.players[0].hand.len(), 2);
    assert!(ours(&s, "Officer Token").is_empty());
    assert_eq!(power_toughness(&s, kirk), (2, 2));
}

#[test]
fn kirk_empty_hand_all_subsets_resolve_in_order_and_pump_only_current_creatures() {
    assert_eq!(def("Officer Token").subtypes, &[Subtype::Officer]);
    assert_eq!(def("Officer Token").colors, &[ManaColor::R]);
    for (mode, mask) in [1, 2, 4, 3, 5, 6, 7].into_iter().enumerate() {
        let mut s = plains();
        let kirk = put(&mut s, P0, KIRK, Zone::Hand);
        let other = put(&mut s, P1, "Llanowar Elves", Zone::Battlefield);
        pool(&mut s, P0, &[ManaColor::R], 2);
        cast(&mut s, kirk, &[]);
        assert!(
            matches!(settle(&mut s),Some(Decision::ChooseTriggerMode {legal_modes,..}) if legal_modes == (0..7).collect::<Vec<u8>>())
        );
        act(&mut s, Action::ChooseTriggerMode(mode as u8));
        settled(&mut s);
        assert_eq!(s.players[0].hand.len(), usize::from(mask & 1 != 0));
        let officers = ours(&s, "Officer Token");
        assert_eq!(officers.len(), usize::from(mask & 2 != 0));
        let bonus = i32::from(mask & 4 != 0);
        assert_eq!(power_toughness(&s, kirk), (2 + bonus, 2));
        for officer in officers {
            assert_eq!(power_toughness(&s, officer), (1 + bonus, 1));
        }
        assert_eq!(power_toughness(&s, other), (1, 1));
        to_next_turn(&mut s);
        assert_eq!(power_toughness(&s, kirk), (2, 2));
    }
}

#[test]
fn kirk_attack_is_modal_and_its_new_officer_does_not_attack() {
    let mut s = plains();
    let kirk = put(&mut s, P0, KIRK, Zone::Battlefield);
    run_until(
        &mut s,
        |s| s.step == Step::Main2,
        |_, decision| match decision {
            Decision::DeclareAttackers { .. } => Some(Action::DeclareAttackers(vec![kirk])),
            Decision::ChooseTriggerMode { source, .. } if *source == kirk => {
                Some(Action::ChooseTriggerMode(5))
            }
            _ => None,
        },
    );
    assert_eq!(s.players[1].life, 17);
    assert_eq!(ours(&s, "Officer Token").len(), 1);
}

#[test]
fn dalkovan_checks_either_land_subtype_and_taps_for_white() {
    for (own, tapped) in [
        ("Plains", true),
        ("Swamp", false),
        ("Mountain", false),
        ("Blood Crypt", false),
    ] {
        let mut s = plains();
        put(&mut s, P0, own, Zone::Battlefield);
        put(&mut s, P1, "Mountain", Zone::Battlefield);
        let land = put(&mut s, P0, ENCAMPMENT, Zone::Hand);
        act(&mut s, Action::PlayLand(land));
        settled(&mut s);
        assert_eq!(s.objects.get(land).tapped, tapped, "{own}");
        if !tapped {
            act(&mut s, Action::ActivateManaAbility(land));
            assert_eq!(mana(&s, P0, ManaColor::W), 1);
            assert!(s.objects.get(land).tapped);
        }
    }
}

#[test]
fn dalkovan_activation_waits_for_an_attack_and_sacrifices_the_pair_at_end_step() {
    for attack in [false, true] {
        let mut s = plains();
        let land = put(&mut s, P0, ENCAMPMENT, Zone::Battlefield);
        let elf = put(&mut s, P0, "Llanowar Elves", Zone::Battlefield);
        pool(&mut s, P0, &[ManaColor::W], 2);
        activate(&mut s, land, 0, &[]);
        settled(&mut s);
        assert!(s.objects.get(land).tapped);
        assert!(ours(&s, "Warrior Token").is_empty());
        run_until(
            &mut s,
            |s| s.step == Step::Main2,
            |_, decision| match decision {
                Decision::DeclareAttackers { .. } if attack => {
                    Some(Action::DeclareAttackers(vec![elf]))
                }
                _ => None,
            },
        );
        let warriors = ours(&s, "Warrior Token");
        assert_eq!(warriors.len(), if attack { 2 } else { 0 });
        assert!(warriors
            .iter()
            .all(|&id| s.objects.get(id).tapped && power_toughness(&s, id) == (1, 1)));
        assert_eq!(s.players[1].life, if attack { 17 } else { 20 });
        to_next_turn(&mut s);
        assert!(ours(&s, "Warrior Token").is_empty());
    }
}

#[test]
fn undergrowth_leopard_attacks_without_tapping_and_sacrifices_as_a_cost() {
    for name in ["Great Furnace", "Seal of Cleansing"] {
        let mut s = plains();
        let cat = put(&mut s, P0, "Undergrowth Leopard", Zone::Battlefield);
        let target = put(&mut s, P1, name, Zone::Battlefield);
        run_until(
            &mut s,
            |s| s.step == Step::Main2,
            |_, decision| match decision {
                Decision::DeclareAttackers { .. } => Some(Action::DeclareAttackers(vec![cat])),
                _ => None,
            },
        );
        assert_eq!(s.players[1].life, 18);
        assert!(!s.objects.get(cat).tapped);
        assert!(!activatable(&mut s, cat, 0));
        pool(&mut s, P0, &[], 1);
        activate(&mut s, cat, 0, &[Target::Object(target)]);
        assert_eq!(zone(&s, cat), Zone::Graveyard);
        assert_eq!(zone(&s, target), Zone::Battlefield);
        settled(&mut s);
        assert_eq!(zone(&s, target), Zone::Graveyard);
    }
    let mut s = plains();
    let cat = put(&mut s, P0, "Undergrowth Leopard", Zone::Battlefield);
    put(&mut s, P1, "Llanowar Elves", Zone::Battlefield);
    pool(&mut s, P0, &[], 1);
    assert!(!activatable(&mut s, cat, 0));
}

const MISSION: &str = "Anthropological Mission";

fn quests(state: &GameState, source: ObjectId) -> i32 {
    use mtg_kernel::popular_counters_v1::{counter_count, CounterV1};
    counter_count(state, source, CounterV1::Quest)
}

#[test]
fn anthropological_mission_only_counts_own_noncreatures_and_keeps_the_third_draw() {
    let mut s = plains();
    let mission = put(&mut s, P0, MISSION, Zone::Battlefield);
    let elf = put(&mut s, P0, "Llanowar Elves", Zone::Hand);
    pool(&mut s, P0, &[ManaColor::G], 0);
    cast(&mut s, elf, &[]);
    settled(&mut s);
    let enemy = put(&mut s, P1, "Lightning Bolt", Zone::Hand);
    pool(&mut s, P1, &[ManaColor::R], 0);
    act(&mut s, Action::Pass);
    cast(&mut s, enemy, &[Target::Player(P0)]);
    settled(&mut s);
    assert_eq!(quests(&s, mission), 0);
    // Other counters on the same permanent must never satisfy the quest.
    s.objects.get_mut(mission).counters.charge = 3;
    let keep = put(&mut s, P0, "Mountain", Zone::Hand);
    for n in 1..=3 {
        let bolt = put(&mut s, P0, "Lightning Bolt", Zone::Hand);
        pool(&mut s, P0, &[ManaColor::R], 0);
        cast(&mut s, bolt, &[Target::Player(P1)]);
        if n < 3 {
            let Some(Decision::Discard {
                count: 1, choices, ..
            }) = settle(&mut s)
            else {
                panic!("expected discard")
            };
            assert_eq!(choices.len(), 2);
            assert_eq!(zone(&s, bolt), Zone::Stack);
            let drawn = choices.into_iter().find(|&card| card != keep).unwrap();
            act(&mut s, Action::Discard(vec![drawn]));
        }
        settled(&mut s);
        assert_eq!(quests(&s, mission), n);
        assert_eq!(s.objects.get(mission).counters.charge, 3);
        assert_eq!(s.players[0].hand.len(), 1 + usize::from(n == 3));
    }
}

#[test]
fn anthropological_mission_public_quest_changes_the_hash_and_empty_rows_are_omitted() {
    use mtg_kernel::policy_surface_v5::PolicySurfaceV5;
    use mtg_kernel::popular_counters_v1::CounterV1;
    use mtg_kernel::rl;

    let mut s = plains();
    let mission = put(&mut s, P0, MISSION, Zone::Battlefield);
    let bolt = put(&mut s, P0, "Lightning Bolt", Zone::Hand);
    pool(&mut s, P0, &[ManaColor::R], 0);
    cast(&mut s, bolt, &[Target::Player(P1)]);
    settled(&mut s);
    assert_eq!(quests(&s, mission), 1);
    let observe = |mut game: GameState| {
        rl::enable_public_shroud_v1(&mut game);
        let mut surface = PolicySurfaceV5::new_with_engine_priority_v1();
        let decision = surface.next_decision(&mut game).unwrap();
        let actor = decision.actor(&game).unwrap();
        rl::observe_policy_v5(&game, &surface, actor, 0, 0, 0, 1).unwrap()
    };
    let with_quest = observe(s.clone());
    let counters = &with_quest.projection.named_counters;
    assert_eq!(counters.len(), 1);
    assert_eq!(counters[0].host.object, mission);
    assert_eq!(
        counters[0].host.zone_change_count,
        s.objects.get(mission).zone_change_count
    );
    assert_eq!(counters[0].counts, [(CounterV1::Quest, 1)]);

    // Keep the decision and all ordinary public facts identical.
    s.eternal_v1.as_mut().unwrap().popular_counters = Default::default();
    let empty = observe(s);
    assert_ne!(
        with_quest.visible_projection_hash,
        empty.visible_projection_hash
    );
    let mut projection = serde_json::to_value(&with_quest.projection).unwrap();
    assert!(projection
        .as_object_mut()
        .unwrap()
        .remove("named_counters")
        .is_some());
    assert_eq!(projection, serde_json::to_value(&empty.projection).unwrap());
}

#[test]
fn anthropological_mission_uses_last_known_quest_count_after_removal() {
    for count in [2, 3] {
        let mut s = plains();
        let mission = put(&mut s, P0, MISSION, Zone::Battlefield);
        for _ in 0..count {
            let spell = put(&mut s, P0, "Lightning Bolt", Zone::Hand);
            pool(&mut s, P0, &[ManaColor::R], 0);
            cast(&mut s, spell, &[Target::Player(P1)]);
            settled(&mut s);
        }
        assert_eq!(quests(&s, mission), count);
        let before = s.players[0].hand.len();
        let library = s.players[0].library.len();
        let bolt = put(&mut s, P0, "Lightning Bolt", Zone::Hand);
        let removal = put(&mut s, P1, "Disenchant", Zone::Hand);
        pool(&mut s, P0, &[ManaColor::R], 0);
        pool(&mut s, P1, &[ManaColor::W], 1);
        cast(&mut s, bolt, &[Target::Player(P1)]);
        act(&mut s, Action::Pass);
        cast(&mut s, removal, &[Target::Object(mission)]);
        // With no other cards in hand the engine performs a forced discard.
        settled(&mut s);
        assert_eq!(zone(&s, mission), Zone::Graveyard);
        assert_eq!(quests(&s, mission), 0);
        assert_eq!(s.players[0].library.len(), library - 1);
        assert_eq!(s.players[0].hand.len(), before + usize::from(count == 3));
    }
}

const RANGER: &str = "Ranger-Captain of Eos";

#[test]
fn ranger_captain_may_decline_search_fail_to_find_or_take_a_small_creature() {
    for choice in 0..=2 {
        let mut s = plains();
        let elf = put(&mut s, P0, "Llanowar Elves", Zone::Library);
        let large = put(&mut s, P0, RANGER, Zone::Library);
        let artifact = put(&mut s, P0, "Sol Ring", Zone::Library);
        let ranger = put(&mut s, P0, RANGER, Zone::Hand);
        pool(&mut s, P0, &[ManaColor::W, ManaColor::W], 1);
        cast(&mut s, ranger, &[]);
        assert!(matches!(
            settle(&mut s),
            Some(Decision::ChooseEffectOption { .. })
        ));
        act(&mut s, Action::ChooseEffectOption(u16::from(choice != 0)));
        if choice != 0 {
            let Some(Decision::ChooseEffectTargets {
                legal_targets,
                can_finish,
                ..
            }) = settle(&mut s)
            else {
                panic!("expected search")
            };
            assert_eq!(legal_targets, vec![Target::Object(elf)]);
            assert!(can_finish);
            if choice == 2 {
                act(&mut s, Action::ChooseEffectTarget(Target::Object(elf)));
            } else {
                act(&mut s, Action::FinishEffectSelection);
            }
        }
        settled(&mut s);
        assert_eq!(
            zone(&s, elf),
            if choice == 2 {
                Zone::Hand
            } else {
                Zone::Library
            }
        );
        assert_eq!(zone(&s, large), Zone::Library);
        assert_eq!(zone(&s, artifact), Zone::Library);
    }
}

#[test]
fn ranger_captain_restricts_only_opposing_noncreature_casts_after_resolution() {
    let mut s = plains();
    let ranger = put(&mut s, P1, RANGER, Zone::Battlefield);
    let elf = put(&mut s, P0, "Llanowar Elves", Zone::Hand);
    let ring = put(&mut s, P0, "Sol Ring", Zone::Hand);
    let bolt = put(&mut s, P0, "Lightning Bolt", Zone::Hand);
    let own = put(&mut s, P1, "Lightning Bolt", Zone::Hand);
    pool(&mut s, P0, &[ManaColor::G, ManaColor::R], 1);
    pool(&mut s, P1, &[ManaColor::R], 0);
    act(&mut s, Action::Pass);
    activate(&mut s, ranger, 0, &[]);
    assert_eq!(zone(&s, ranger), Zone::Graveyard);
    act(&mut s, Action::Pass);
    assert!(castable(&mut s, bolt));
    settled(&mut s);
    assert!(castable(&mut s, elf));
    assert!(!castable(&mut s, ring));
    assert!(!castable(&mut s, bolt));
    act(&mut s, Action::Pass);
    assert!(castable(&mut s, own));
    to_next_turn(&mut s);
    pool(&mut s, P0, &[ManaColor::R], 0);
    act(&mut s, Action::Pass);
    assert!(castable(&mut s, bolt));
}

const HALIYA: &str = "Haliya, Guided by Light";

#[test]
fn haliya_gains_once_per_entry_and_draws_at_three_life_gained() {
    for third in [false, true] {
        let mut s = plains();
        let haliya = put(&mut s, P0, HALIYA, Zone::Hand);
        pool(&mut s, P0, &[ManaColor::W], 2);
        cast(&mut s, haliya, &[]);
        assert!(matches!(next(&mut s), Decision::ChooseCastMode { .. }));
        act(&mut s, Action::ChooseCastMode(engine::CastMode::Normal));
        settled(&mut s);
        assert_eq!(s.players[0].life, 21);
        let creature = put(&mut s, P0, "Clockwork Percussionist", Zone::Hand);
        pool(&mut s, P0, &[ManaColor::R], 0);
        cast(&mut s, creature, &[]);
        settled(&mut s);
        assert_eq!(s.players[0].life, 22, "one gain for an artifact creature");
        if third {
            let ring = put(&mut s, P0, "Sol Ring", Zone::Hand);
            pool(&mut s, P0, &[], 1);
            cast(&mut s, ring, &[]);
            settled(&mut s);
            assert_eq!(s.players[0].life, 23);
        }
        to_next_turn(&mut s);
        assert_eq!(s.players[0].hand.len(), usize::from(third));
        assert_eq!(zone(&s, haliya), Zone::Battlefield);
        let elf = put(&mut s, P1, "Llanowar Elves", Zone::Hand);
        pool(&mut s, P1, &[ManaColor::G], 0);
        cast(&mut s, elf, &[]);
        settled(&mut s);
        assert_eq!(s.players[0].life, if third { 23 } else { 22 });
    }
}

#[test]
fn haliya_checks_the_life_threshold_only_as_the_end_step_trigger_resolves() {
    let mut s = plains();
    put(&mut s, P0, HALIYA, Zone::Battlefield);
    let inspector = put(&mut s, P0, "Thraben Inspector", Zone::Hand);
    pool(&mut s, P0, &[ManaColor::W], 0);
    cast(&mut s, inspector, &[]);
    settled(&mut s);
    assert_eq!(s.players[0].life, 22, "creature and Clue");
    let swords = put(&mut s, P0, "Swords to Plowshares", Zone::Hand);
    run_until(
        &mut s,
        |s| s.step == Step::End && !s.stack.is_empty(),
        |_, _| None,
    );
    pool(&mut s, P0, &[ManaColor::W], 0);
    cast(&mut s, swords, &[Target::Object(inspector)]);
    settled(&mut s);
    assert_eq!(s.players[0].life, 23);
    assert_eq!(s.players[0].hand.len(), 1);
}

#[test]
fn haliya_warps_and_can_be_cast_normally_from_exile_on_a_later_turn() {
    let mut s = plains();
    let haliya = put(&mut s, P0, HALIYA, Zone::Hand);
    pool(&mut s, P0, &[ManaColor::W], 0);
    cast(&mut s, haliya, &[]);
    settled(&mut s);
    assert!(s.objects.get(haliya).v4.warped_v1);
    assert_eq!(s.players[0].life, 21);
    to_next_turn(&mut s);
    assert_eq!(zone(&s, haliya), Zone::Exile);
    to_next_turn(&mut s);
    pool(&mut s, P0, &[ManaColor::W], 0);
    assert!(!castable(&mut s, haliya));
    pool(&mut s, P0, &[], 2);
    cast(&mut s, haliya, &[]);
    settled(&mut s);
    assert_eq!(s.players[0].life, 22);
    assert!(!s.objects.get(haliya).v4.warped_v1);
    to_next_turn(&mut s);
    assert_eq!(zone(&s, haliya), Zone::Battlefield);
}

#[test]
fn molten_rain_damages_only_nonbasic_controllers_even_when_destruction_fails() {
    for (land, controller, after, life) in [
        ("Island", P1, Zone::Graveyard, 20),
        ("Great Furnace", P1, Zone::Graveyard, 18),
        ("Great Furnace", P0, Zone::Graveyard, 18),
        ("Rustvale Bridge", P1, Zone::Battlefield, 18),
    ] {
        let mut s = plains();
        let target = put(&mut s, controller, land, Zone::Battlefield);
        let spell = put(&mut s, P0, "Molten Rain", Zone::Hand);
        pool(&mut s, P0, &[ManaColor::R, ManaColor::R], 1);
        cast(&mut s, spell, &[Target::Object(target)]);
        settled(&mut s);
        assert_eq!(zone(&s, target), after);
        assert_eq!(s.players[controller.index()].life, life);
        assert_eq!(s.players[controller.opponent().index()].life, 20);
    }
}

const HOUND: &str = "Underworld Rage-Hound";

#[test]
fn underworld_rage_hound_escapes_by_exiling_three_others_and_enters_with_a_counter() {
    let mut s = plains();
    let hound = put(&mut s, P0, HOUND, Zone::Graveyard);
    let a = put(&mut s, P0, "Island", Zone::Graveyard);
    let b = put(&mut s, P0, "Forest", Zone::Graveyard);
    pool(&mut s, P0, &[ManaColor::R], 3);
    assert!(!castable(&mut s, hound));
    let c = put(&mut s, P0, "Plains", Zone::Graveyard);
    cast(&mut s, hound, &[]);
    while let Some(choice) = settle(&mut s) {
        let Decision::ChooseCostTargets { candidates, .. } = choice else {
            panic!("expected escape payment")
        };
        assert!(!candidates.contains(&hound));
        act(&mut s, Action::ChooseCostTarget(candidates[0]));
    }
    assert_eq!(zone(&s, hound), Zone::Battlefield);
    for card in [a, b, c] {
        assert_eq!(zone(&s, card), Zone::Exile);
    }
    assert_eq!(s.objects.get(hound).counters.plus1_plus1, 1);
    assert_eq!(power_toughness(&s, hound), (4, 2));
}

#[test]
fn underworld_rage_hound_normal_cast_and_mandatory_attack_when_able() {
    let mut s = plains();
    let hound = put(&mut s, P0, HOUND, Zone::Hand);
    pool(&mut s, P0, &[ManaColor::R], 1);
    cast(&mut s, hound, &[]);
    settled(&mut s);
    assert_eq!(power_toughness(&s, hound), (3, 1));
    to_next_turn(&mut s);
    to_next_turn(&mut s);
    run_until(&mut s, |s| s.step == Step::DeclareAttackers, |_, _| None);
    assert!(engine::step(&mut s, Action::DeclareAttackers(Vec::new())).is_err());
    act(&mut s, Action::DeclareAttackers(vec![hound]));
    run_until(&mut s, |s| s.step == Step::Main2, |_, _| None);
    assert_eq!(s.players[1].life, 17);
}

fn cast_vision(s: &mut GameState) {
    let vision = put(s, P0, "Vision of Love", Zone::Hand);
    pool(s, P0, &[ManaColor::R], 1);
    cast(s, vision, &[]);
}

#[test]
fn vision_of_love_sacrifices_one_chosen_artifact_on_resolution() {
    let mut s = plains();
    let elf = put(&mut s, P0, "Llanowar Elves", Zone::Battlefield);
    let ring = put(&mut s, P0, "Sol Ring", Zone::Battlefield);
    let furnace = put(&mut s, P0, "Great Furnace", Zone::Battlefield);
    let other = put(&mut s, P1, "Sol Ring", Zone::Battlefield);
    let card = put(&mut s, P0, "Island", Zone::Hand);
    cast_vision(&mut s);
    assert!(matches!(
        settle(&mut s),
        Some(Decision::ChooseEffectOption {
            option_count: 2,
            ..
        })
    ));
    assert_eq!(zone(&s, furnace), Zone::Battlefield);
    act(&mut s, Action::ChooseEffectOption(1));
    let Decision::ChooseEffectTargets { legal_targets, .. } = next(&mut s) else {
        panic!("expected artifact selection")
    };
    assert!(legal_targets.contains(&Target::Object(ring)));
    assert!(legal_targets.contains(&Target::Object(furnace)));
    assert!(!legal_targets.contains(&Target::Object(elf)));
    assert!(!legal_targets.contains(&Target::Object(other)));
    act(&mut s, Action::ChooseEffectTarget(Target::Object(furnace)));
    settled(&mut s);
    assert_eq!(zone(&s, furnace), Zone::Graveyard);
    assert_eq!(zone(&s, ring), Zone::Battlefield);
    assert_eq!(zone(&s, card), Zone::Hand);
    assert_eq!(s.players[0].hand.len(), 3);
}

#[test]
fn vision_of_love_discard_decline_and_no_resources() {
    for artifact in [false, true] {
        for discard in [false, true] {
            let mut s = plains();
            if artifact {
                put(&mut s, P0, "Sol Ring", Zone::Battlefield);
            }
            let card = put(&mut s, P0, "Mountain", Zone::Hand);
            cast_vision(&mut s);
            if artifact {
                assert!(matches!(
                    settle(&mut s),
                    Some(Decision::ChooseEffectOption { .. })
                ));
                act(&mut s, Action::ChooseEffectOption(0));
            }
            assert!(matches!(
                settle(&mut s),
                Some(Decision::ChooseEffectTargets {
                    can_finish: true,
                    ..
                })
            ));
            if discard {
                act(&mut s, Action::ChooseEffectTarget(Target::Object(card)));
            } else {
                act(&mut s, Action::FinishEffectSelection);
            }
            settled(&mut s);
            assert_eq!(
                zone(&s, card),
                if discard { Zone::Graveyard } else { Zone::Hand }
            );
            assert_eq!(s.players[0].hand.len(), if discard { 2 } else { 1 });
            assert_eq!(ours(&s, "Sol Ring").len(), usize::from(artifact));
        }
    }
    let mut s = plains();
    put(&mut s, P1, "Sol Ring", Zone::Battlefield);
    cast_vision(&mut s);
    settled(&mut s);
    assert!(s.players[0].hand.is_empty());
}
