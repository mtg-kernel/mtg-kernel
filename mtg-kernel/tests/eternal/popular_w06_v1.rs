//! December Standard spell coverage.
#![cfg(feature = "popular-202612-fixtures")]
use mtg_kernel::card_def::{card_id_by_name, CARD_DEFS};
use mtg_kernel::engine::{self, Action, Decision};
use mtg_kernel::ids::{ObjectId, PlayerId};
use mtg_kernel::mana::ManaColor::{self, *};
use mtg_kernel::state::{GameObject, GameState, ObjectStateV4, Step, Target, Zone};

const P0: PlayerId = PlayerId::P0;
const P1: PlayerId = PlayerId::P1;
fn id(name: &str) -> u16 {
    card_id_by_name(name).unwrap_or_else(|| panic!("{name}"))
}

fn game(library: &[&str]) -> GameState {
    let ids: Vec<u16> = library.iter().map(|name| id(name)).collect();
    let mut state = GameState::new_from_libraries(
        &ids,
        &ids,
        |id| CARD_DEFS[id as usize].object_name.into(),
        0x5046_0000_0000 + 0x3263,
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

fn life(state: &GameState, player: PlayerId) -> i32 {
    state.players[player.index()].life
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

#[test]
fn day_of_judgment_allows_regeneration_and_destroys_on_both_sides() {
    let mut s = plains();
    let ours = put(&mut s, P0, "Llanowar Elves", Zone::Battlefield);
    let theirs = put(&mut s, P1, "Llanowar Elves", Zone::Battlefield);
    let saved = put(&mut s, P1, "Llanowar Elves", Zone::Battlefield);
    mtg_kernel::eternal_vintage_e7b_v1::statics::add_regeneration_shield(&mut s, saved);
    let land = put(&mut s, P0, "Island", Zone::Battlefield);
    let spell = put(&mut s, P0, "Day of Judgment", Zone::Hand);
    pool(&mut s, P0, &[W, W], 2);
    cast(&mut s, spell, &[]);
    settled(&mut s);
    assert_eq!(zone(&s, ours), Zone::Graveyard);
    assert_eq!(zone(&s, theirs), Zone::Graveyard);
    assert_eq!(zone(&s, saved), Zone::Battlefield);
    assert!(s.objects.get(saved).tapped);
    assert_eq!(zone(&s, land), Zone::Battlefield);
}

#[test]
fn lightning_helix_gain_is_independent_of_damage_and_requires_legal_target() {
    for fizzle in [false, true] {
        let mut s = plains();
        let unicorn = put(&mut s, P1, "Benevolent Unicorn", Zone::Battlefield);
        let spell = put(&mut s, P0, "Lightning Helix", Zone::Hand);
        pool(&mut s, P0, &[R, W], 0);
        let target = if fizzle {
            Target::Object(unicorn)
        } else {
            Target::Player(P1)
        };
        cast(&mut s, spell, &[target]);
        if fizzle {
            let bolt = put(&mut s, P0, "Lightning Bolt", Zone::Hand);
            pool(&mut s, P0, &[R], 0);
            cast(&mut s, bolt, &[target]);
        }
        settled(&mut s);
        assert_eq!(life(&s, P0), if fizzle { 20 } else { 23 });
        assert_eq!(life(&s, P1), if fizzle { 20 } else { 18 });
    }
}

#[test]
fn inevitable_defeat_cannot_be_countered_and_drains_the_previous_controller() {
    for controller in [P0, P1] {
        let mut s = plains();
        let victim = put(&mut s, controller, "Llanowar Elves", Zone::Battlefield);
        s.objects.get_mut(victim).owner = controller.opponent();
        put(&mut s, P1, "Island", Zone::Battlefield);
        let spell = put(&mut s, P0, "Inevitable Defeat", Zone::Hand);
        let counter = put(&mut s, P0, "Counterspell", Zone::Hand);
        pool(&mut s, P0, &[R, W, B], 1);
        act(&mut s, Action::CastSpell(spell));
        assert!(
            matches!(next(&mut s),Decision::ChooseTargets{legal_targets,..} if legal_targets == [Target::Object(victim)])
        );
        act(&mut s, Action::ChooseTarget(Target::Object(victim)));
        pool(&mut s, P0, &[U, U], 0);
        cast(&mut s, counter, &[Target::Object(spell)]);
        settled(&mut s);
        assert_eq!(zone(&s, victim), Zone::Exile);
        assert_eq!(
            (life(&s, P0), life(&s, P1)),
            if controller == P0 { (20, 20) } else { (23, 17) }
        );
    }
}

#[test]
fn consult_the_star_charts_looks_by_land_count_and_kicker_changes_only_pick_count() {
    for (lands, kicked) in [(0, false), (1, true), (4, false), (4, true)] {
        let mut s = plains();
        let top = s.players[0].library.clone();
        for _ in 0..lands {
            put(&mut s, P0, "Plains", Zone::Battlefield);
        }
        put(&mut s, P1, "Plains", Zone::Battlefield);
        let spell = put(&mut s, P0, "Consult the Star Charts", Zone::Hand);
        pool(&mut s, P0, &[U, U], 2);
        cast(&mut s, spell, &[]);
        act(&mut s, Action::ChooseKicker(kicked));
        while let Some(choice) = settle(&mut s) {
            match choice {
                Decision::ChooseEffectTargets { legal_targets, .. } => {
                    assert!(legal_targets
                        .iter()
                        .all(|t| matches!(t,Target::Object(o) if top[..lands].contains(o))));
                    act(
                        &mut s,
                        Action::ChooseEffectTarget(*legal_targets.last().unwrap()),
                    );
                }
                other => panic!("{other:?}"),
            }
        }
        let taken = lands.min(if kicked { 2 } else { 1 });
        assert_eq!(s.players[0].hand.len(), taken);
        assert_eq!(s.players[0].library[0], top[lands]);
        assert!(s.players[0].hand.iter().all(|o| top[..lands].contains(o)));
    }
}

fn begin_mode(s: &mut GameState, spell: ObjectId, mode: u8) {
    cast(s, spell, &[]);
    if let Decision::ChooseSpellMode { legal_modes, .. } = next(s) {
        assert!(legal_modes.contains(&mode), "{legal_modes:?}");
        act(s, Action::ChooseSpellMode(mode));
    }
}

#[test]
fn fire_magic_tiers_charge_additional_mana_and_hit_both_sides() {
    for (mode, extra) in [(0, 0), (1, 2), (2, 5)] {
        let mut s = plains();
        let ours = put(&mut s, P0, "Gurmag Angler", Zone::Battlefield);
        let theirs = put(&mut s, P1, "Gurmag Angler", Zone::Battlefield);
        let spell = put(&mut s, P0, "Fire Magic", Zone::Hand);
        pool(&mut s, P0, &[R], extra);
        begin_mode(&mut s, spell, mode);
        settled(&mut s);
        assert_eq!(s.players[0].mana_pool, [0; 6]);
        for creature in [ours, theirs] {
            assert_eq!(s.objects.get(creature).damage, u32::from(mode) + 1);
        }
        assert_eq!((life(&s, P0), life(&s, P1)), (20, 20));
    }
}

#[test]
fn flashfreeze_filters_colored_spells_including_multicolor() {
    for (name, mana, generic, target, allowed) in [
        ("Lightning Bolt", vec![R], 0, true, true),
        ("Lightning Helix", vec![W, R], 0, true, true),
        ("Llanowar Elves", vec![G], 0, false, true),
        ("Day of Judgment", vec![W, W], 2, false, false),
    ] {
        let mut s = plains();
        let spell = put(&mut s, P0, name, Zone::Hand);
        let freeze = put(&mut s, P0, "Flashfreeze", Zone::Hand);
        pool(&mut s, P0, &mana, generic);
        cast(
            &mut s,
            spell,
            if target { &[Target::Player(P1)] } else { &[] },
        );
        pool(&mut s, P0, &[U], 1);
        assert_eq!(castable(&mut s, freeze), allowed);
        if allowed {
            cast(&mut s, freeze, &[Target::Object(spell)]);
            settled(&mut s);
            assert_eq!(zone(&s, spell), Zone::Graveyard);
            assert_eq!(life(&s, P1), 20);
        }
    }
}

#[test]
fn disdainful_stroke_checks_four_mana_threshold() {
    for (name, mana, generic, allowed) in [
        ("Day of Judgment", vec![W, W], 2, true),
        ("Llanowar Elves", vec![G], 0, false),
    ] {
        let mut s = plains();
        let elf = put(&mut s, P1, "Llanowar Elves", Zone::Battlefield);
        let spell = put(&mut s, P0, name, Zone::Hand);
        let stroke = put(&mut s, P0, "Disdainful Stroke", Zone::Hand);
        pool(&mut s, P0, &mana, generic);
        cast(&mut s, spell, &[]);
        pool(&mut s, P0, &[U], 1);
        assert_eq!(castable(&mut s, stroke), allowed);
        if allowed {
            cast(&mut s, stroke, &[Target::Object(spell)]);
            settled(&mut s);
            assert_eq!(zone(&s, elf), Zone::Battlefield);
        }
    }
}

#[test]
fn jeskai_revelation_returns_spells_or_permanents_makes_prowess_monks_and_draws() {
    for stack in [false, true] {
        let mut s = plains();
        let first = if stack {
            let day = put(&mut s, P0, "Day of Judgment", Zone::Hand);
            pool(&mut s, P0, &[W, W], 2);
            cast(&mut s, day, &[]);
            day
        } else {
            put(&mut s, P1, "Island", Zone::Battlefield)
        };
        let revelation = put(&mut s, P0, "Jeskai Revelation", Zone::Hand);
        pool(&mut s, P0, &[U, R, W], 4);
        cast(
            &mut s,
            revelation,
            &[Target::Object(first), Target::Player(P1)],
        );
        settled(&mut s);
        assert_eq!(zone(&s, first), Zone::Hand);
        assert_eq!(s.players[0].hand.len(), if stack { 3 } else { 2 });
        assert_eq!((life(&s, P0), life(&s, P1)), (24, 16));
        let monks = s.players[0].battlefield.clone();
        assert_eq!(monks.len(), 2);
        let bolt = put(&mut s, P0, "Lightning Bolt", Zone::Hand);
        pool(&mut s, P0, &[R], 0);
        cast(&mut s, bolt, &[Target::Player(P1)]);
        settled(&mut s);
        for monk in monks {
            assert_eq!(s.objects.get(monk).card_def, id("Monk Token"));
            assert_eq!(engine::effective_power(&s, monk), 2);
        }
    }
}

#[test]
fn jeskai_revelation_can_name_one_creature_twice_or_lose_its_first_target() {
    for remove in [false, true] {
        let mut s = plains();
        let elf = put(&mut s, P1, "Llanowar Elves", Zone::Battlefield);
        let spell = put(&mut s, P0, "Jeskai Revelation", Zone::Hand);
        pool(&mut s, P0, &[U, R, W], 4);
        cast(
            &mut s,
            spell,
            &[
                Target::Object(elf),
                if remove {
                    Target::Player(P1)
                } else {
                    Target::Object(elf)
                },
            ],
        );
        if remove {
            let bolt = put(&mut s, P0, "Lightning Bolt", Zone::Hand);
            pool(&mut s, P0, &[R], 0);
            cast(&mut s, bolt, &[Target::Object(elf)]);
        }
        settled(&mut s);
        assert_eq!(life(&s, P1), if remove { 16 } else { 20 });
        assert_eq!(
            zone(&s, elf),
            if remove { Zone::Graveyard } else { Zone::Hand }
        );
        assert_eq!(life(&s, P0), 24);
    }
}

#[test]
fn together_as_one_counts_distinct_colors_excluding_colorless_and_can_repeat_player() {
    for (mana, colorless, x) in [
        (vec![], 6, 0),
        (vec![U, U, R], 3, 2),
        (vec![W, U, B, R, G], 1, 5),
    ] {
        let mut s = plains();
        let spell = put(&mut s, P0, "Together as One", Zone::Hand);
        pool(&mut s, P0, &mana, colorless);
        cast(&mut s, spell, &[Target::Player(P1), Target::Player(P1)]);
        settled(&mut s);
        assert_eq!(s.players[1].hand.len(), x as usize);
        assert_eq!((life(&s, P0), life(&s, P1)), (20 + x, 20 - x));
    }
}

#[test]
fn settle_the_wreckage_only_exiles_attackers_and_search_is_optional_for_that_player() {
    for take in [0, 1, 2] {
        let mut s = plains();
        let a = put(&mut s, P0, "Gurmag Angler", Zone::Battlefield);
        let b = put(&mut s, P0, "Gurmag Angler", Zone::Battlefield);
        let idle = put(&mut s, P0, "Gurmag Angler", Zone::Battlefield);
        let spell = put(&mut s, P1, "Settle the Wreckage", Zone::Hand);
        for _ in 0..4 {
            put(&mut s, P1, "Plains", Zone::Battlefield);
        }
        let mut declared = false;
        for _ in 0..20 {
            match next(&mut s) {
                Decision::DeclareAttackers { .. } => {
                    act(&mut s, Action::DeclareAttackers(vec![a, b]));
                    declared = true;
                }
                Decision::CastSpellOrPass { player: P1, .. } if declared => break,
                Decision::CastSpellOrPass { .. } => act(&mut s, Action::Pass),
                other => panic!("{other:?}"),
            }
        }
        assert!(declared);
        cast(&mut s, spell, &[Target::Player(P0)]);
        while let Some(choice) = settle(&mut s) {
            let action = match choice {
                Decision::ChooseEffectOption { player: P0, .. } => {
                    Action::ChooseEffectOption(u16::from(take != 0))
                }
                Decision::ChooseEffectTargets {
                    player: P0,
                    max_targets: 2,
                    selected_count,
                    legal_targets,
                    ..
                } => {
                    if usize::from(selected_count) < take {
                        Action::ChooseEffectTarget(legal_targets[0])
                    } else {
                        Action::FinishEffectSelection
                    }
                }
                other => panic!("{other:?}"),
            };
            act(&mut s, action);
        }
        assert_eq!((zone(&s, a), zone(&s, b)), (Zone::Exile, Zone::Exile));
        assert_eq!(zone(&s, idle), Zone::Battlefield);
        assert_eq!(s.players[0].library.len(), 20 - take);
        assert_eq!(
            s.players[0]
                .battlefield
                .iter()
                .filter(|&&o| s.objects.get(o).tapped)
                .count(),
            take
        );
    }
}

#[test]
fn three_steps_ahead_all_seven_mode_sets_pay_total_and_resolve_in_order() {
    for (mode, extra, counter, copy, draw) in [
        (0, 1, true, false, false),
        (1, 3, false, true, false),
        (2, 2, false, false, true),
        (3, 4, true, true, false),
        (4, 3, true, false, true),
        (5, 5, false, true, true),
        (6, 6, true, true, true),
    ] {
        let mut s = plains();
        let elf = put(&mut s, P0, "Llanowar Elves", Zone::Battlefield);
        s.objects.get_mut(elf).tapped = true;
        s.objects.get_mut(elf).counters.plus1_plus1 = 1;
        let bolt = put(&mut s, P0, "Lightning Bolt", Zone::Hand);
        pool(&mut s, P0, &[R], 0);
        cast(&mut s, bolt, &[Target::Player(P1)]);
        let steps = put(&mut s, P0, "Three Steps Ahead", Zone::Hand);
        pool(&mut s, P0, if counter { &[U, U] } else { &[U] }, extra);
        begin_mode(&mut s, steps, mode);
        if counter {
            choose_target(&mut s, Target::Object(bolt));
        }
        if copy {
            choose_target(&mut s, Target::Object(elf));
        }
        if draw {
            let Some(Decision::Discard {
                choices, count: 1, ..
            }) = settle(&mut s)
            else {
                panic!("missing discard")
            };
            assert_eq!(choices.len(), 2);
            act(&mut s, Action::Discard(vec![choices[0]]));
        }
        settled(&mut s);
        assert_eq!(life(&s, P1), if counter { 20 } else { 17 });
        assert_eq!(s.players[0].mana_pool, [0; 6]);
        assert_eq!(s.players[0].hand.len(), usize::from(draw));
        assert_eq!(s.players[0].battlefield.len(), 1 + usize::from(copy));
        if copy {
            let token = s.players[0].battlefield[1];
            assert!(s.objects.get(token).v4.is_token);
            assert!(!s.objects.get(token).tapped);
            assert_eq!(engine::effective_power(&s, token), 1);
        }
    }
}

#[test]
fn three_steps_ahead_counter_needs_second_blue_and_copy_takes_a_controlled_artifact() {
    let mut s = plains();
    let rock = put(&mut s, P0, "Sol Ring", Zone::Battlefield);
    s.objects.get_mut(rock).tapped = true;
    put(&mut s, P1, "Sol Ring", Zone::Battlefield);
    let bolt = put(&mut s, P0, "Lightning Bolt", Zone::Hand);
    pool(&mut s, P0, &[R], 0);
    cast(&mut s, bolt, &[Target::Player(P1)]);
    let steps = put(&mut s, P0, "Three Steps Ahead", Zone::Hand);
    pool(&mut s, P0, &[U], 3);
    cast(&mut s, steps, &[]);
    assert!(matches!(next(&mut s),Decision::ChooseSpellMode{legal_modes,..} if legal_modes==[1,2]));
    act(&mut s, Action::ChooseSpellMode(1));
    assert!(
        matches!(next(&mut s),Decision::ChooseTargets{legal_targets,..} if legal_targets==[Target::Object(rock)])
    );
    choose_target(&mut s, Target::Object(rock));
    settled(&mut s);
    assert_eq!(s.players[0].battlefield.len(), 2);
}

#[test]
fn jaces_machinations_empowers_before_instant_loyalty_on_opponents_turn_and_expires() {
    for activate in [false, true] {
        let mut s = plains();
        s.priority_player = P1;
        let spell = put(&mut s, P1, "Jace's Machinations", Zone::Hand);
        pool(&mut s, P1, &[U], 2);
        cast(&mut s, spell, &[]);
        settled(&mut s);
        let jace = s.players[1].battlefield[0];
        assert_eq!(s.objects.get(jace).card_def, id("Jace Token"));
        assert_eq!(mtg_kernel::planeswalker_v1::loyalty(&s, jace), Some(8));
        if s.priority_player != P1 {
            act(&mut s, Action::Pass);
        }
        assert!(priority(&mut s).1.contains(&(jace, 1)));
        if activate {
            act(&mut s, Action::ActivateAbility(jace, 1));
            settled(&mut s);
            assert_eq!(mtg_kernel::planeswalker_v1::loyalty(&s, jace), Some(5));
            assert_eq!(s.players[1].hand.len(), 1);
            if s.priority_player != P1 {
                act(&mut s, Action::Pass);
            }
            assert!(!priority(&mut s).1.contains(&(jace, 0)));
        }
        for _ in 0..100 {
            match next(&mut s) {
                Decision::CastSpellOrPass {
                    player: P1,
                    activatable_abilities,
                    ..
                } if s.active_player == P1 && s.step == Step::Upkeep => {
                    assert!(!activatable_abilities.contains(&(jace, 1)));
                    break;
                }
                Decision::CastSpellOrPass { .. } => act(&mut s, Action::Pass),
                Decision::DeclareAttackers { .. } => act(&mut s, Action::DeclareAttackers(vec![])),
                other => panic!("{other:?}"),
            }
        }
        assert_eq!((s.active_player, s.step), (P1, Step::Upkeep));
    }
}

fn bolt_on_stack(s: &mut GameState) -> ObjectId {
    let bolt = put(s, P0, "Lightning Bolt", Zone::Hand);
    pool(s, P0, &[R], 0);
    cast(s, bolt, &[Target::Player(P1)]);
    bolt
}

#[test]
fn countersculpt_can_pay_extra_or_reveal_even_with_the_mana() {
    for reveal in [false, true] {
        let mut s = plains();
        let bolt = bolt_on_stack(&mut s);
        let spell = put(&mut s, P0, "Countersculpt", Zone::Hand);
        put(&mut s, P0, "Llanowar Elves", Zone::Hand);
        pool(&mut s, P0, &[U, U], 0);
        assert!(!castable(&mut s, spell), "non-Jace does not pay behold");
        let jace = put(&mut s, P0, "Jace, the Mind Sculptor", Zone::Hand);
        pool(&mut s, P0, &[], 1);
        begin_mode(&mut s, spell, u8::from(reveal));
        choose_target(&mut s, Target::Object(bolt));
        settled(&mut s);
        assert_eq!(s.players[0].mana_pool[C.pool_index()], u8::from(reveal));
        assert_eq!(
            s.known_hand_cards(P1, P0)
                .iter()
                .any(|known| known.object == jace),
            reveal
        );
        assert_eq!(zone(&s, jace), Zone::Hand);
        assert_eq!(life(&s, P1), 20);
        let token = s.players[0].battlefield[0];
        assert_eq!(s.objects.get(token).card_def, id("Jace Token"));
        assert_eq!(mtg_kernel::planeswalker_v1::loyalty(&s, token), Some(1));
    }
}

#[test]
fn countersculpt_chooses_a_controlled_jace_or_reveals_a_specific_card_then_empowers_existing_token()
{
    for reveal in [false, true] {
        let mut s = plains();
        let machinations = put(&mut s, P0, "Jace's Machinations", Zone::Hand);
        pool(&mut s, P0, &[U], 2);
        cast(&mut s, machinations, &[]);
        settled(&mut s);
        let token = s.players[0].battlefield[0];
        let bolt = bolt_on_stack(&mut s);
        let spell = put(&mut s, P0, "Countersculpt", Zone::Hand);
        let first = put(&mut s, P0, "Jace, the Mind Sculptor", Zone::Hand);
        let second = put(&mut s, P0, "Jace, the Mind Sculptor", Zone::Hand);
        pool(&mut s, P0, &[U, U], 0);
        begin_mode(&mut s, spell, 1);
        choose_target(&mut s, Target::Object(bolt));
        assert!(matches!(
            next(&mut s),
            Decision::ChooseEffectOption {
                option_count: 2,
                ..
            }
        ));
        act(&mut s, Action::ChooseEffectOption(u16::from(reveal)));
        if reveal {
            assert!(
                matches!(next(&mut s),Decision::ChooseCostTargets{candidates,..} if candidates==[first,second])
            );
            act(&mut s, Action::ChooseCostTarget(second));
        }
        settled(&mut s);
        assert_eq!(
            s.known_hand_cards(P1, P0)
                .iter()
                .any(|known| known.object == second),
            reveal
        );
        assert_eq!(s.players[0].battlefield, [token]);
        assert_eq!(mtg_kernel::planeswalker_v1::loyalty(&s, token), Some(9));
        assert_eq!(life(&s, P1), 20);
    }
}

#[test]
fn three_steps_ahead_can_escape_when_only_the_draw_mode_is_payable() {
    let mut s = plains();
    put(&mut s, P0, "Underworld Breach", Zone::Battlefield);
    let steps = put(&mut s, P0, "Three Steps Ahead", Zone::Graveyard);
    let fuel = ["Island", "Swamp", "Forest"].map(|name| put(&mut s, P0, name, Zone::Graveyard));
    pool(&mut s, P0, &[U], 2);
    begin_mode(&mut s, steps, 2);
    while let Some(choice) = settle(&mut s) {
        let action = match choice {
            Decision::ChooseCostTargets { candidates, .. } => {
                Action::ChooseCostTarget(candidates[0])
            }
            Decision::Discard {
                choices, count: 1, ..
            } => Action::Discard(vec![choices[0]]),
            other => panic!("{other:?}"),
        };
        act(&mut s, action);
    }
    assert!(fuel.into_iter().all(|o| zone(&s, o) == Zone::Exile));
    assert_eq!(s.players[0].hand.len(), 1);
    assert_eq!(s.players[0].mana_pool, [0; 6]);
}
