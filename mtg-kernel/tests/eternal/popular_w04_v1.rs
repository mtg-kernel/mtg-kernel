//! Native rules tests for the December 2026 W04 cards.
#![cfg(feature = "popular-202612-fixtures")]

use mtg_kernel::card_def::{card_id_by_name, mana_color_mask, CARD_DEFS};
use mtg_kernel::engine::{self, Action, CastMode, Decision};
use mtg_kernel::event::{self, ProposedEvent};
use mtg_kernel::ids::{ObjectId, PlayerId};
use mtg_kernel::mana::ManaColor::{self, B, G, R, U, W};
use mtg_kernel::state::{GameObject, GameState, ObjectStateV4, Step, Target, Zone};

const P0: PlayerId = PlayerId::P0;
const P1: PlayerId = PlayerId::P1;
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
fn cast_finished(state: &mut GameState) {
    assert!(
        matches!(next(state), Decision::CastSpellOrPass { .. }),
        "the cast completes"
    );
}
fn exile(state: &mut GameState, object: ObjectId) {
    event::propose_and_commit(state, ProposedEvent::zone_change(object, Zone::Exile));
}

#[test]
fn wear_tear_each_half_has_its_own_targets_cost_color_and_value() {
    for (mode, color, generic, value) in [(0, R, 1, 2), (1, W, 0, 1)] {
        let mut s = plains();
        let a = put(&mut s, P1, "Ensnaring Bridge", Zone::Battlefield);
        let e = put(&mut s, P0, "Exploration", Zone::Battlefield);
        let spell = put(&mut s, P0, "Wear // Tear", Zone::Hand);
        assert_eq!(engine::object_mana_value(&s, spell), 3);
        assert_eq!(
            engine::object_color_mask(&s, spell),
            mana_color_mask(R) | mana_color_mask(W)
        );
        pool(&mut s, P0, &[color], generic);
        let (target, other) = if mode == 0 { (a, e) } else { (e, a) };
        cast_mode(&mut s, spell, mode, &[Target::Object(target)]);
        cast_finished(&mut s);
        assert_eq!(engine::object_color_mask(&s, spell), mana_color_mask(color));
        assert_eq!(engine::object_mana_value(&s, spell), value);
        assert_eq!(s.players[0].mana_pool, [0; 6]);
        settled(&mut s);
        assert_eq!(zone(&s, target), Zone::Graveyard);
        assert_eq!(zone(&s, other), Zone::Battlefield);
        assert_eq!(zone(&s, spell), Zone::Graveyard);
        assert_eq!(engine::object_mana_value(&s, spell), 3);
    }
}

#[test]
fn wear_tear_fuse_is_one_spell_and_keeps_each_remaining_legal_target() {
    for removed in [None, Some(0), Some(1)] {
        let mut s = plains();
        let a = put(&mut s, P1, "Ensnaring Bridge", Zone::Battlefield);
        let e = put(&mut s, P0, "Exploration", Zone::Battlefield);
        let spell = put(&mut s, P0, "Wear // Tear", Zone::Hand);
        pool(&mut s, P0, &[R, W], 1);
        act(&mut s, Action::CastSpell(spell));
        assert!(
            matches!(next(&mut s), Decision::ChooseSpellMode { legal_modes, .. } if legal_modes == [0,1,2])
        );
        act(&mut s, Action::ChooseSpellMode(2));
        for target in [a, e] {
            assert!(
                matches!(next(&mut s), Decision::ChooseTargets { legal_targets, .. } if legal_targets == [Target::Object(target)])
            );
            choose_target(&mut s, Target::Object(target));
        }
        cast_finished(&mut s);
        assert_eq!(s.stack.len(), 1);
        assert_eq!(s.players[0].mana_pool, [0; 6]);
        assert_eq!(engine::object_mana_value(&s, spell), 3);
        assert_eq!(
            engine::object_color_mask(&s, spell),
            mana_color_mask(R) | mana_color_mask(W)
        );
        if let Some(i) = removed {
            exile(&mut s, [a, e][i]);
        }
        settled(&mut s);
        for (i, target) in [a, e].into_iter().enumerate() {
            assert_eq!(
                zone(&s, target),
                if removed == Some(i) {
                    Zone::Exile
                } else {
                    Zone::Graveyard
                }
            );
        }
    }
}

#[test]
fn wear_tear_breach_cannot_fuse_even_with_both_targets_and_mana() {
    let mut s = plains();
    mtg_kernel::rl::enable_public_shroud_v1(&mut s);
    put(&mut s, P0, "Underworld Breach", Zone::Battlefield);
    put(&mut s, P1, "Ensnaring Bridge", Zone::Battlefield);
    for _ in 0..3 {
        put(&mut s, P0, "Plains", Zone::Graveyard);
    }
    let spell = put(&mut s, P0, "Wear // Tear", Zone::Graveyard);
    pool(&mut s, P0, &[R, W], 1);
    assert!(castable(&mut s, spell));
    act(&mut s, Action::CastSpell(spell));
    assert!(
        matches!(next(&mut s), Decision::ChooseSpellMode { legal_modes, .. } if legal_modes == [0,1])
    );
}

fn cast(state: &mut GameState, spell: ObjectId, targets: &[Target]) {
    assert!(castable(state, spell));
    act(state, Action::CastSpell(spell));
    for &target in targets {
        choose_target(state, target);
    }
}

#[test]
fn end_of_the_hunt_opponent_breaks_creature_planeswalker_tie() {
    let mut s = plains();
    let mine = put(&mut s, P0, "Gurmag Angler", Zone::Battlefield);
    let small = put(&mut s, P1, "Wall of Roots", Zone::Battlefield);
    let walker = put(&mut s, P1, "Jace, the Mind Sculptor", Zone::Hand);
    event::propose_and_commit(
        &mut s,
        ProposedEvent::zone_change(walker, Zone::Battlefield),
    );
    let creature = put(&mut s, P1, "Ravenous Baloth", Zone::Battlefield);
    let spell = put(&mut s, P0, "End of the Hunt", Zone::Hand);
    pool(&mut s, P0, &[B], 1);
    cast(&mut s, spell, &[Target::Player(P1)]);
    let Some(Decision::ChooseEffectTargets {
        player,
        legal_targets,
        can_finish,
        ..
    }) = settle(&mut s)
    else {
        panic!("opponent's tied choice")
    };
    assert_eq!(player, P1);
    assert!(!can_finish);
    assert_eq!(
        legal_targets,
        [Target::Object(walker), Target::Object(creature)]
    );
    act(&mut s, Action::ChooseEffectTarget(Target::Object(walker)));
    settled(&mut s);
    assert_eq!(zone(&s, walker), Zone::Exile);
    for id in [mine, small, creature] {
        assert_eq!(zone(&s, id), Zone::Battlefield);
    }
}

#[test]
fn glistening_deluge_applies_the_extra_penalty_once_and_only_to_current_creatures() {
    let mut s = plains();
    let wall = put(&mut s, P0, "Wall of Roots", Zone::Battlefield);
    let bird = put(&mut s, P1, "Birds of Paradise", Zone::Battlefield);
    let green_white = put(&mut s, P1, "Omnath, Locus of Creation", Zone::Battlefield);
    let angler = put(&mut s, P1, "Gurmag Angler", Zone::Battlefield);
    let spell = put(&mut s, P0, "Glistening Deluge", Zone::Hand);
    pool(&mut s, P0, &[B, B], 1);
    cast(&mut s, spell, &[]);
    settled(&mut s);
    assert_eq!(engine::effective_toughness(&s, wall), 2);
    assert_eq!(engine::effective_power(&s, angler), 4);
    assert_eq!(engine::effective_toughness(&s, green_white), 1);
    assert_eq!(zone(&s, bird), Zone::Graveyard);
    let late = put(&mut s, P0, "Birds of Paradise", Zone::Battlefield);
    assert_eq!(engine::effective_toughness(&s, late), 1);
}

#[test]
fn ingot_chewer_evocation_is_independent_of_the_artifact_trigger() {
    for (evoke, has_artifact) in [(false, true), (true, true), (true, false)] {
        let mut s = plains();
        let target = has_artifact.then(|| put(&mut s, P1, "Ensnaring Bridge", Zone::Battlefield));
        let spell = put(&mut s, P0, "Ingot Chewer", Zone::Hand);
        pool(&mut s, P0, &[R], if evoke { 0 } else { 4 });
        cast(&mut s, spell, &[]);
        while let Some(decision) = settle(&mut s) {
            let answer = match decision {
                Decision::ChooseCastMode { .. } => Action::ChooseCastMode(if evoke {
                    CastMode::Alternative
                } else {
                    CastMode::Normal
                }),
                Decision::ChooseTargets { .. } => {
                    Action::ChooseTarget(Target::Object(target.unwrap()))
                }
                Decision::ChooseEffectTargets { .. } => {
                    Action::ChooseEffectTarget(Target::Object(target.unwrap()))
                }
                other => panic!("{other:?}"),
            };
            act(&mut s, answer);
        }
        assert_eq!(
            zone(&s, spell),
            if evoke {
                Zone::Graveyard
            } else {
                Zone::Battlefield
            }
        );
        if let Some(id) = target {
            assert_eq!(zone(&s, id), Zone::Graveyard);
        }
    }
}

#[test]
fn mox_amber_uses_current_control_and_colors_for_both_payment_paths() {
    let mut s = plains();
    let mox = put(&mut s, P0, "Mox Amber", Zone::Hand);
    cast(&mut s, mox, &[]);
    settled(&mut s);
    put(&mut s, P1, "Omnath, Locus of Creation", Zone::Battlefield);
    put(&mut s, P0, "Birds of Paradise", Zone::Battlefield);
    let blue = put(&mut s, P0, "Ponder", Zone::Hand);
    // Nonlegends and opposing legends grant no colors. Tap the Bird to
    // isolate the Mox when checking automatic payment.
    let bird = *s.players[0].battlefield.last().unwrap();
    s.objects.get_mut(bird).tapped = true;
    assert!(!castable(&mut s, blue));
    let mut empty = s.clone();
    act(&mut empty, Action::ActivateManaAbility(mox));
    assert!(empty.objects.get(mox).tapped);
    assert_eq!(empty.players[0].mana_pool, [0; 6]);
    let jace = put(&mut s, P0, "Jace, the Mind Sculptor", Zone::Hand);
    event::propose_and_commit(&mut s, ProposedEvent::zone_change(jace, Zone::Battlefield));
    assert!(castable(&mut s, blue));
    let mut paid = s.clone();
    cast(&mut paid, blue, &[]);
    cast_finished(&mut paid);
    assert!(paid.objects.get(mox).tapped);
    put(&mut s, P0, "Omnath, Locus of Creation", Zone::Battlefield);
    let _ = next(&mut s);
    assert!(engine::step(&mut s, Action::ActivateManaAbilityChoice(mox, B)).is_err());
    act(&mut s, Action::ActivateManaAbilityChoice(mox, R));
    assert_eq!(s.players[0].mana_pool[R.pool_index()], 1);
}

#[test]
fn strix_serenade_filters_spell_types_and_gives_the_caster_a_bird() {
    for (name, colors, generic, legal) in [
        ("Ensnaring Bridge", &[][..], 3, true),
        ("Wall of Roots", &[G][..], 1, true),
        ("Jace, the Mind Sculptor", &[U, U][..], 2, true),
        ("Exploration", &[G][..], 0, false),
        ("Ponder", &[U][..], 0, false),
    ] {
        let mut s = plains();
        let spell = put(&mut s, P0, name, Zone::Hand);
        let strix = put(&mut s, P1, "Strix Serenade", Zone::Hand);
        pool(&mut s, P0, colors, generic);
        cast(&mut s, spell, &[]);
        act(&mut s, Action::Pass);
        pool(&mut s, P1, &[U], 0);
        assert_eq!(castable(&mut s, strix), legal, "{name}");
        if legal {
            cast(&mut s, strix, &[Target::Object(spell)]);
            settled(&mut s);
            assert_eq!(zone(&s, spell), Zone::Graveyard);
            let [bird] = s.players[0].battlefield[..] else {
                panic!("one Bird")
            };
            assert_eq!(s.objects.get(bird).card_def, id("Swan Song Bird Token"));
            assert_eq!(engine::effective_power(&s, bird), 2);
            assert!(engine::has_effective_keyword(
                &s,
                bird,
                mtg_kernel::card_def::Keywords::FLYING
            ));
        }
    }
}

fn enter(state: &mut GameState, player: PlayerId, name: &str) -> ObjectId {
    let object = put(state, player, name, Zone::Hand);
    event::propose_and_commit(state, ProposedEvent::zone_change(object, Zone::Battlefield));
    object
}

fn activate(state: &mut GameState, source: ObjectId, index: u8) {
    assert!(priority(state).1.contains(&(source, index)));
    act(state, Action::ActivateAbility(source, index));
}

const THEORIST: &str = "The Theorist, Jace Beleren";

#[test]
fn theorist_illusion_and_opponent_draw_step() {
    let mut s = plains();
    let jace = put(&mut s, P0, THEORIST, Zone::Hand);
    pool(&mut s, P0, &[U, U], 2);
    cast(&mut s, jace, &[]);
    settled(&mut s);
    assert_eq!(mtg_kernel::planeswalker_v1::loyalty(&s, jace), Some(3));
    activate(&mut s, jace, 0);
    settled(&mut s);
    assert_eq!(mtg_kernel::planeswalker_v1::loyalty(&s, jace), Some(4));
    let token = *s.players[0].battlefield.last().unwrap();
    assert_eq!(s.objects.get(token).card_def, id("Blue Illusion Token"));
    assert_eq!(s.objects.get(token).name, "Illusion Token");
    assert_eq!(engine::effective_power(&s, token), 1);
    assert_eq!(engine::object_color_mask(&s, token), mana_color_mask(U));
    for active in [P0, P1] {
        let mut draw = s.clone();
        draw.turn = 2;
        draw.active_player = active;
        draw.priority_player = active;
        draw.step = Step::Upkeep;
        act(&mut draw, Action::Pass);
        act(&mut draw, Action::Pass);
        settled(&mut draw);
        assert_eq!(draw.step, Step::Draw);
        assert_eq!(draw.players[0].hand.len(), 1);
        assert_eq!(draw.players[1].hand.len(), usize::from(active == P1));
    }
}

#[test]
fn theorist_bounces_zero_or_one_only_on_the_opposing_side() {
    for choose in [false, true] {
        let mut s = plains();
        let jace = enter(&mut s, P0, THEORIST);
        put(&mut s, P0, "Wall of Roots", Zone::Battlefield);
        put(&mut s, P1, "Exploration", Zone::Battlefield);
        let a = put(&mut s, P1, "Ensnaring Bridge", Zone::Battlefield);
        let c = put(&mut s, P1, "Wall of Roots", Zone::Battlefield);
        activate(&mut s, jace, 1);
        let legal = match next(&mut s) {
            Decision::ChooseTargets {
                legal_targets,
                can_finish: true,
                ..
            }
            | Decision::ChooseEffectTargets {
                legal_targets,
                can_finish: true,
                ..
            } => legal_targets,
            other => panic!("{other:?}"),
        };
        assert_eq!(legal, [Target::Object(a), Target::Object(c)]);
        if choose {
            choose_target(&mut s, Target::Object(a));
        } else {
            act(&mut s, Action::FinishEffectSelection);
        }
        settled(&mut s);
        assert_eq!(
            zone(&s, a),
            if choose {
                Zone::Hand
            } else {
                Zone::Battlefield
            }
        );
        assert_eq!(mtg_kernel::planeswalker_v1::loyalty(&s, jace), Some(1));
    }
}

#[test]
fn theorist_counts_hand_after_drawing_even_if_loyalty_cost_kills_jace() {
    let mut s = plains();
    let jace = enter(&mut s, P0, THEORIST);
    mtg_kernel::planeswalker_v1::change_loyalty(&mut s, jace, 3);
    put(&mut s, P0, "Plains", Zone::Hand);
    let mine = put(&mut s, P0, "Wall of Roots", Zone::Battlefield);
    let theirs = put(&mut s, P1, "Wall of Roots", Zone::Battlefield);
    activate(&mut s, jace, 2);
    settled(&mut s);
    assert_eq!(zone(&s, jace), Zone::Graveyard);
    assert_eq!(s.players[0].hand.len(), 4);
    assert_eq!(engine::effective_power(&s, mine), 4);
    assert_eq!(engine::effective_power(&s, theirs), 0);
}

#[test]
fn avengers_disassembled_all_three_modes_and_tapped_basic() {
    for mode in [0, 1, 2] {
        let mut s = plains();
        let creature = put(&mut s, P0, "Hypnotic Specter", Zone::Battlefield);
        let land = put(&mut s, P1, "Taiga", Zone::Battlefield);
        let spell = put(&mut s, P0, "Avengers Disassembled", Zone::Hand);
        pool(&mut s, P0, &[R, R], 1);
        let target = [Target::Object(land)];
        cast_mode(&mut s, spell, mode, if mode == 0 { &[] } else { &target });
        if mode != 0 {
            assert!(matches!(
                settle(&mut s),
                Some(Decision::ChooseEffectOption { player: P1, .. })
            ));
            act(&mut s, Action::ChooseEffectOption(u16::from(mode == 2)));
            if mode == 2 {
                let Some(Decision::ChooseEffectTargets {
                    player: P1,
                    legal_targets,
                    ..
                }) = settle(&mut s)
                else {
                    panic!("land controller searches")
                };
                let Target::Object(chosen) = legal_targets[0] else {
                    panic!()
                };
                act(&mut s, Action::ChooseEffectTarget(Target::Object(chosen)));
                settled(&mut s);
                assert_eq!(zone(&s, chosen), Zone::Battlefield);
                assert!(s.objects.get(chosen).tapped);
            }
        }
        settled(&mut s);
        assert_eq!(
            zone(&s, creature),
            if mode == 1 {
                Zone::Battlefield
            } else {
                Zone::Graveyard
            }
        );
        assert_eq!(
            zone(&s, land),
            if mode == 0 {
                Zone::Battlefield
            } else {
                Zone::Graveyard
            }
        );
        assert_eq!(s.players[1].library.len(), if mode == 2 { 19 } else { 20 });
    }
}

#[test]
fn avengers_disassembled_loses_its_only_target_and_does_no_damage() {
    let mut s = plains();
    let creature = put(&mut s, P0, "Hypnotic Specter", Zone::Battlefield);
    let land = put(&mut s, P1, "Taiga", Zone::Battlefield);
    let spell = put(&mut s, P0, "Avengers Disassembled", Zone::Hand);
    pool(&mut s, P0, &[R, R], 1);
    cast_mode(&mut s, spell, 2, &[Target::Object(land)]);
    cast_finished(&mut s);
    exile(&mut s, land);
    settled(&mut s);
    assert_eq!(zone(&s, creature), Zone::Battlefield);
}

#[test]
fn ancient_vendetta_names_a_basic_and_takes_up_to_four_across_all_zones() {
    for take in [0, 4] {
        let mut s = plains();
        let yard = put(&mut s, P1, "Plains", Zone::Graveyard);
        let hand = put(&mut s, P1, "Plains", Zone::Hand);
        let other = put(&mut s, P1, "Island", Zone::Hand);
        let before = s.players[1].library.clone();
        let spell = put(&mut s, P0, "Ancient Vendetta", Zone::Hand);
        pool(&mut s, P0, &[B], 3);
        cast(&mut s, spell, &[Target::Player(P1)]);
        let groups = mtg_kernel::popular_w04_v1::vendetta_names();
        let group = groups.iter().position(|g| g.contains(&"Plains")).unwrap();
        let index = groups[group].iter().position(|&n| n == "Plains").unwrap();
        for option in [group, index] {
            assert!(matches!(
                settle(&mut s),
                Some(Decision::ChooseEffectOption { player: P0, .. })
            ));
            act(&mut s, Action::ChooseEffectOption(option as u16));
        }
        let Some(Decision::ChooseEffectTargets {
            player: P0,
            max_targets: 4,
            can_finish: true,
            legal_targets,
            ..
        }) = settle(&mut s)
        else {
            panic!("optional named subset")
        };
        assert_eq!(legal_targets.len(), 22);
        assert!(!legal_targets.contains(&Target::Object(other)));
        let look = mtg_kernel::eternal_sideboard_s1a_v1::surgical_search_look_v1;
        assert!(look(&s, P1).unwrap().is_none());
        let mut changed = s.clone();
        let Some(mtg_kernel::effect::PendingEffectChoice::SelectTargets { legal, .. }) = changed
            .engine
            .pending_effect
            .as_mut()
            .unwrap()
            .choice
            .as_mut()
        else {
            panic!("Vendetta search")
        };
        legal.swap(0, 1);
        assert!(look(&changed, P0).is_err());
        assert_eq!(
            look(&s, P0).unwrap().unwrap().hand_printings,
            ["Island", "Plains"]
        );
        if take == 0 {
            act(&mut s, Action::FinishEffectSelection);
        } else {
            for id in [yard, hand, before[0], before[1]] {
                act(&mut s, Action::ChooseEffectTarget(Target::Object(id)));
            }
        }
        settled(&mut s);
        assert_eq!(s.exile.len(), take);
        assert_eq!(zone(&s, other), Zone::Hand);
        assert_ne!(s.players[1].library, before);
    }
}

#[test]
fn ultima_destroys_together_discards_waiting_deaths_and_ends_the_turn() {
    let mut s = plains();
    let artifact = put(&mut s, P0, "Ensnaring Bridge", Zone::Battlefield);
    let death = put(&mut s, P1, "Ichor Wellspring", Zone::Battlefield);
    let creature = put(&mut s, P1, "Wall of Roots", Zone::Battlefield);
    let enchantment = put(&mut s, P0, "Exploration", Zone::Battlefield);
    let spell = put(&mut s, P0, "Ultima", Zone::Hand);
    for _ in 0..8 {
        put(&mut s, P0, "Plains", Zone::Hand);
    }
    pool(&mut s, P0, &[W, W], 3);
    cast(&mut s, spell, &[]);
    let Some(Decision::Discard {
        player: P0,
        count: 1,
        choices,
    }) = settle(&mut s)
    else {
        panic!("cleanup discard")
    };
    assert_eq!(s.step, Step::Cleanup);
    assert_eq!(zone(&s, spell), Zone::Exile);
    assert_eq!(zone(&s, enchantment), Zone::Battlefield);
    for id in [artifact, death, creature] {
        assert_eq!(zone(&s, id), Zone::Graveyard);
    }
    act(&mut s, Action::Discard(vec![choices[0]]));
    settled(&mut s);
    assert_eq!(s.active_player, P1);
    assert_eq!(s.players[0].hand.len(), 7);
    assert!(s.players[1].hand.is_empty());
}

/// `actor`'s Thespian's Stage becomes a copy of `land`. As a copy, its own
/// ability follows the printed ones of the copied card.
fn stage_copy(s: &mut GameState, actor: PlayerId, stage: ObjectId, land: ObjectId) {
    let shown = s.objects.get(stage).card_def;
    let own = if shown == id("Thespian's Stage") {
        0
    } else {
        CARD_DEFS[shown as usize].activated_abilities.len() as u8
    };
    s.objects.get_mut(stage).tapped = false;
    pool(s, actor, &[], 2);
    activate(s, stage, own);
    choose_target(s, Target::Object(land));
    settled(s);
    assert_eq!(s.objects.get(stage).card_def, s.objects.get(land).card_def);
}

fn is_creature(s: &GameState, object: ObjectId) -> bool {
    engine::object_has_type(s, object, mtg_kernel::card_def::CardType::Creature)
}

/// `actor`'s Thespian's Stage animated itself as a copy of `model` and shows
/// an Island now. Returns the Stage and the `model`.
fn hidden_animation(
    actor: PlayerId,
    model: &str,
    colors: &[ManaColor],
    generic: u8,
) -> (GameState, ObjectId, ObjectId) {
    let mut s = plains();
    s.active_player = actor;
    s.priority_player = actor;
    let model = put(&mut s, actor, model, Zone::Battlefield);
    let island = put(&mut s, actor, "Island", Zone::Battlefield);
    let stage = put(&mut s, actor, "Thespian's Stage", Zone::Battlefield);
    stage_copy(&mut s, actor, stage, model);
    pool(&mut s, actor, colors, generic);
    activate(&mut s, stage, 0);
    settled(&mut s);
    assert!(is_creature(&s, stage));
    stage_copy(&mut s, actor, stage, island);
    assert!(!is_creature(&s, stage));
    (s, stage, model)
}

/// `actor` casts Ultima, and its cleanup ends the turn.
fn ultima_ends_the_turn(s: &mut GameState, actor: PlayerId, stage: ObjectId) {
    let ultima = put(s, actor, "Ultima", Zone::Hand);
    pool(s, actor, &[W, W], 3);
    cast(s, ultima, &[]);
    settled(s);
    assert_eq!(zone(s, ultima), Zone::Exile);
    assert_eq!(zone(s, stage), Zone::Battlefield);
    assert_eq!(s.active_player, actor.opponent());
}

/// Saves the game, changes the duration in the last record of an animation,
/// and loads it.
fn reload_with_recorded_duration(s: &mut GameState, until_end_of_turn: bool) {
    let mut save = serde_json::to_value(&*s).unwrap();
    let record = save["engine"]["event_history"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .rev()
        .find_map(|event| {
            event
                .get_mut("CopyEntryProvenanceV1")?
                .get_mut("journal")?
                .get_mut("LandAnimated")
        })
        .expect("the animation was recorded");
    record["until_end_of_turn"] = until_end_of_turn.into();
    *s = serde_json::from_value(save).unwrap();
}

/// Ultima has its own cleanup, and a reload replays it. #1574.
#[test]
fn ultima_ends_a_temporary_animation_hidden_by_a_copy() {
    for actor in [P0, P1] {
        for reloaded in [false, true] {
            let (mut s, stage, pit) = hidden_animation(actor, "Creeping Tar Pit", &[U, B], 1);
            ultima_ends_the_turn(&mut s, actor, stage);
            if reloaded {
                s = serde_json::from_str(&serde_json::to_string(&s).unwrap()).unwrap();
            }

            // In the opponent's turn it is a Tar Pit again, but not animated.
            assert!(matches!(next(&mut s), Decision::CastSpellOrPass { .. }));
            assert_eq!(s.priority_player, actor.opponent());
            act(&mut s, Action::Pass);
            stage_copy(&mut s, actor, stage, pit);
            assert!(!is_creature(&s, stage));
        }
    }
}

/// Before #1574, Ultima's cleanup looked at the Island and kept the temporary
/// animation. The save holds that result, a reload replays the cleanup with
/// another one, and the game stops. If the animation was permanent, both
/// results are the same and the game goes on.
///
/// While its record says "permanent", an animation outlasts the cleanup as it
/// did then, so the save is the one of a game from before #1574.
#[test]
fn ultima_stops_an_older_save_whose_cleanup_kept_a_temporary_animation() {
    for actor in [P0, P1] {
        let (mut s, stage, _) = hidden_animation(actor, "Creeping Tar Pit", &[U, B], 1);
        reload_with_recorded_duration(&mut s, false);
        ultima_ends_the_turn(&mut s, actor, stage);
        assert!(s.objects.get(stage).v4.animation_timestamp.is_some());
        reload_with_recorded_duration(&mut s, true);
        // An answer is refused, and the error names no card.
        assert!(engine::step(&mut s.clone(), Action::Pass).is_err());
        assert_eq!(
            engine::advance_until_decision(&mut s),
            Decision::Halted {
                mechanic: engine::UnsupportedMechanic::InvalidEffectContinuation,
                source: ObjectId(0),
            }
        );

        let (mut s, stage, land) = hidden_animation(actor, "Soulstone Sanctuary", &[], 4);
        ultima_ends_the_turn(&mut s, actor, stage);
        s = serde_json::from_str(&serde_json::to_string(&s).unwrap()).unwrap();
        assert!(matches!(next(&mut s), Decision::CastSpellOrPass { .. }));
        assert_eq!(s.priority_player, actor.opponent());
        act(&mut s, Action::Pass);
        stage_copy(&mut s, actor, stage, land);
        assert!(is_creature(&s, stage));
    }
}

const ADVERSARY: &str = "Ob Nixilis, the Adversary";

#[test]
fn adversary_casualty_is_optional_and_uses_last_battlefield_power() {
    for (pay, counters) in [(false, 5), (true, 5), (true, 0)] {
        let mut s = plains();
        let creature = put(&mut s, P0, "Wall of Roots", Zone::Battlefield);
        s.objects.get_mut(creature).counters.plus1_plus1 = counters;
        let spell = put(&mut s, P0, ADVERSARY, Zone::Hand);
        pool(&mut s, P0, &[B, R], 1);
        cast(&mut s, spell, &[]);
        assert!(matches!(next(&mut s), Decision::ChooseEffectOption { .. }));
        act(&mut s, Action::ChooseEffectOption(u16::from(pay)));
        settled(&mut s);
        assert_eq!(mtg_kernel::planeswalker_v1::loyalty(&s, spell), Some(3));
        assert!(engine::effective_supertypes(&s, spell)
            .contains(&mtg_kernel::card_def::Supertype::Legendary));
        assert_eq!(
            zone(&s, creature),
            if pay {
                Zone::Graveyard
            } else {
                Zone::Battlefield
            }
        );
        let copies: Vec<_> = s.players[0]
            .battlefield
            .iter()
            .copied()
            .filter(|&id| s.objects.get(id).v4.is_token)
            .collect();
        if pay && counters > 0 {
            assert_eq!(copies.len(), 1);
            assert_eq!(mtg_kernel::planeswalker_v1::loyalty(&s, copies[0]), Some(5));
            assert!(engine::effective_supertypes(&s, copies[0]).is_empty());
            activate(&mut s, copies[0], 1);
            settled(&mut s);
            assert_eq!(mtg_kernel::planeswalker_v1::loyalty(&s, copies[0]), Some(3));
            assert_eq!(mtg_kernel::planeswalker_v1::loyalty(&s, spell), Some(3));
        } else {
            assert!(copies.is_empty());
        }
    }
}

#[test]
fn adversary_escape_records_power_when_each_order_pays_casualty() {
    use mtg_kernel::card_def::{OptionalAdditionalCostDef, Supertype};
    use mtg_kernel::engine::CostKind;
    use mtg_kernel::planeswalker_v1::loyalty;
    use mtg_kernel::state::{CastMethodV4, StackItemKind};

    // Wall's power is fixed. Nethergoyf loses three power if the three
    // different card types leave the graveyard before the sacrifice.
    for (name, counters, exile_first, expected) in [
        ("Wall of Roots", 5, false, 5),
        ("Wall of Roots", 5, true, 5),
        ("Nethergoyf", 2, false, 5),
        ("Nethergoyf", 2, true, 2),
    ] {
        let mut s = plains();
        put(&mut s, P0, "Underworld Breach", Zone::Battlefield);
        let spell = put(&mut s, P0, ADVERSARY, Zone::Graveyard);
        let fuel = ["Forest", "Thraben Inspector", "Lightning Bolt"]
            .map(|card| put(&mut s, P0, card, Zone::Graveyard));
        let creature = put(&mut s, P0, name, Zone::Battlefield);
        s.objects.get_mut(creature).counters.plus1_plus1 = counters;
        pool(&mut s, P0, &[B, R], 1);
        cast(&mut s, spell, &[]);
        // Accept casualty, then choose the order of the two cost groups.
        for option in [1, u16::from(exile_first)] {
            assert!(matches!(
                next(&mut s),
                Decision::ChooseEffectOption { source, option_count: 2, .. } if source == spell
            ));
            act(&mut s, Action::ChooseEffectOption(option));
        }
        let [a, b, c] = fuel;
        let picks = if exile_first {
            [a, b, c, creature]
        } else {
            [creature, a, b, c]
        };
        for pick in picks {
            let kind = if pick == creature {
                CostKind::SacrificePermanents
            } else {
                CostKind::ExileFromGraveyard
            };
            assert!(matches!(
                next(&mut s),
                Decision::ChooseCostTargets { source, cost_kind, candidates, .. }
                    if source == spell && cost_kind == kind && candidates.contains(&pick)
            ));
            act(&mut s, Action::ChooseCostTarget(pick));
        }
        cast_finished(&mut s);
        let original = s
            .stack
            .iter()
            .find(|item| item.kind == StackItemKind::Spell && item.source == spell && !item.is_copy)
            .unwrap();
        assert_eq!(original.v4.cast_method, Some(CastMethodV4::Escape));
        assert_eq!(
            original.v4.optional_additional_cost_paid,
            Some(OptionalAdditionalCostDef::Casualty(0))
        );
        // The optional receipt follows the three escape receipts in either order.
        assert_eq!(original.v4.paid_cost_refs.len(), 4);
        assert_eq!(original.v4.paid_cost_refs[3].object, creature);
        assert_eq!(zone(&s, creature), Zone::Graveyard);
        assert!(fuel.iter().all(|&card| zone(&s, card) == Zone::Exile));
        settled(&mut s);
        assert_eq!(zone(&s, spell), Zone::Battlefield);
        assert_eq!(loyalty(&s, spell), Some(3));
        assert!(engine::effective_supertypes(&s, spell).contains(&Supertype::Legendary));
        let copies: Vec<_> = s.players[0]
            .battlefield
            .iter()
            .copied()
            .filter(|&object| {
                s.objects.get(object).v4.is_token && s.objects.get(object).card_def == id(ADVERSARY)
            })
            .collect();
        assert_eq!(copies.len(), 1, "{name}, exile first = {exile_first}");
        assert_eq!(
            loyalty(&s, copies[0]),
            Some(expected),
            "{name}, exile first = {exile_first}"
        );
        assert!(!engine::effective_supertypes(&s, copies[0]).contains(&Supertype::Legendary));
    }
}

#[test]
fn adversary_plus_opponent_chooses_discard_and_gain_checks_your_devils() {
    for (has_card, discard, devil) in [
        (false, false, false),
        (true, false, true),
        (true, true, true),
    ] {
        let mut s = plains();
        let ob = enter(&mut s, P0, ADVERSARY);
        put(
            &mut s,
            if devil { P0 } else { P1 },
            "Devil Token",
            Zone::Battlefield,
        );
        let card = has_card.then(|| put(&mut s, P1, "Plains", Zone::Hand));
        activate(&mut s, ob, 0);
        if let Some(card) = card {
            assert!(matches!(
                settle(&mut s),
                Some(Decision::ChooseEffectTargets {
                    player: P1,
                    can_finish: true,
                    ..
                })
            ));
            if discard {
                choose_target(&mut s, Target::Object(card));
            } else {
                act(&mut s, Action::FinishEffectSelection);
            }
        }
        // The choice queues the answer. Its continuation commits the discard.
        settled(&mut s);
        if let Some(card) = card {
            assert_eq!(
                zone(&s, card),
                if discard { Zone::Graveyard } else { Zone::Hand }
            );
        }
        assert_eq!(s.players[0].life, if devil { 22 } else { 20 });
        assert_eq!(s.players[1].life, if discard { 20 } else { 18 });
    }
}

#[test]
fn adversary_devil_deals_one_to_any_target_on_death() {
    let mut s = plains();
    let ob = enter(&mut s, P0, ADVERSARY);
    activate(&mut s, ob, 1);
    settled(&mut s);
    let token = *s.players[0].battlefield.last().unwrap();
    assert_eq!(s.objects.get(token).card_def, id("Devil Token"));
    assert_eq!(engine::object_color_mask(&s, token), mana_color_mask(R));
    assert_eq!(engine::effective_power(&s, token), 1);
    event::propose_and_commit(&mut s, ProposedEvent::zone_change(token, Zone::Graveyard));
    assert!(settle(&mut s).is_some());
    choose_target(&mut s, Target::Player(P1));
    settled(&mut s);
    assert_eq!(s.players[1].life, 19);
}

#[test]
fn adversary_ultimate_targets_either_player_even_when_ob_dies() {
    for player in [P0, P1] {
        let mut s = plains();
        let ob = enter(&mut s, P0, ADVERSARY);
        mtg_kernel::planeswalker_v1::change_loyalty(&mut s, ob, 4);
        activate(&mut s, ob, 2);
        choose_target(&mut s, Target::Player(player));
        settled(&mut s);
        assert_eq!(zone(&s, ob), Zone::Graveyard);
        assert_eq!(s.players[player.index()].hand.len(), 7);
        assert_eq!(s.players[player.index()].life, 13);
    }
}

const MARCH: &str = "March of Otherworldly Light";

#[test]
fn march_announces_x_filters_mana_value_then_exiles_only_selected_white_cards() {
    let mut s = plains();
    let baloth = put(&mut s, P1, "Ravenous Baloth", Zone::Battlefield);
    let bridge = put(&mut s, P1, "Ensnaring Bridge", Zone::Battlefield);
    let enchantment = put(&mut s, P1, "Sylvan Library", Zone::Battlefield);
    let too_big = put(&mut s, P1, "Gurmag Angler", Zone::Battlefield);
    let plain = put(&mut s, P1, "Plains", Zone::Battlefield);
    let walker = enter(&mut s, P1, "Jace, the Mind Sculptor");
    let spell = put(&mut s, P0, MARCH, Zone::Hand);
    let white = put(&mut s, P0, "Swords to Plowshares", Zone::Hand);
    let split = put(&mut s, P0, "Wear // Tear", Zone::Hand);
    let blue = put(&mut s, P0, "Strix Serenade", Zone::Hand);
    let land = put(&mut s, P0, "Plains", Zone::Hand);
    pool(&mut s, P0, &[W], 0);
    assert!(castable(&mut s, spell));
    act(&mut s, Action::CastSpell(spell));
    let Decision::ChooseTargets { legal_targets, .. } = next(&mut s) else {
        panic!("March target")
    };
    for valid in [baloth, bridge, enchantment] {
        assert!(legal_targets.contains(&Target::Object(valid)));
    }
    for invalid in [too_big, plain, walker] {
        assert!(!legal_targets.contains(&Target::Object(invalid)));
    }
    choose_target(&mut s, Target::Object(baloth));
    for (index, chosen) in [split, white].into_iter().enumerate() {
        let Decision::ChooseEffectTargets {
            legal_targets,
            player,
            can_finish,
            min_targets,
            selected_count,
            ..
        } = next(&mut s)
        else {
            panic!("March hand cost")
        };
        assert_eq!(player, P0);
        assert_eq!(selected_count, index as u16);
        assert_eq!(min_targets, 2);
        assert!(!can_finish);
        assert_eq!(legal_targets.len(), 2 - index);
        assert!(legal_targets.contains(&Target::Object(chosen)));
        assert_eq!(zone(&s, split), Zone::Hand);
        act(&mut s, Action::ChooseEffectTarget(Target::Object(chosen)));
    }
    cast_finished(&mut s);
    assert_eq!(s.stack.last().unwrap().v4.x_value, 4);
    for card in [split, white] {
        assert_eq!(zone(&s, card), Zone::Exile);
    }
    for card in [blue, land] {
        assert_eq!(zone(&s, card), Zone::Hand);
    }
    assert_eq!(zone(&s, baloth), Zone::Battlefield);
    settled(&mut s);
    assert_eq!(zone(&s, baloth), Zone::Exile);
}

#[test]
fn march_can_decline_or_overpay_and_reduces_generic_taxes_but_never_white() {
    for (name, tax, pitch) in [
        ("Lotus Petal", false, 0),
        ("Sylvan Library", false, 0),
        ("Ensnaring Bridge", true, 2),
        ("Lotus Petal", false, 1),
    ] {
        let mut s = plains();
        let target = put(&mut s, P1, name, Zone::Battlefield);
        if tax {
            put(&mut s, P1, "Sphere of Resistance", Zone::Battlefield);
        }
        let spell = put(&mut s, P0, MARCH, Zone::Hand);
        let first = put(&mut s, P0, "Swords to Plowshares", Zone::Hand);
        let second = put(&mut s, P0, "Seal of Cleansing", Zone::Hand);
        assert!(!castable(&mut s, spell));
        let mv = engine::object_mana_value(&s, target);
        pool(&mut s, P0, &[W], if pitch == 0 { mv as u8 } else { 0 });
        cast(&mut s, spell, &[Target::Object(target)]);
        if matches!(next(&mut s), Decision::ChooseEffectOption { .. }) {
            act(&mut s, Action::ChooseEffectOption(0));
        }
        for card in [first, second].into_iter().take(pitch) {
            choose_target(&mut s, Target::Object(card));
        }
        if pitch < 2 {
            assert!(matches!(
                next(&mut s),
                Decision::ChooseEffectTargets {
                    can_finish: true,
                    ..
                }
            ));
            act(&mut s, Action::FinishEffectSelection);
        }
        cast_finished(&mut s);
        assert_eq!(s.stack.last().unwrap().v4.x_value, mv);
        assert_eq!(
            zone(&s, first),
            if pitch > 0 { Zone::Exile } else { Zone::Hand }
        );
        assert_eq!(
            zone(&s, second),
            if pitch > 1 { Zone::Exile } else { Zone::Hand }
        );
        settled(&mut s);
        assert_eq!(zone(&s, target), Zone::Exile);
    }
}

#[test]
fn march_paid_with_mana_cannot_follow_a_target_that_left_and_returned() {
    let mut s = plains();
    let target = put(&mut s, P1, "Ensnaring Bridge", Zone::Battlefield);
    let spell = put(&mut s, P0, MARCH, Zone::Hand);
    pool(&mut s, P0, &[W], 2);
    assert!(!castable(&mut s, spell));
    pool(&mut s, P0, &[], 1);
    cast(&mut s, spell, &[Target::Object(target)]);
    cast_finished(&mut s);
    exile(&mut s, target);
    event::propose_and_commit(
        &mut s,
        ProposedEvent::zone_change(target, Zone::Battlefield),
    );
    settled(&mut s);
    assert_eq!(zone(&s, target), Zone::Battlefield);
}
