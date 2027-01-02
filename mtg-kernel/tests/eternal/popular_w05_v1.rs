//! December challenge lands. Check entry and mana through actual plays and taps.
#![cfg(feature = "popular-202612-fixtures")]

use mtg_kernel::card_def::{card_id_by_name, CardCapability, CardType, Subtype, CARD_DEFS};
use mtg_kernel::engine::{self, Action, Decision};
use mtg_kernel::ids::{ObjectId, PlayerId};
use mtg_kernel::mana::ManaColor::{self, B, C, G, R, U, W};
use mtg_kernel::state::{GameObject, GameState, ObjectStateV4, Step, Target, Zone};

const P0: PlayerId = PlayerId::P0;
const P1: PlayerId = PlayerId::P1;

fn ready() -> GameState {
    let plains = card_id_by_name("Plains").unwrap();
    let mut state =
        GameState::new_from_libraries(&[plains; 30], &[plains; 30], |_| "Plains".into(), 0x5705);
    state.active_player = P0;
    state.priority_player = P0;
    state.step = Step::Main1;
    state
}

fn put(state: &mut GameState, player: PlayerId, name: &str, zone: Zone) -> ObjectId {
    let card_def = card_id_by_name(name).unwrap_or_else(|| panic!("{name}"));
    let obj = state.objects.push(GameObject {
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
        Zone::Battlefield => seat.battlefield.push(obj),
        Zone::Hand => seat.hand.push(obj),
        Zone::Library => seat.library.insert(0, obj),
        _ => panic!("helper zone"),
    }
    obj
}

fn priority(state: &mut GameState) -> Decision {
    let decision = engine::advance_until_decision(state);
    assert!(
        matches!(decision, Decision::CastSpellOrPass { .. }),
        "{decision:?}"
    );
    decision
}

fn play(state: &mut GameState, name: &str) -> ObjectId {
    let land = put(state, P0, name, Zone::Hand);
    let def = &CARD_DEFS[state.objects.get(land).card_def as usize];
    assert!(
        def.is_land && def.capability == CardCapability::Full,
        "{name}"
    );
    priority(state);
    engine::step(state, Action::PlayLand(land)).unwrap();
    assert_eq!(state.objects.get(land).zone, Zone::Battlefield);
    land
}

fn check_mana(state: &GameState, land: ObjectId, choices: &[ManaColor]) {
    for color in [W, U, B, R, G, C] {
        let mut probe = state.clone();
        priority(&mut probe);
        let action = if choices == [color] {
            Action::ActivateManaAbility(land)
        } else {
            Action::ActivateManaAbilityChoice(land, color)
        };
        let result = engine::step(&mut probe, action);
        assert_eq!(
            result.is_ok(),
            choices.contains(&color),
            "{} {color:?} {result:?}",
            state.objects.get(land).name
        );
        if result.is_ok() {
            assert!(probe.objects.get(land).tapped);
            let mut expected = state.players[0].mana_pool;
            expected[color.pool_index()] += 1;
            assert_eq!(probe.players[0].mana_pool, expected);
        }
    }
}

const ACADEMY: &str = "Ni'Var Science Academy";

fn academy_board(others: usize) -> GameState {
    let mut state = ready();
    for _ in 0..others {
        put(&mut state, P0, "Island", Zone::Battlefield);
    }
    put(&mut state, P1, "Plains", Zone::Battlefield);
    put(&mut state, P1, "Plains", Zone::Battlefield);
    state
}

#[test]
fn academy_counts_only_other_lands_you_control_and_skips_tapped_entries() {
    for others in 0..2 {
        let mut state = academy_board(others);
        let land = play(&mut state, ACADEMY);
        assert!(state.objects.get(land).tapped);
        priority(&mut state);
        assert!(state.stack.is_empty() && state.engine.pending_triggers.is_empty());
        assert!(engine::step(&mut state, Action::ActivateManaAbility(land)).is_err());
    }
}

#[test]
fn academy_without_creatures_requires_surveil_and_offers_both_outcomes() {
    for bin in [false, true] {
        let mut state = academy_board(2);
        let top = state.players[0].library[0];
        let land = play(&mut state, ACADEMY);
        assert!(!state.objects.get(land).tapped);
        assert!(matches!(
            engine::advance_until_decision(&mut state),
            Decision::ChooseTriggerMode { player: P0, source, mode_count: 2, legal_modes }
                if source == land && legal_modes == [1]
        ));
        assert!(engine::step(&mut state.clone(), Action::ChooseTriggerMode(0)).is_err());
        engine::step(&mut state, Action::ChooseTriggerMode(1)).unwrap();
        for _ in 0..2 {
            priority(&mut state);
            assert!(state.known_library_cards(P0, P0).is_empty());
            engine::step(&mut state, Action::Pass).unwrap();
        }
        assert!(matches!(
            engine::advance_until_decision(&mut state),
            Decision::ChooseEffectOption { player: P0, source, option_count: 2 } if source == land
        ));
        let seen = state.known_library_cards(P0, P0);
        assert_eq!(seen.len(), 1);
        assert_eq!(seen[0].object, top);
        assert!(state.known_library_cards(P1, P0).is_empty());
        engine::step(&mut state, Action::ChooseEffectOption(u16::from(bin))).unwrap();
        resolve(&mut state);
        assert_eq!(state.players[0].graveyard.contains(&top), bin);
        assert_eq!(state.players[0].library[0] == top, !bin);
        assert!(state.known_library_cards(P1, P0).is_empty());
        check_mana(&state, land, &[U]);
    }
}

#[test]
fn academy_targets_either_players_creature_before_priority_and_grants_flying_for_one_turn() {
    use mtg_kernel::card_def::Keywords;

    for controller in [P0, P1] {
        let mut state = academy_board(2);
        let creature = put(
            &mut state,
            controller,
            "Floodpits Drowner",
            Zone::Battlefield,
        );
        let land = play(&mut state, ACADEMY);
        assert!(matches!(
            engine::advance_until_decision(&mut state),
            Decision::ChooseTriggerMode { player: P0, source, legal_modes, .. }
                if source == land && legal_modes == [0, 1]
        ));
        engine::step(&mut state, Action::ChooseTriggerMode(0)).unwrap();
        assert!(matches!(
            engine::advance_until_decision(&mut state),
            Decision::ChooseTargets { player: P0, legal_targets, can_finish: false, .. }
                if legal_targets == [Target::Object(creature)]
        ));
        let target = |id| Action::ChooseTarget(Target::Object(id));
        assert!(engine::step(&mut state.clone(), target(land)).is_err());
        engine::step(&mut state, target(creature)).unwrap();
        priority(&mut state);
        assert_eq!(state.stack.last().map(|row| row.source), Some(land));
        let flying = |s: &GameState| engine::has_effective_keyword(s, creature, Keywords::FLYING);
        assert!(!flying(&state));
        // The land only needs to be untapped when it enters.
        engine::step(&mut state, Action::ActivateManaAbility(land)).unwrap();
        resolve(&mut state);
        assert!(flying(&state));
        advance_to(&mut state, P1, Step::Main1);
        assert!(!flying(&state));
    }
}

fn slowland(name: &str, colors: [ManaColor; 2]) {
    for others in 0..=3 {
        let mut state = ready();
        put(&mut state, P1, "Island", Zone::Battlefield);
        put(&mut state, P1, "Island", Zone::Battlefield);
        for _ in 0..others {
            put(&mut state, P0, "Forest", Zone::Battlefield);
        }
        let land = play(&mut state, name);
        assert_eq!(state.objects.get(land).tapped, others < 2);
        if others >= 2 {
            check_mana(&state, land, &colors);
        }
    }
}

#[test]
fn shattered_sanctum() {
    slowland("Shattered Sanctum", [W, B]);
}
#[test]
fn shipwreck_marsh() {
    slowland("Shipwreck Marsh", [U, B]);
}
#[test]
fn stormcarved_coast() {
    slowland("Stormcarved Coast", [U, R]);
}
#[test]
fn sundown_pass() {
    slowland("Sundown Pass", [R, W]);
}

#[test]
fn sunbillow_verge_red_requires_either_land_type() {
    for (other, enabled) in [
        ("Forest", false),
        ("Plains", true),
        ("Mountain", true),
        ("Elegant Parlor", true),
    ] {
        let mut state = ready();
        put(&mut state, P1, "Mountain", Zone::Battlefield);
        put(&mut state, P0, other, Zone::Battlefield);
        let land = play(&mut state, "Sunbillow Verge");
        assert!(!state.objects.get(land).tapped);
        check_mana(&state, land, if enabled { &[W, R] } else { &[W] });
    }
}

fn pay(state: &mut GameState, player: PlayerId, colors: &[ManaColor]) {
    for color in colors {
        state.players[player.index()].mana_pool[color.pool_index()] += 1;
    }
}

fn activate(state: &mut GameState, land: ObjectId) {
    assert!(
        matches!(priority(state), Decision::CastSpellOrPass { activatable_abilities, .. } if activatable_abilities.contains(&(land,0)))
    );
    engine::step(state, Action::ActivateAbility(land, 0)).unwrap();
    // The driver pays the costs on the next advance. Stop before resolution.
    priority(state);
    assert_eq!(state.stack.last().map(|row| row.source), Some(land));
}

fn resolve(state: &mut GameState) {
    for _ in 0..40 {
        priority(state);
        if state.stack.is_empty() && state.engine.pending_triggers.is_empty() {
            return;
        }
        engine::step(state, Action::Pass).unwrap();
    }
    panic!("stack did not resolve");
}

fn advance_to(state: &mut GameState, player: PlayerId, step: Step) {
    for _ in 0..200 {
        let decision = engine::advance_until_decision(state);
        if state.active_player == player && state.step == step {
            return;
        }
        let action = match decision {
            Decision::CastSpellOrPass { .. } => Action::Pass,
            Decision::DeclareAttackers { .. } => Action::DeclareAttackers(vec![]),
            Decision::DeclareBlockers { .. } => Action::DeclareBlockers(vec![]),
            other => panic!("unexpected {other:?}"),
        };
        engine::step(state, action).unwrap();
    }
    panic!("did not reach {player:?} {step:?}");
}

fn check_entry(name: &str, enablers: &[&str], unrelated: &str, color: ManaColor) {
    for enabling in std::iter::once(None).chain(enablers.iter().copied().map(Some)) {
        let mut state = ready();
        put(&mut state, P1, enablers[0], Zone::Battlefield);
        put(
            &mut state,
            P0,
            enabling.unwrap_or(unrelated),
            Zone::Battlefield,
        );
        let land = play(&mut state, name);
        assert_eq!(
            state.objects.get(land).tapped,
            enabling.is_none(),
            "{name} {enabling:?}"
        );
        if enabling.is_some() {
            check_mana(&state, land, &[color]);
        }
    }
}

#[test]
fn cori_mountain_monastery_allows_play_through_next_turn_only() {
    let name = "Cori Mountain Monastery";
    check_entry(name, &["Plains", "Island", "Elegant Parlor"], "Mountain", R);
    let mut state = ready();
    let land = put(&mut state, P0, name, Zone::Battlefield);
    let top = state.players[0].library[0];
    pay(&mut state, P0, &[C, C, C, R]);
    activate(&mut state, land);
    assert!(state.objects.get(land).tapped);
    resolve(&mut state);
    assert_eq!(state.exile, vec![top]);
    let mut now = state.clone();
    engine::step(&mut now, Action::PlayLand(top)).unwrap();
    assert_eq!(now.objects.get(top).zone, Zone::Battlefield);
    advance_to(&mut state, P1, Step::Main1);
    advance_to(&mut state, P0, Step::Main1);
    let mut next = state.clone();
    engine::step(&mut next, Action::PlayLand(top)).unwrap();
    assert_eq!(next.objects.get(top).zone, Zone::Battlefield);
    advance_to(&mut state, P1, Step::Main1);
    advance_to(&mut state, P0, Step::Main1);
    assert!(engine::step(&mut state, Action::PlayLand(top)).is_err());
    assert_eq!(state.objects.get(top).zone, Zone::Exile);
}

#[test]
fn cori_mountain_monastery_exiled_spell_still_costs_mana() {
    let mut state = ready();
    let land = put(&mut state, P0, "Cori Mountain Monastery", Zone::Battlefield);
    let ritual = put(&mut state, P0, "Dark Ritual", Zone::Library);
    pay(&mut state, P0, &[C, C, C, R]);
    activate(&mut state, land);
    resolve(&mut state);
    assert_eq!(state.exile, vec![ritual]);
    assert!(
        matches!(priority(&mut state), Decision::CastSpellOrPass { castable_spells, .. } if !castable_spells.contains(&ritual))
    );
    pay(&mut state, P0, &[B]);
    assert!(
        matches!(priority(&mut state), Decision::CastSpellOrPass { castable_spells, .. } if castable_spells.contains(&ritual))
    );
    engine::step(&mut state, Action::CastSpell(ritual)).unwrap();
    resolve(&mut state);
    assert_eq!(state.objects.get(ritual).zone, Zone::Graveyard);
    assert_eq!(state.players[0].mana_pool[B.pool_index()], 3);
}

fn counter_elves(state: &mut GameState) -> Zone {
    let elves = put(state, P0, "Llanowar Elves", Zone::Hand);
    let counter = put(state, P1, "Counterspell", Zone::Hand);
    pay(state, P0, &[G]);
    pay(state, P1, &[U, U]);
    priority(state);
    engine::step(state, Action::CastSpell(elves)).unwrap();
    priority(state);
    engine::step(state, Action::Pass).unwrap();
    priority(state);
    engine::step(state, Action::CastSpell(counter)).unwrap();
    assert!(matches!(
        engine::advance_until_decision(state),
        Decision::ChooseTargets { .. }
    ));
    engine::step(state, Action::ChooseTarget(Target::Object(elves))).unwrap();
    resolve(state);
    assert_eq!(state.objects.get(counter).zone, Zone::Graveyard);
    state.objects.get(elves).zone
}

#[test]
fn mistrise_village_only_the_next_cast_this_turn() {
    let name = "Mistrise Village";
    check_entry(name, &["Mountain", "Forest", "Elegant Parlor"], "Island", U);
    let mut state = ready();
    for _ in 0..2 {
        let land = put(&mut state, P0, name, Zone::Battlefield);
        pay(&mut state, P0, &[U]);
        activate(&mut state, land);
        assert!(state.objects.get(land).tapped);
        resolve(&mut state);
    }
    let mut expired = state.clone();
    advance_to(&mut expired, P1, Step::Main1);
    advance_to(&mut expired, P0, Step::Main1);
    assert_eq!(counter_elves(&mut expired), Zone::Graveyard);
    assert_eq!(counter_elves(&mut state), Zone::Battlefield);
    assert_eq!(counter_elves(&mut state), Zone::Graveyard);
}

const HALL: &str = "Great Hall of the Biblioplex";

#[test]
fn great_hall_colored_mana_costs_life_and_only_pays_for_instants_and_sorceries() {
    for color in [C, W, U, B, R, G] {
        let mut state = ready();
        let hall = play(&mut state, HALL);
        priority(&mut state);
        engine::step(&mut state, Action::ActivateManaAbilityChoice(hall, color)).unwrap();
        assert!(state.objects.get(hall).tapped);
        let seat = &state.players[0];
        if color == C {
            assert_eq!(seat.life, 20);
            assert_eq!(seat.mana_pool[C.pool_index()], 1);
            assert!(seat.restricted_mana_pool.0.is_empty());
        } else {
            assert_eq!(seat.life, 19);
            assert_eq!(seat.mana_pool, [0; 6]);
            assert_eq!(seat.restricted_mana_pool.0.len(), 1);
            assert_eq!(seat.restricted_mana_pool.0[0].color, color);
        }
    }
    let mut state = ready();
    let hall = play(&mut state, HALL);
    let ritual = put(&mut state, P0, "Dark Ritual", Zone::Hand);
    let duress = put(&mut state, P0, "Duress", Zone::Hand);
    priority(&mut state);
    engine::step(&mut state, Action::ActivateManaAbilityChoice(hall, B)).unwrap();
    assert!(
        matches!(priority(&mut state),Decision::CastSpellOrPass {castable_spells,..} if castable_spells.contains(&duress) && castable_spells.contains(&ritual))
    );
    engine::step(&mut state, Action::CastSpell(ritual)).unwrap();
    resolve(&mut state);
    assert!(state.players[0].restricted_mana_pool.0.is_empty());
    assert_eq!(state.players[0].mana_pool[B.pool_index()], 3);

    let mut state = ready();
    let hall = play(&mut state, HALL);
    let target = put(&mut state, P0, "Llanowar Elves", Zone::Battlefield);
    let elves = put(&mut state, P0, "Llanowar Elves", Zone::Hand);
    let aura = put(&mut state, P0, "Rancor", Zone::Hand);
    // Leave a legal target for the Aura but no alternate mana.
    state.objects.get_mut(target).tapped = true;
    priority(&mut state);
    engine::step(&mut state, Action::ActivateManaAbilityChoice(hall, G)).unwrap();
    assert!(
        matches!(priority(&mut state),Decision::CastSpellOrPass {castable_spells,..} if !castable_spells.contains(&elves) && !castable_spells.contains(&aura))
    );
    // The colored unit cannot even pay a generic part of an activation.
    pay(&mut state, P0, &[C; 4]);
    assert!(
        matches!(priority(&mut state), Decision::CastSpellOrPass { activatable_abilities, .. } if !activatable_abilities.contains(&(hall, 0)))
    );
    pay(&mut state, P0, &[C]);
    activate(&mut state, hall);
    resolve(&mut state);
    assert_eq!(state.players[0].restricted_mana_pool.0.len(), 1);
}

#[test]
fn great_hall_gains_one_wizard_trigger_and_stays_animated() {
    let mut state = ready();
    let land = put(&mut state, P0, HALL, Zone::Battlefield);
    let ritual = put(&mut state, P0, "Dark Ritual", Zone::Hand);
    pay(&mut state, P0, &[B]);
    priority(&mut state);
    engine::step(&mut state, Action::CastSpell(ritual)).unwrap();
    priority(&mut state);
    assert_eq!(state.stack.len(), 1);
    resolve(&mut state);
    pay(&mut state, P0, &[C; 10]);
    activate(&mut state, land);
    resolve(&mut state);
    assert!(engine::object_has_type(&state, land, CardType::Creature));
    assert!(engine::object_has_type(&state, land, CardType::Land));
    assert!(engine::has_effective_subtype(&state, land, Subtype::Wizard));
    assert_eq!(engine::effective_power(&state, land), 2);
    assert_eq!(engine::effective_toughness(&state, land), 4);
    let timestamp = state.objects.get(land).v4.animation_timestamp.unwrap();
    activate(&mut state, land);
    resolve(&mut state);
    assert_eq!(
        state.objects.get(land).v4.animation_timestamp,
        Some(timestamp)
    );
    let ritual = put(&mut state, P0, "Dark Ritual", Zone::Hand);
    pay(&mut state, P0, &[B]);
    priority(&mut state);
    engine::step(&mut state, Action::CastSpell(ritual)).unwrap();
    resolve(&mut state);
    assert_eq!(engine::effective_power(&state, land), 3);
    assert_eq!(engine::effective_toughness(&state, land), 4);
    advance_to(&mut state, P1, Step::Main1);
    assert!(engine::object_has_type(&state, land, CardType::Creature));
    assert_eq!(engine::effective_power(&state, land), 2);
}

#[test]
fn castle_locthwain_counts_the_drawn_card_and_requires_a_swamp() {
    let name = "Castle Locthwain";
    check_entry(name, &["Swamp", "Underground Mortuary"], "Island", B);
    for before in [0, 3] {
        let mut state = ready();
        let land = put(&mut state, P0, name, Zone::Battlefield);
        for _ in 0..before {
            put(&mut state, P0, "Plains", Zone::Hand);
        }
        let top = state.players[0].library[0];
        pay(&mut state, P0, &[C, B, B]);
        activate(&mut state, land);
        assert!(state.objects.get(land).tapped);
        resolve(&mut state);
        assert!(state.players[0].hand.contains(&top));
        assert_eq!(state.players[0].hand.len(), before + 1);
        assert_eq!(state.players[0].life, 20 - (before as i32 + 1));
        assert_eq!(state.players[1].life, 20);
    }
}

#[test]
fn mutavault_is_a_colorless_land_creature_of_every_type_for_the_turn() {
    use mtg_kernel::creature_types_v60::{matches_effective_creature, CreatureTypeV60};
    let mut state = ready();
    let land = put(&mut state, P0, "Mutavault", Zone::Battlefield);
    check_mana(&state, land, &[C]);
    assert!(!engine::object_has_type(&state, land, CardType::Creature));
    pay(&mut state, P0, &[C]);
    activate(&mut state, land);
    resolve(&mut state);
    assert!(engine::object_has_type(&state, land, CardType::Land));
    assert!(engine::object_has_type(&state, land, CardType::Creature));
    assert!(!engine::object_has_type(&state, land, CardType::Artifact));
    assert_eq!(engine::object_color_mask(&state, land), 0);
    assert_eq!(engine::effective_power(&state, land), 2);
    assert_eq!(engine::effective_toughness(&state, land), 2);
    for subtype in [
        Subtype::Goblin,
        Subtype::Wizard,
        Subtype::Bear,
        Subtype::Minotaur,
        Subtype::Juggernaut,
    ] {
        assert!(engine::has_effective_subtype(&state, land, subtype));
    }
    assert!(!engine::has_effective_subtype(&state, land, Subtype::Swamp));
    assert_eq!(
        matches_effective_creature(&state, land, CreatureTypeV60::TimeLord),
        Ok(true)
    );
    check_mana(&state, land, &[C]);
    advance_to(&mut state, P1, Step::Main1);
    assert!(!engine::object_has_type(&state, land, CardType::Creature));
    assert!(!engine::has_effective_subtype(
        &state,
        land,
        Subtype::Goblin
    ));
    assert_eq!(
        matches_effective_creature(&state, land, CreatureTypeV60::TimeLord),
        Ok(false)
    );
}

#[test]
fn darkbore_pathway_chooses_one_face_before_entry_and_reverts_off_battlefield() {
    use mtg_kernel::card_def::card_id_by_visible_name;
    use mtg_kernel::event::{self, ProposedEvent};
    let front = "Darkbore Pathway";
    let back = "Slitherbore Pathway";
    let def = card_id_by_name(front).unwrap();
    assert_eq!(card_id_by_visible_name(back), Some((def, 1)));
    for (face, name, color) in [(0, front, B), (1, back, G)] {
        let mut state = ready();
        let card = put(&mut state, P0, front, Zone::Hand);
        priority(&mut state);
        engine::step(&mut state, Action::PlayLand(card)).unwrap();
        assert!(
            matches!(engine::advance_until_decision(&mut state), Decision::ChooseEffectOption { player: P0, source, option_count: 2 } if source == card)
        );
        assert_eq!(state.objects.get(card).zone, Zone::Hand);
        assert_eq!(state.players[0].lands_played_this_turn, 0);
        let mut illegal = state.clone();
        assert!(engine::step(&mut illegal, Action::ChooseEffectOption(2)).is_err());
        engine::step(&mut state, Action::ChooseEffectOption(face)).unwrap();
        assert_eq!(state.players[0].lands_played_this_turn, 1);
        assert_eq!(state.objects.get(card).v4.face_index, face as u8);
        assert_eq!(engine::effective_name(&state, card), name);
        assert!(!state.objects.get(card).tapped);
        check_mana(&state, card, &[color]);
        let elves = put(&mut state, P0, "Llanowar Elves", Zone::Hand);
        let ritual = put(&mut state, P0, "Dark Ritual", Zone::Hand);
        let Decision::CastSpellOrPass {
            castable_spells, ..
        } = priority(&mut state)
        else {
            unreachable!()
        };
        assert_eq!(castable_spells.contains(&elves), color == G);
        assert_eq!(castable_spells.contains(&ritual), color == B);
        let mut cast = state.clone();
        engine::step(
            &mut cast,
            Action::CastSpell(if color == G { elves } else { ritual }),
        )
        .unwrap();
        resolve(&mut cast);
        assert!(cast.objects.get(card).tapped);
        event::propose_and_commit(&mut state, ProposedEvent::zone_change(card, Zone::Hand));
        assert_eq!(engine::effective_name(&state, card), front);
        assert_eq!(state.objects.get(card).v4.face_index, 0);
        // A direct put onto the battlefield gives no face choice.
        event::propose_and_commit(
            &mut state,
            ProposedEvent::zone_change(card, Zone::Battlefield),
        );
        assert_eq!(engine::effective_name(&state, card), front);
        check_mana(&state, card, &[B]);
    }
}

#[test]
fn restless_anchorage_is_a_flying_bird_and_makes_a_map_only_when_it_attacks() {
    use mtg_kernel::card_def::{mana_colors_mask, Keywords};
    let mut state = ready();
    let land = play(&mut state, "Restless Anchorage");
    assert!(state.objects.get(land).tapped);
    advance_to(&mut state, P1, Step::Main1);
    advance_to(&mut state, P0, Step::Main1);
    check_mana(&state, land, &[W, U]);
    pay(&mut state, P0, &[C, W, U]);
    activate(&mut state, land);
    resolve(&mut state);
    assert!(engine::object_has_type(&state, land, CardType::Creature));
    assert!(engine::object_has_type(&state, land, CardType::Land));
    assert!(engine::has_effective_subtype(&state, land, Subtype::Bird));
    assert!(engine::has_effective_keyword(
        &state,
        land,
        Keywords::FLYING
    ));
    assert_eq!(
        engine::object_color_mask(&state, land),
        mana_colors_mask(&[W, U])
    );
    assert_eq!(engine::effective_power(&state, land), 2);
    assert_eq!(engine::effective_toughness(&state, land), 3);
    let other = put(&mut state, P0, "Llanowar Elves", Zone::Battlefield);
    let maps = |s: &GameState| {
        s.players[0]
            .battlefield
            .iter()
            .filter(|&&id| {
                let obj = s.objects.get(id);
                obj.v4.is_token && obj.name == "Map Token"
            })
            .count()
    };
    advance_to(&mut state, P0, Step::DeclareAttackers);
    let mut skipped = state.clone();
    engine::step(&mut skipped, Action::DeclareAttackers(vec![other])).unwrap();
    advance_to(&mut skipped, P0, Step::Main2);
    assert_eq!(maps(&skipped), 0);
    engine::step(&mut state, Action::DeclareAttackers(vec![land, other])).unwrap();
    advance_to(&mut state, P0, Step::Main2);
    assert_eq!(maps(&state), 1);
    assert_eq!(state.players[1].life, 17);
    advance_to(&mut state, P1, Step::Main1);
    assert!(!engine::object_has_type(&state, land, CardType::Creature));
    assert!(!engine::has_effective_keyword(
        &state,
        land,
        Keywords::FLYING
    ));
    assert_eq!(maps(&state), 1);
}

#[test]
fn hidden_lair_checks_entry_this_turn_or_a_controlled_basic_land() {
    let mut state = ready();
    put(&mut state, P1, "Island", Zone::Battlefield);
    put(&mut state, P0, "Underground Mortuary", Zone::Battlefield);
    let land = play(&mut state, "Hidden Lair");
    assert!(!state.objects.get(land).tapped);
    check_mana(&state, land, &[C, U, B]);
    // The next player's turn is already a different turn. The opponent's
    // basic and the controller's nonbasic Swamp must both fail the test.
    advance_to(&mut state, P1, Step::Main1);
    engine::step(&mut state, Action::Pass).unwrap();
    assert!(matches!(
        priority(&mut state),
        Decision::CastSpellOrPass { player: P0, .. }
    ));
    check_mana(&state, land, &[C]);
    let basic = put(&mut state, P0, "Forest", Zone::Battlefield);
    check_mana(&state, land, &[C, U, B]);
    mtg_kernel::event::propose_and_commit(
        &mut state,
        mtg_kernel::event::ProposedEvent::zone_change(basic, Zone::Hand),
    );
    check_mana(&state, land, &[C]);
}
