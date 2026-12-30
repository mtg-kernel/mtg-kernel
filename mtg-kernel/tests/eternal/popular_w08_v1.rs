//! Native gameplay tests for the December 2026 extension, W08.
#![cfg(feature = "popular-202612-fixtures")]

use mtg_kernel::card_def::{card_id_by_name, Keywords, Subtype, CARD_DEFS};
use mtg_kernel::engine::{self, Action, Decision};
use mtg_kernel::ids::{ObjectId, PlayerId};
use mtg_kernel::mana::ManaColor;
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
        0x4355_4245_0000 + 0x3862,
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

fn token(state: &mut GameState, player: PlayerId, name: &str) -> ObjectId {
    let object = put(state, player, name, Zone::Battlefield);
    state.objects.get_mut(object).v4.is_token = true;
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

fn has_subtype(state: &GameState, object: ObjectId, subtype: Subtype) -> bool {
    engine::effective_subtype_ids(state, object).contains(&subtype.stable_id())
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

fn copy_option(state: &mut GameState, object: ObjectId, count: u16, option: u16) {
    let decision = settle(state).expect("as-enters copy");
    assert!(
        matches!(decision, Decision::ChooseEffectOption { source, option_count, .. }
        if source == object && option_count == count),
        "{decision:?}"
    );
    act(state, Action::ChooseEffectOption(option));
    settled(state);
}

#[test]
fn mockingbird_one_mana_filters_and_copiable_exceptions_survive_another_copy() {
    let mut state = plains();
    put(&mut state, P0, "Baleful Strix", Zone::Battlefield);
    put(&mut state, P1, "Llanowar Elves", Zone::Battlefield);
    let bird = put(&mut state, P0, "Mockingbird", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::U], 0);
    act(&mut state, Action::CastSpell(bird));

    let mut decline = state.clone();
    copy_option(&mut decline, bird, 2, 0);
    assert_eq!(engine::effective_name(&decline, bird), "Mockingbird");
    assert!(has_subtype(&decline, bird, Subtype::Bard));
    assert!(keyword(&decline, bird, Keywords::FLYING));
    assert_eq!(power_toughness(&decline, bird), (1, 1));

    copy_option(&mut state, bird, 2, 1);
    let image = put(&mut state, P0, "Phantasmal Image", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::U], 1);
    act(&mut state, Action::CastSpell(image));
    // P0's Strix, then the Bird, then P1's Elves.
    copy_option(&mut state, image, 4, 2);
    for object in [bird, image] {
        assert_eq!(engine::effective_name(&state, object), "Llanowar Elves");
        assert!(has_subtype(&state, object, Subtype::Elf));
        assert!(has_subtype(&state, object, Subtype::Bird));
        assert!(!has_subtype(&state, object, Subtype::Bard));
        assert!(keyword(&state, object, Keywords::FLYING));
    }
    assert!(has_subtype(&state, image, Subtype::Illusion));
}

#[test]
fn mockingbird_counts_x_or_a_tax_and_triggers_the_copied_etb() {
    for tax in [false, true] {
        let mut state = plains();
        if tax {
            put(&mut state, P1, "Sphere of Resistance", Zone::Battlefield);
        }
        put(&mut state, P1, "Baleful Strix", Zone::Battlefield);
        let bird = put(&mut state, P0, "Mockingbird", Zone::Hand);
        pool(&mut state, P0, &[ManaColor::U], 1);
        act(&mut state, Action::CastSpell(bird));
        if !tax {
            assert!(matches!(
                next(&mut state),
                Decision::ChooseEffectOption {
                    option_count: 2,
                    ..
                }
            ));
            act(&mut state, Action::ChooseEffectOption(1));
        }
        copy_option(&mut state, bird, 2, 1);
        assert_eq!(engine::effective_name(&state, bird), "Baleful Strix");
        assert!(keyword(&state, bird, Keywords::DEATHTOUCH));
        assert_eq!(state.players[0].hand.len(), 1);
    }
}

#[test]
fn mockingbird_reanimated_can_copy_only_a_zero_mana_creature() {
    let mut state = plains();
    put(&mut state, P0, "Llanowar Elves", Zone::Battlefield);
    let robot = token(&mut state, P1, "Robot Token");
    let bird = put(&mut state, P0, "Mockingbird", Zone::Graveyard);
    let spell = put(&mut state, P0, "Reanimate", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::B], 0);
    act(&mut state, Action::CastSpell(spell));
    choose_target(&mut state, Target::Object(bird));
    match settle(&mut state).expect("noncast copy") {
        Decision::ChooseEffectOption {
            option_count: 2, ..
        } => act(&mut state, Action::ChooseEffectOption(1)),
        Decision::ChooseEffectTargets { legal_targets, .. } => {
            assert_eq!(legal_targets, vec![Target::Object(robot)]);
            act(
                &mut state,
                Action::ChooseEffectTarget(Target::Object(robot)),
            );
        }
        other => panic!("{other:?}"),
    }
    settled(&mut state);
    assert_eq!(zone(&state, bird), Zone::Battlefield);
    assert_eq!(power_toughness(&state, bird), (2, 2));
    assert!(has_subtype(&state, bird, Subtype::Robot));
    assert!(has_subtype(&state, bird, Subtype::Bird));
    assert!(keyword(&state, bird, Keywords::FLYING));
    assert!(!state.objects.get(bird).v4.is_token);
}

/// Exhume returns Mockingbird beside a Phyrexian Metamorph that becomes Mox Diamond and discards a
/// land (#1636). Mockingbird asks what it copies after both cards entered. If Garruk looks at its
/// power, it asks before that, when the land is already discarded. A game saved at either question
/// goes on.
#[test]
fn mockingbird_asks_beside_a_metamorph_that_discarded_for_mox_diamond() {
    for (caster, owner) in [(P0, P0), (P0, P1), (P1, P0), (P1, P1)] {
        for (garruk, option) in [(false, 1), (true, 0), (true, 1)] {
            let other = owner.opponent();
            let mut state = plains();
            state.active_player = caster;
            state.priority_player = caster;
            if garruk {
                let walker = put(&mut state, caster, "Garruk, Curse Breaker", Zone::Hand);
                pool(&mut state, caster, &[ManaColor::G; 2], 3);
                act(&mut state, Action::CastSpell(walker));
                settled(&mut state);
            }
            let mox = put(&mut state, other, "Mox Diamond", Zone::Battlefield);
            token(&mut state, other, "Robot Token");
            let metamorph = put(&mut state, owner, "Phyrexian Metamorph", Zone::Graveyard);
            let bird = put(&mut state, other, "Mockingbird", Zone::Graveyard);
            let land = put(&mut state, owner, "Forest", Zone::Hand);
            let spell = put(&mut state, caster, "Exhume", Zone::Hand);
            pool(&mut state, caster, &[ManaColor::B], 1);
            act(&mut state, Action::CastSpell(spell));
            assert!(settle(&mut state).is_some());
            choose_target(&mut state, Target::Object(mox));
            let discard = settle(&mut state);
            assert!(
                matches!(discard, Some(Decision::ChooseEffectOption { player, .. })
                    if player == owner),
                "{discard:?}"
            );
            act(&mut state, Action::ChooseEffectOption(1));

            let case = format!("{caster:?} casts, Metamorph of {owner:?}, Garruk: {garruk}");
            let copy = settle(&mut state);
            assert!(
                matches!(copy, Some(Decision::ChooseEffectOption {
                    player,
                    source,
                    option_count: 2,
                    ..
                }) if (player, source) == (other, bird)),
                "{case}: {copy:?}"
            );
            let from = if garruk {
                Zone::Graveyard
            } else {
                Zone::Battlefield
            };
            assert_eq!(
                [metamorph, bird, land].map(|card| zone(&state, card)),
                [from, from, Zone::Graveyard],
                "{case}"
            );
            let saved = serde_json::to_vec(&state).unwrap();
            let mut loaded: GameState = serde_json::from_slice(&saved).unwrap();
            for state in [&mut loaded, &mut state] {
                act(state, Action::ChooseEffectOption(option));
                settled(state);
                act(state, Action::Pass);
            }
            assert_eq!(loaded.state_hash(), state.state_hash(), "{case}");
            assert_eq!(zone(&state, metamorph), Zone::Battlefield, "{case}");
            assert_eq!(engine::effective_name(&state, metamorph), "Mox Diamond");
            assert_eq!(zone(&state, bird), Zone::Battlefield, "{case}");
            assert_eq!(has_subtype(&state, bird, Subtype::Robot), option == 1);
        }
    }
}

#[test]
fn salt_vampire_private_look_optional_exile_then_opponent_draws() {
    for exile in [true, false] {
        let mut state = plains();
        let land = put(&mut state, P1, "Mountain", Zone::Hand);
        let bolt = put(&mut state, P1, "Lightning Bolt", Zone::Hand);
        let vampire = put(&mut state, P0, "Salt Vampire", Zone::Hand);
        pool(&mut state, P0, &[ManaColor::B], 1);
        act(&mut state, Action::CastSpell(vampire));
        assert!(
            matches!(settle(&mut state), Some(Decision::ChooseTargets { legal_targets, .. })
            if legal_targets == vec![Target::Player(P1)])
        );
        choose_target(&mut state, Target::Player(P1));
        assert!(
            matches!(settle(&mut state), Some(Decision::ChooseEffectTargets {
            player: P0, legal_targets, can_finish: true, max_targets: 1, ..
        }) if legal_targets == vec![Target::Object(bolt)])
        );
        assert!(keyword(&state, vampire, Keywords::LIFELINK));
        assert_eq!(state.known_hand_cards(P0, P1).len(), 2);
        act(
            &mut state,
            if exile {
                Action::ChooseEffectTarget(Target::Object(bolt))
            } else {
                Action::FinishEffectSelection
            },
        );
        settled(&mut state);
        assert_eq!(
            zone(&state, bolt),
            if exile { Zone::Exile } else { Zone::Hand }
        );
        assert_eq!(zone(&state, land), Zone::Hand);
        assert_eq!(state.players[1].hand.len(), 2);
        assert_eq!(state.players[1].library.len(), if exile { 19 } else { 20 });
        assert_eq!(
            state.known_hand_cards(P0, P1).len(),
            if exile { 1 } else { 2 }
        );
        assert!(state.players[0].hand.is_empty());
    }
}

#[test]
fn salt_vampire_looks_even_when_the_only_card_is_a_land() {
    let mut state = plains();
    put(&mut state, P1, "Plains", Zone::Hand);
    let vampire = put(&mut state, P0, "Salt Vampire", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::B], 1);
    act(&mut state, Action::CastSpell(vampire));
    assert!(matches!(
        settle(&mut state),
        Some(Decision::ChooseTargets { .. })
    ));
    choose_target(&mut state, Target::Player(P1));
    settled(&mut state);
    assert_eq!(state.known_hand_cards(P0, P1).len(), 1);
    assert_eq!(state.players[1].library.len(), 20);
}

fn tokens(state: &GameState, player: PlayerId, name: &str) -> Vec<ObjectId> {
    state.players[player.index()]
        .battlefield
        .iter()
        .copied()
        .filter(|&obj| {
            let live = state.objects.get(obj);
            live.v4.is_token && live.card_def == id(name)
        })
        .collect()
}

fn cast_starcage(state: &mut GameState) -> ObjectId {
    let cage = put(state, P0, "Pinnacle Starcage", Zone::Hand);
    pool(state, P0, &[ManaColor::W, ManaColor::W], 1);
    act(state, Action::CastSpell(cage));
    settled(state);
    cage
}

#[test]
fn starcage_includes_artifact_lands_returns_or_recycles_only_linked_cards() {
    let mut state = plains();
    let land = put(&mut state, P0, "Seat of the Synod", Zone::Battlefield);
    let elf = put(&mut state, P1, "Llanowar Elves", Zone::Battlefield);
    let other = put(&mut state, P0, "Plains", Zone::Exile);
    let big = put(&mut state, P1, "Mulldrifter", Zone::Battlefield);
    let enchantment = put(&mut state, P1, "Exploration", Zone::Battlefield);
    token(&mut state, P1, "Robot Token");
    let cage = cast_starcage(&mut state);
    assert_eq!(zone(&state, land), Zone::Exile);
    assert_eq!(zone(&state, elf), Zone::Exile);
    assert_eq!(zone(&state, enchantment), Zone::Battlefield);
    assert_eq!(zone(&state, big), Zone::Battlefield);
    assert!(tokens(&state, P1, "Robot Token").is_empty());
    pool(&mut state, P0, &[ManaColor::W, ManaColor::W], 6);
    act(&mut state, Action::ActivateAbility(cage, 0));
    let mut interrupted = state.clone();
    let spell = put(&mut interrupted, P0, "Disenchant", Zone::Hand);
    pool(&mut interrupted, P0, &[ManaColor::W], 1);
    act(&mut interrupted, Action::CastSpell(spell));
    choose_target(&mut interrupted, Target::Object(cage));
    settled(&mut interrupted);
    assert!(interrupted.players[0].battlefield.contains(&land));
    assert!(interrupted.players[1].battlefield.contains(&elf));
    assert!(tokens(&interrupted, P0, "Robot Token").is_empty());

    settled(&mut state);
    for card in [land, elf, cage] {
        assert_eq!(zone(&state, card), Zone::Graveyard);
    }
    assert_eq!(zone(&state, other), Zone::Exile);
    assert_eq!(tokens(&state, P0, "Robot Token").len(), 2);
}

#[test]
fn starcage_returns_after_every_simultaneous_departure() {
    use mtg_kernel::event::CommittedEvent;
    let mut state = plains();
    let bird = put(&mut state, P0, "Mockingbird", Zone::Battlefield);
    let cage = cast_starcage(&mut state);
    assert_eq!(zone(&state, bird), Zone::Exile);
    let robot = token(&mut state, P0, "Robot Token");
    let disk = put(&mut state, P0, "Nevinyrral's Disk", Zone::Battlefield);
    pool(&mut state, P0, &[], 1);
    act(&mut state, Action::ActivateAbility(disk, 0));
    // The zero-mana Robot leaves with Starcage. Mockingbird has no copy choice.
    settled(&mut state);
    assert_eq!(zone(&state, cage), Zone::Graveyard);
    assert_eq!(zone(&state, bird), Zone::Battlefield);
    assert_eq!(power_toughness(&state, bird), (1, 1));
    let moved = |id, old_zone| {
        state
            .engine
            .event_history
            .iter()
            .position(|event| {
                matches!(event, CommittedEvent::ZoneChange { object, from, .. }
                if *object == id && *from == old_zone)
            })
            .expect("zone change")
    };
    let returned = moved(bird, Zone::Exile);
    for object in [cage, robot, disk] {
        assert!(moved(object, Zone::Battlefield) < returned);
    }
}

#[test]
fn starcage_graveyard_replacement_makes_no_robot_and_breaks_the_link() {
    let mut state = plains();
    let elf = put(&mut state, P0, "Llanowar Elves", Zone::Battlefield);
    let cage = cast_starcage(&mut state);
    put(&mut state, P1, "Rest in Peace", Zone::Battlefield);
    pool(&mut state, P0, &[ManaColor::W, ManaColor::W], 6);
    act(&mut state, Action::ActivateAbility(cage, 0));
    settled(&mut state);
    assert!(tokens(&state, P0, "Robot Token").is_empty());
    assert_eq!(zone(&state, cage), Zone::Exile);
    // Exiling an already exiled card makes a new object (CR 400.8).
    assert_eq!(zone(&state, elf), Zone::Exile);
}

fn activatable(state: &mut GameState, object: ObjectId, index: u8) -> bool {
    matches!(next(state), Decision::CastSpellOrPass { activatable_abilities, .. }
        if activatable_abilities.contains(&(object, index)))
}

#[test]
fn professor_dellian_fel_four_loyalty_modes_and_persistent_targeted_emblem() {
    use mtg_kernel::event::{self, ProposedEvent};
    use mtg_kernel::planeswalker_v1::{change_loyalty, loyalty};

    let mut state = plains();
    let walker = put(&mut state, P0, "Professor Dellian Fel", Zone::Hand);
    let elf = put(&mut state, P1, "Llanowar Elves", Zone::Battlefield);
    pool(&mut state, P0, &[ManaColor::B, ManaColor::G], 2);
    act(&mut state, Action::CastSpell(walker));
    settled(&mut state);
    assert_eq!(loyalty(&state, walker), Some(5));
    assert!(!activatable(&mut state, walker, 3));
    for mode in 0..3 {
        let mut branch = state.clone();
        act(&mut branch, Action::ActivateAbility(walker, mode));
        if mode == 2 {
            choose_target(&mut branch, Target::Object(elf));
        }
        settled(&mut branch);
        assert_eq!(loyalty(&branch, walker), Some([7, 5, 2][mode as usize]));
        assert_eq!(branch.players[0].life, [23, 19, 20][mode as usize]);
        assert_eq!(branch.players[0].hand.len(), usize::from(mode == 1));
        assert_eq!(
            zone(&branch, elf),
            if mode == 2 {
                Zone::Graveyard
            } else {
                Zone::Battlefield
            }
        );
        assert!(!activatable(&mut branch, walker, 0));
    }

    change_loyalty(&mut state, walker, 1);
    act(&mut state, Action::ActivateAbility(walker, 3));
    settled(&mut state);
    assert_eq!(zone(&state, walker), Zone::Graveyard);
    event::propose_and_commit(&mut state, ProposedEvent::life_gain(P1, 2));
    settled(&mut state);
    event::propose_and_commit(&mut state, ProposedEvent::life_gain(P0, 4));
    assert!(
        matches!(settle(&mut state), Some(Decision::ChooseTargets { legal_targets, .. })
        if legal_targets == vec![Target::Player(P1)])
    );
    choose_target(&mut state, Target::Player(P1));
    settled(&mut state);
    assert_eq!(state.players[1].life, 18);
}

#[test]
fn vren_counts_prior_exiles_tokens_and_replaced_deaths_but_only_for_opponents() {
    use mtg_kernel::event::{self, ProposedEvent};
    let mut state = plains();
    let early = token(&mut state, P1, "Robot Token");
    let own = put(&mut state, P0, "Llanowar Elves", Zone::Battlefield);
    let elf = put(&mut state, P1, "Llanowar Elves", Zone::Battlefield);
    let artifact = put(&mut state, P1, "Sol Ring", Zone::Battlefield);
    for object in [early, artifact] {
        event::propose_and_commit(&mut state, ProposedEvent::zone_change(object, Zone::Exile));
    }
    let vren = put(&mut state, P0, "Vren, the Relentless", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::U, ManaColor::B], 2);
    act(&mut state, Action::CastSpell(vren));
    settled(&mut state);
    event::propose_and_commit_batch(
        &mut state,
        [own, elf]
            .into_iter()
            .map(|id| ProposedEvent::zone_change(id, Zone::Graveyard))
            .collect(),
    );
    settled(&mut state);
    assert_eq!(zone(&state, own), Zone::Graveyard);
    assert_eq!(zone(&state, elf), Zone::Exile);

    state.step = Step::Main2;
    act(&mut state, Action::Pass);
    act(&mut state, Action::Pass);
    settled(&mut state);
    assert_eq!(state.step, Step::End);
    let rats = tokens(&state, P0, "Vren Rat Token");
    assert_eq!(rats.len(), 2);
    for &rat in &rats {
        assert!(has_subtype(&state, rat, Subtype::Rat));
        assert_eq!(power_toughness(&state, rat), (3, 3));
    }
    event::propose_and_commit(
        &mut state,
        ProposedEvent::zone_change(vren, Zone::Graveyard),
    );
    assert_eq!(power_toughness(&state, rats[0]), (2, 2));
}

#[test]
fn vren_ward_two_and_simultaneous_removal() {
    use mtg_kernel::event::{self, ProposedEvent};
    let mut state = plains();
    let vren = put(&mut state, P1, "Vren, the Relentless", Zone::Battlefield);
    let elf = put(&mut state, P0, "Llanowar Elves", Zone::Battlefield);
    let bolt = put(&mut state, P0, "Lightning Bolt", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::R], 2);
    act(&mut state, Action::CastSpell(bolt));
    choose_target(&mut state, Target::Object(vren));
    assert!(matches!(
        settle(&mut state),
        Some(Decision::ChooseEffectBoolean { player: P0, .. })
    ));
    let mut decline = state.clone();
    act(&mut decline, Action::ChooseEffectBoolean(false));
    settled(&mut decline);
    assert_eq!(decline.objects.get(vren).damage, 0);
    act(&mut state, Action::ChooseEffectBoolean(true));
    settled(&mut state);
    assert_eq!(state.objects.get(vren).damage, 3);
    assert_eq!(state.players[0].mana_pool[ManaColor::C.pool_index()], 0);
    event::propose_and_commit_batch(
        &mut state,
        [vren, elf]
            .into_iter()
            .map(|id| ProposedEvent::zone_change(id, Zone::Graveyard))
            .collect(),
    );
    assert_eq!(zone(&state, vren), Zone::Graveyard);
    assert_eq!(zone(&state, elf), Zone::Exile);
}

#[test]
fn qarsi_revenant_renew_exiles_as_cost_only_at_sorcery_speed_and_grants_counters() {
    use mtg_kernel::event::{self, ProposedEvent};
    let mut state = plains();
    let revenant = put(&mut state, P0, "Qarsi Revenant", Zone::Hand);
    let creature = put(&mut state, P1, "Llanowar Elves", Zone::Battlefield);
    pool(&mut state, P0, &[ManaColor::B, ManaColor::B], 1);
    act(&mut state, Action::CastSpell(revenant));
    settled(&mut state);
    let keys = [Keywords::FLYING, Keywords::DEATHTOUCH, Keywords::LIFELINK];
    for key in keys {
        assert!(keyword(&state, revenant, key));
    }
    pool(&mut state, P0, &[ManaColor::B], 2);
    assert!(!activatable(&mut state, revenant, 0));
    event::propose_and_commit(
        &mut state,
        ProposedEvent::zone_change(revenant, Zone::Graveyard),
    );
    state.step = Step::End;
    assert!(!activatable(&mut state, revenant, 0));
    state.step = Step::Main2;
    assert!(activatable(&mut state, revenant, 0));
    act(&mut state, Action::ActivateAbility(revenant, 0));
    choose_target(&mut state, Target::Object(creature));
    let _ = next(&mut state);
    assert_eq!(zone(&state, revenant), Zone::Exile);
    assert!(!keyword(&state, creature, Keywords::FLYING));

    let mut blink = state.clone();
    for zone in [Zone::Exile, Zone::Battlefield] {
        event::propose_and_commit(&mut blink, ProposedEvent::zone_change(creature, zone));
    }
    settled(&mut blink);
    settled(&mut state);
    for key in keys {
        assert!(!keyword(&blink, creature, key));
        assert!(keyword(&state, creature, key));
    }
    assert_eq!(state.objects.get(creature).v4.lifelink_keyword_counters, 1);
    for zone in [Zone::Exile, Zone::Battlefield] {
        event::propose_and_commit(&mut state, ProposedEvent::zone_change(creature, zone));
    }
    for key in keys {
        assert!(!keyword(&state, creature, key));
    }
}

#[test]
fn captain_marvel_flash_reduced_once_per_incarnation_and_normal_cost_later() {
    use mtg_kernel::event::{self, ProposedEvent};
    let mut state = plains();
    state.step = Step::End;
    let captain = put(
        &mut state,
        P0,
        "Captain Marvel, Earth's Protector",
        Zone::Hand,
    );
    pool(&mut state, P0, &[ManaColor::W, ManaColor::W], 3);
    act(&mut state, Action::CastSpell(captain));
    settled(&mut state);
    assert!(keyword(&state, captain, Keywords::FLYING));
    assert!(keyword(&state, captain, Keywords::LIFELINK));

    let mut later = state.clone();
    later
        .objects
        .get_mut(captain)
        .v4
        .entered_battlefield_this_turn = false;
    pool(&mut later, P0, &[ManaColor::W, ManaColor::W], 4);
    assert!(!activatable(&mut later, captain, 0));
    pool(&mut later, P0, &[], 1);
    act(&mut later, Action::ActivateAbility(captain, 0));
    settled(&mut later);
    assert_eq!(later.players[0].mana_pool, [0; 6]);

    pool(&mut state, P0, &[], 1);
    assert!(!activatable(&mut state, captain, 0));
    pool(&mut state, P0, &[], 1);
    act(&mut state, Action::ActivateAbility(captain, 0));
    let _ = next(&mut state);
    assert_eq!(state.players[0].mana_pool, [0; 6]);
    pool(&mut state, P0, &[ManaColor::W, ManaColor::W], 5);
    assert!(!activatable(&mut state, captain, 0));
    settled(&mut state);
    assert_eq!(power_toughness(&state, captain), (6, 5));
    assert!(keyword(&state, captain, Keywords::INDESTRUCTIBLE));
    state
        .objects
        .get_mut(captain)
        .v4
        .ability_uses_this_turn
        .clear();
    assert!(!activatable(&mut state, captain, 0));
    for zone in [Zone::Exile, Zone::Battlefield] {
        event::propose_and_commit(&mut state, ProposedEvent::zone_change(captain, zone));
    }
    assert!(activatable(&mut state, captain, 0));
    assert!(!keyword(&state, captain, Keywords::INDESTRUCTIBLE));
}

const UNAGI: &str = "The Unagi of Kyoshi Island";

#[test]
fn unagi_flash_and_second_draw_even_in_a_batch_of_three() {
    let mut state = plains();
    state.step = Step::End;
    let unagi = put(&mut state, P0, UNAGI, Zone::Hand);
    pool(&mut state, P0, &[ManaColor::U, ManaColor::U], 3);
    act(&mut state, Action::CastSpell(unagi));
    settled(&mut state);
    let spell = put(&mut state, P0, "Ancestral Recall", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::U], 0);
    act(&mut state, Action::CastSpell(spell));
    choose_target(&mut state, Target::Player(P1));
    settled(&mut state);
    assert_eq!(state.players[1].hand.len(), 3);
    assert_eq!(state.players[0].hand.len(), 2);
}

#[test]
fn unagi_ward_all_mana_all_taps_mixed_or_decline() {
    for tap_count in [0, 2, 4] {
        let mut state = plains();
        let unagi = put(&mut state, P1, UNAGI, Zone::Battlefield);
        let mut payers = Vec::new();
        for i in 0..tap_count {
            let id = if i % 2 == 0 {
                put(&mut state, P0, "Ravenous Rats", Zone::Battlefield)
            } else {
                token(&mut state, P0, "Robot Token")
            };
            state.objects.get_mut(id).summoning_sick = true;
            payers.push(id);
        }
        let bolt = put(&mut state, P0, "Lightning Bolt", Zone::Hand);
        pool(&mut state, P0, &[ManaColor::R], 4 - tap_count);
        act(&mut state, Action::CastSpell(bolt));
        choose_target(&mut state, Target::Object(unagi));
        assert!(matches!(
            settle(&mut state),
            Some(Decision::ChooseEffectOption {
                player: P0,
                option_count: 2,
                ..
            })
        ));
        let mut decline = state.clone();
        act(&mut decline, Action::ChooseEffectOption(0));
        settled(&mut decline);
        assert_eq!(decline.objects.get(unagi).damage, 0);
        assert!(payers.iter().all(|&id| !decline.objects.get(id).tapped));
        act(&mut state, Action::ChooseEffectOption(1));
        for id in payers {
            assert!(
                matches!(settle(&mut state), Some(Decision::ChooseEffectTargets { player: P0, legal_targets, .. })
                if legal_targets.contains(&Target::Object(id)))
            );
            act(&mut state, Action::ChooseEffectTarget(Target::Object(id)));
        }
        settled(&mut state);
        assert_eq!(state.objects.get(unagi).damage, 3);
        assert_eq!(state.players[0].mana_pool, [0; 6]);
    }
}

#[test]
fn unagi_cannot_pay_twice_with_the_same_artifact_mana_source() {
    let mut state = plains();
    let unagi = put(&mut state, P1, UNAGI, Zone::Battlefield);
    let den = put(&mut state, P0, "Ancient Den", Zone::Battlefield);
    let bolt = put(&mut state, P0, "Lightning Bolt", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::R], 2);
    act(&mut state, Action::CastSpell(bolt));
    choose_target(&mut state, Target::Object(unagi));
    settled(&mut state);
    assert_eq!(state.objects.get(unagi).damage, 0);
    assert!(!state.objects.get(den).tapped);
}
