//! Engine-level tests for the December field extension, lane 02.
#![cfg(feature = "popular-202612-fixtures")]
use mtg_kernel::card_def::{card_id_by_name, CARD_DEFS};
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

#[test]
fn persist_own_nonlegendary_enters_with_counter() {
    let mut st = plains();
    let spell = put(&mut st, P0, "Persist", Zone::Hand);
    put(&mut st, P0, "Ragavan, Nimble Pilferer", Zone::Graveyard);
    put(&mut st, P1, "Wild Mongrel", Zone::Graveyard);
    put(&mut st, P0, "Plains", Zone::Graveyard);
    let bear = put(&mut st, P0, "Wild Mongrel", Zone::Graveyard);
    pool(&mut st, P0, &[ManaColor::B], 1);
    act(&mut st, Action::CastSpell(spell));
    let Decision::ChooseTargets { legal_targets, .. } = next(&mut st) else {
        panic!("expected creature target")
    };
    assert_eq!(legal_targets, vec![Target::Object(bear)]);
    act(&mut st, Action::ChooseTarget(Target::Object(bear)));
    settled(&mut st);
    assert_eq!(zone(&st, bear), Zone::Battlefield);
    assert_eq!(st.objects.get(bear).counters.minus1_minus1, 1);
    assert_eq!(power_toughness(&st, bear), (1, 1));
    assert_eq!(life(&st, P0), 20);
}

#[test]
fn fiery_islet_pays_life_for_each_color_or_sacrifices_to_draw() {
    for color in [ManaColor::U, ManaColor::R] {
        let mut st = plains();
        let land = put(&mut st, P0, "Fiery Islet", Zone::Battlefield);
        act(&mut st, Action::ActivateManaAbilityChoice(land, color));
        assert_eq!(st.players[0].mana_pool[color.pool_index()], 1);
        assert_eq!(life(&st, P0), 19);
        assert!(st.objects.get(land).tapped);
    }
    let mut st = plains();
    let land = put(&mut st, P0, "Fiery Islet", Zone::Battlefield);
    pool(&mut st, P0, &[], 1);
    let before = st.players[0].hand.len();
    act(&mut st, Action::ActivateAbility(land, 0));
    // Advance through payment to the priority window before the draw resolves.
    assert!(matches!(next(&mut st), Decision::CastSpellOrPass { .. }));
    assert_eq!(st.stack.len(), 1);
    assert_eq!(zone(&st, land), Zone::Graveyard);
    assert_eq!(st.players[0].mana_pool[ManaColor::C.pool_index()], 0);
    assert_eq!(st.players[0].hand.len(), before);
    settled(&mut st);
    assert_eq!(st.players[0].hand.len(), before + 1);
    assert_eq!(life(&st, P0), 20);
}

fn delirium_graveyard(st: &mut GameState, four: bool) {
    for name in ["Wild Mongrel", "Plains", "Sol Ring"] {
        put(st, P0, name, Zone::Graveyard);
    }
    if four {
        put(st, P0, "Persist", Zone::Graveyard);
    }
}

#[test]
fn violent_urge_delirium_adds_double_strike_to_first_strike() {
    use mtg_kernel::card_def::Keywords;
    for four in [false, true] {
        let mut st = plains();
        delirium_graveyard(&mut st, four);
        let bear = put(&mut st, P1, "Wild Mongrel", Zone::Battlefield);
        let spell = put(&mut st, P0, "Violent Urge", Zone::Hand);
        pool(&mut st, P0, &[ManaColor::R], 0);
        act(&mut st, Action::CastSpell(spell));
        act(&mut st, Action::ChooseTarget(Target::Object(bear)));
        settled(&mut st);
        assert_eq!(power_toughness(&st, bear), (3, 2));
        assert!(engine::has_effective_keyword(
            &st,
            bear,
            Keywords::FIRST_STRIKE
        ));
        assert_eq!(
            engine::has_effective_keyword(&st, bear, Keywords::DOUBLE_STRIKE),
            four
        );
    }
}

#[test]
fn pest_control_destroys_both_sides_nonlands_through_one_or_cycles() {
    let mut st = plains();
    let victims = [
        put(&mut st, P0, "Sol Ring", Zone::Battlefield),
        put(&mut st, P1, "Jackal Pup", Zone::Battlefield),
        put(&mut st, P1, "Seal of Fire", Zone::Battlefield),
    ];
    let land = put(&mut st, P1, "Island", Zone::Battlefield);
    let large = put(&mut st, P0, "Wild Mongrel", Zone::Battlefield);
    let spell = put(&mut st, P0, "Pest Control", Zone::Hand);
    pool(&mut st, P0, &[ManaColor::W, ManaColor::B], 0);
    act(&mut st, Action::CastSpell(spell));
    settled(&mut st);
    for id in victims {
        assert_eq!(zone(&st, id), Zone::Graveyard);
    }
    for id in [land, large] {
        assert_eq!(zone(&st, id), Zone::Battlefield);
    }
    let mut st = plains();
    let survivor = put(&mut st, P1, "Jackal Pup", Zone::Battlefield);
    let card = put(&mut st, P0, "Pest Control", Zone::Hand);
    pool(&mut st, P0, &[], 2);
    act(&mut st, Action::ActivateAbility(card, 0));
    settled(&mut st);
    assert_eq!(zone(&st, card), Zone::Graveyard);
    assert_eq!(zone(&st, survivor), Zone::Battlefield);
    assert_eq!(st.players[0].hand.len(), 1);
}

#[test]
fn into_the_flood_maw_gift_changes_target_and_creates_tapped_fish() {
    for gift in [false, true] {
        let mut st = plains();
        let creature = put(&mut st, P1, "Wild Mongrel", Zone::Battlefield);
        let rock = put(&mut st, P1, "Sol Ring", Zone::Battlefield);
        put(&mut st, P1, "Island", Zone::Battlefield);
        put(&mut st, P0, "Wild Mongrel", Zone::Battlefield);
        let spell = put(&mut st, P0, "Into the Flood Maw", Zone::Hand);
        pool(&mut st, P0, &[ManaColor::U], 0);
        act(&mut st, Action::CastSpell(spell));
        act(&mut st, Action::ChooseSpellMode(u8::from(gift)));
        let Decision::ChooseTargets { legal_targets, .. } = next(&mut st) else {
            panic!("expected target")
        };
        assert_eq!(legal_targets.len(), if gift { 2 } else { 1 });
        assert!(legal_targets.contains(&Target::Object(creature)));
        assert_eq!(legal_targets.contains(&Target::Object(rock)), gift);
        let target = if gift { rock } else { creature };
        act(&mut st, Action::ChooseTarget(Target::Object(target)));
        settled(&mut st);
        assert!(st.players[1].hand.contains(&target));
        let fish = st.players[1]
            .battlefield
            .iter()
            .copied()
            .find(|&x| st.objects.get(x).card_def == id("Fish Token"));
        assert_eq!(fish.is_some(), gift);
        if let Some(fish) = fish {
            assert!(st.objects.get(fish).tapped);
            assert_eq!(power_toughness(&st, fish), (1, 1));
        }
    }
}

#[test]
fn cling_to_dust_exiles_either_graveyard_and_escapes_for_five_other_cards() {
    for creature in [false, true] {
        let mut st = plains();
        let card = put(
            &mut st,
            if creature { P1 } else { P0 },
            if creature { "Wild Mongrel" } else { "Forest" },
            Zone::Graveyard,
        );
        let spell = put(&mut st, P0, "Cling to Dust", Zone::Hand);
        pool(&mut st, P0, &[ManaColor::B], 0);
        act(&mut st, Action::CastSpell(spell));
        act(&mut st, Action::ChooseTarget(Target::Object(card)));
        settled(&mut st);
        assert_eq!(zone(&st, card), Zone::Exile);
        assert_eq!(life(&st, P0), if creature { 23 } else { 20 });
        assert_eq!(st.players[0].hand.len(), usize::from(!creature));
    }
    let mut st = plains();
    let spell = put(&mut st, P0, "Cling to Dust", Zone::Graveyard);
    let target = put(&mut st, P1, "Forest", Zone::Graveyard);
    for _ in 0..5 {
        put(&mut st, P0, "Plains", Zone::Graveyard);
    }
    pool(&mut st, P0, &[ManaColor::B], 3);
    act(&mut st, Action::CastSpell(spell));
    while let Some(choice) = settle(&mut st) {
        let answer = match choice {
            Decision::ChooseTargets { .. } => Action::ChooseTarget(Target::Object(target)),
            Decision::ChooseCostTargets { candidates, .. } => {
                Action::ChooseCostTarget(candidates[0])
            }
            other => panic!("{other:?}"),
        };
        act(&mut st, answer);
    }
    assert_eq!(st.exile.len(), 6);
    assert_eq!(st.players[0].graveyard.as_slice(), &[spell]);
    assert_eq!(st.players[0].hand.len(), 1);
}

#[test]
fn drown_in_the_loch_uses_target_controllers_graveyard_for_both_modes() {
    for counter in [true, false] {
        let mut st = plains();
        let bear = put(&mut st, P1, "Wild Mongrel", Zone::Battlefield);
        let own = put(&mut st, P0, "Wild Mongrel", Zone::Battlefield);
        for _ in 0..2 {
            put(&mut st, P1, "Island", Zone::Graveyard);
        }
        let creature_spell = put(&mut st, P1, "Wild Mongrel", Zone::Hand);
        let drown = put(&mut st, P0, "Drown in the Loch", Zone::Hand);
        st.active_player = P1;
        st.priority_player = P1;
        pool(&mut st, P1, &[ManaColor::G], 1);
        pool(&mut st, P0, &[ManaColor::U, ManaColor::B], 0);
        act(&mut st, Action::CastSpell(creature_spell));
        act(&mut st, Action::Pass);
        act(&mut st, Action::CastSpell(drown));
        act(
            &mut st,
            Action::ChooseSpellMode(if counter { 0 } else { 1 }),
        );
        let chosen = if counter { creature_spell } else { bear };
        let Decision::ChooseTargets { legal_targets, .. } = next(&mut st) else {
            panic!("expected target")
        };
        assert_eq!(legal_targets, vec![Target::Object(chosen)]);
        act(&mut st, Action::ChooseTarget(Target::Object(chosen)));
        settled(&mut st);
        assert_eq!(zone(&st, chosen), Zone::Graveyard);
        assert_eq!(zone(&st, own), Zone::Battlefield);
        assert_eq!(
            zone(&st, if counter { bear } else { creature_spell }),
            Zone::Battlefield
        );
    }
}

#[test]
fn theorists_sanctum_beholds_or_enters_tapped_and_empowers() {
    for reveal in [false, true] {
        let mut st = plains();
        let land = put(&mut st, P0, "Theorist's Sanctum", Zone::Hand);
        put(&mut st, P0, "Jace, the Mind Sculptor", Zone::Hand);
        act(&mut st, Action::PlayLand(land));
        act(&mut st, Action::ChooseEffectOption(u16::from(reveal)));
        settled(&mut st);
        assert_eq!(st.objects.get(land).tapped, !reveal);
        assert_eq!(st.known_hand_cards(P1, P0).len(), usize::from(reveal));
        if reveal {
            pool(&mut st, P0, &[ManaColor::U], 2);
            act(&mut st, Action::ActivateAbility(land, 0));
            settled(&mut st);
            let token = st.players[0]
                .battlefield
                .iter()
                .copied()
                .find(|&x| st.objects.get(x).card_def == id("Jace Token"))
                .unwrap();
            assert_eq!(mtg_kernel::planeswalker_v1::loyalty(&st, token), Some(2));
            let second = put(&mut st, P0, "Theorist's Sanctum", Zone::Hand);
            st.players[0].lands_played_this_turn = 0;
            act(&mut st, Action::PlayLand(second));
            act(&mut st, Action::ChooseEffectOption(1));
            settled(&mut st);
            assert!(!st.objects.get(second).tapped);
            act(&mut st, Action::ActivateManaAbility(second));
            assert_eq!(st.players[0].mana_pool[ManaColor::U.pool_index()], 1);
        }
    }
    let mut st = plains();
    let land = put(&mut st, P0, "Theorist's Sanctum", Zone::Hand);
    act(&mut st, Action::PlayLand(land));
    settled(&mut st);
    assert!(st.objects.get(land).tapped);
}

/// The priority player casts `name` with exactly the mana in the pool.
fn cast_permanent(
    st: &mut GameState,
    name: &str,
    colored: &[ManaColor],
    colorless: u8,
    target: Option<ObjectId>,
) -> ObjectId {
    let player = st.priority_player;
    let card = put(st, player, name, Zone::Hand);
    pool(st, player, colored, colorless);
    act(st, Action::CastSpell(card));
    if let Some(target) = target {
        act(st, Action::ChooseTarget(Target::Object(target)));
    }
    settled(st);
    assert_eq!(zone(st, card), Zone::Battlefield, "{name}");
    assert_eq!(st.players[player.index()].mana_pool, [0; 6], "{name}");
    card
}

fn first_ability_offered(st: &mut GameState, source: ObjectId) -> bool {
    match next(st) {
        Decision::CastSpellOrPass {
            activatable_abilities,
            ..
        } => activatable_abilities.contains(&(source, 0)),
        other => panic!("expected priority, got {other:?}"),
    }
}

/// Theorist's Sanctum is an Island with an ability of its own. As a Vehicle under
/// Blood Moon it stays without it, as before #1519. Cursed Totem would not stop it:
/// the engine misses that Karn's later +1 makes the Vehicle a creature. With a
/// second Swift Reconfiguration after Karn it is none.
#[test]
fn issue1519_a_sanctum_that_is_a_vehicle_empowers_no_jace_under_blood_moon() {
    fn reload(st: &GameState) -> GameState {
        serde_json::from_slice(&serde_json::to_vec(st).unwrap()).unwrap()
    }
    const SWIFT: &str = "Swift Reconfiguration";
    let white = [ManaColor::W];
    for actor in [P0, P1] {
        for karn_last in [true, false] {
            let mut st = plains();
            st.active_player = actor;
            st.priority_player = actor;
            let sanctum = put(&mut st, actor, "Theorist's Sanctum", Zone::Battlefield);
            let islands = [(); 3].map(|()| put(&mut st, actor, "Island", Zone::Battlefield));
            assert!(first_ability_offered(&mut st, sanctum));
            cast_permanent(&mut st, "Blood Moon", &[ManaColor::R], 2, None);
            cast_permanent(&mut st, "Cursed Totem", &[], 2, None);
            let green = [ManaColor::G; 2];
            let nissa = cast_permanent(&mut st, "Nissa, Who Shakes the World", &green, 3, None);
            act(&mut st, Action::ActivateAbility(nissa, 0));
            act(&mut st, Action::ChooseEffectTarget(Target::Object(sanctum)));
            settled(&mut st);
            assert_eq!(power_toughness(&st, sanctum), (3, 3));
            cast_permanent(&mut st, SWIFT, &white, 0, Some(sanctum));
            let karn = cast_permanent(&mut st, "Karn, the Great Creator", &[], 4, None);
            act(&mut st, Action::ActivateAbility(karn, 0));
            act(&mut st, Action::ChooseEffectTarget(Target::Object(sanctum)));
            next(&mut st);
            assert_eq!(st.stack.len(), 1);
            for mut branch in [st.clone(), reload(&st)] {
                settled(&mut branch);
                if !karn_last {
                    cast_permanent(&mut branch, SWIFT, &white, 0, Some(sanctum));
                }
                for mut after in [branch.clone(), reload(&branch)] {
                    assert!(!first_ability_offered(&mut after, sanctum));
                    for land in islands.into_iter().chain([sanctum]) {
                        assert!(!after.objects.get(land).tapped);
                    }
                    assert!(engine::step(&mut after, Action::ActivateAbility(sanctum, 0)).is_err());
                }
            }
        }
    }
}

#[test]
fn break_the_ice_checks_snow_and_colorless_before_simultaneous_overload() {
    for overload in [false, true] {
        let mut st = plains();
        let ordinary = put(&mut st, P1, "Island", Zone::Battlefield);
        let snow = put(&mut st, P0, "Snow-Covered Forest", Zone::Battlefield);
        let tomb = put(&mut st, P1, "Ancient Tomb", Zone::Battlefield);
        st.objects.get_mut(tomb).tapped = true;
        let reflecting = put(&mut st, P1, "Reflecting Pool", Zone::Battlefield);
        let spell = put(&mut st, P0, "Break the Ice", Zone::Hand);
        pool(&mut st, P0, &[ManaColor::B, ManaColor::B], 4);
        act(&mut st, Action::CastSpell(spell));
        act(&mut st, Action::ChooseSpellMode(u8::from(overload)));
        if !overload {
            let Decision::ChooseTargets { legal_targets, .. } = next(&mut st) else {
                panic!("expected land")
            };
            assert_eq!(legal_targets.len(), 3);
            for id in [snow, tomb, reflecting] {
                assert!(legal_targets.contains(&Target::Object(id)));
            }
            act(&mut st, Action::ChooseTarget(Target::Object(tomb)));
        } else {
            assert!(st.stack.last().unwrap().targets.is_empty());
        }
        settled(&mut st);
        assert_eq!(zone(&st, tomb), Zone::Graveyard);
        assert_eq!(zone(&st, spell), Zone::Graveyard);
        for id in [snow, reflecting] {
            assert_eq!(
                zone(&st, id),
                if overload {
                    Zone::Graveyard
                } else {
                    Zone::Battlefield
                }
            );
        }
        assert_eq!(zone(&st, ordinary), Zone::Battlefield);
    }
}

#[test]
fn flare_of_malice_alternate_cost_and_opponents_choice_among_largest() {
    for alternative in [true, false] {
        let mut st = plains();
        let fodder = put(&mut st, P0, "Hypnotic Specter", Zone::Battlefield);
        let other = put(&mut st, P0, "Wild Mongrel", Zone::Battlefield);
        let low = put(&mut st, P1, "Jackal Pup", Zone::Battlefield);
        let first = put(&mut st, P1, "Wild Mongrel", Zone::Battlefield);
        let second = put(&mut st, P1, "Wild Mongrel", Zone::Battlefield);
        let spell = put(&mut st, P0, "Flare of Malice", Zone::Hand);
        if !alternative {
            pool(&mut st, P0, &[ManaColor::B, ManaColor::B], 2);
        }
        act(&mut st, Action::CastSpell(spell));
        if !alternative {
            act(&mut st, Action::ChooseCastMode(engine::CastMode::Normal));
        }
        let Some(Decision::ChooseEffectTargets {
            player,
            legal_targets,
            ..
        }) = settle(&mut st)
        else {
            panic!("expected opposing sacrifice")
        };
        assert_eq!(player, P1);
        assert_eq!(
            legal_targets,
            vec![Target::Object(first), Target::Object(second)]
        );
        act(&mut st, Action::ChooseEffectTarget(Target::Object(second)));
        settled(&mut st);
        assert_eq!(
            zone(&st, fodder),
            if alternative {
                Zone::Graveyard
            } else {
                Zone::Battlefield
            }
        );
        assert_eq!(zone(&st, second), Zone::Graveyard);
        for id in [other, low, first] {
            assert_eq!(zone(&st, id), Zone::Battlefield);
        }
    }
}

#[test]
fn whispers_of_emrakul_discards_a_random_set_with_delirium() {
    for four in [false, true] {
        let mut st = plains();
        delirium_graveyard(&mut st, four);
        for name in ["Island", "Mountain", "Swamp"] {
            put(&mut st, P1, name, Zone::Hand);
        }
        let spell = put(&mut st, P0, "Whispers of Emrakul", Zone::Hand);
        pool(&mut st, P0, &[ManaColor::B], 1);
        act(&mut st, Action::CastSpell(spell));
        act(&mut st, Action::ChooseTarget(Target::Player(P1)));
        settled(&mut st);
        assert_eq!(st.players[1].graveyard.len(), if four { 2 } else { 1 });
        assert_eq!(st.players[1].hand.len(), if four { 1 } else { 2 });
    }
}

#[test]
fn requiting_hex_blight_is_optional_paid_on_cast_and_awards_life_on_resolution() {
    for paid in [true, false] {
        let mut st = plains();
        let own = put(&mut st, P0, "Wild Mongrel", Zone::Battlefield);
        let other = put(&mut st, P0, "Hypnotic Specter", Zone::Battlefield);
        let target = put(&mut st, P1, "Wild Mongrel", Zone::Battlefield);
        let large = put(&mut st, P1, "Hypnotic Specter", Zone::Battlefield);
        let hex = put(&mut st, P0, "Requiting Hex", Zone::Hand);
        pool(&mut st, P0, &[ManaColor::B], 0);
        act(&mut st, Action::CastSpell(hex));
        act(&mut st, Action::ChooseEffectOption(u16::from(paid)));
        let Decision::ChooseTargets { legal_targets, .. } = next(&mut st) else {
            panic!("expected creature target")
        };
        assert!(!legal_targets.contains(&Target::Object(large)));
        assert!(legal_targets.contains(&Target::Object(own)));
        act(&mut st, Action::ChooseTarget(Target::Object(target)));
        if paid {
            let Decision::ChooseCostTargets {
                candidates,
                cost_kind,
                ..
            } = next(&mut st)
            else {
                panic!("expected blight choice")
            };
            assert_eq!(cost_kind, engine::CostKind::PutCounters);
            assert_eq!(candidates, vec![own, other]);
            act(&mut st, Action::ChooseCostTarget(own));
        }
        next(&mut st);
        assert_eq!(st.objects.get(own).counters.minus1_minus1, i16::from(paid));
        assert_eq!(life(&st, P0), 20);
        settled(&mut st);
        assert_eq!(zone(&st, target), Zone::Graveyard);
        assert_eq!(life(&st, P0), if paid { 22 } else { 20 });
    }
}

#[test]
fn peek_looks_at_either_players_hand_and_draws_for_the_caster() {
    for target in [P0, P1] {
        let mut st = plains();
        let secret = put(&mut st, P1, "Island", Zone::Hand);
        put(&mut st, P0, "Swamp", Zone::Hand);
        let spell = put(&mut st, P0, "Peek", Zone::Hand);
        pool(&mut st, P0, &[ManaColor::U], 0);
        act(&mut st, Action::CastSpell(spell));
        act(&mut st, Action::ChooseTarget(Target::Player(target)));
        settled(&mut st);
        assert_eq!(
            st.known_hand_cards(P0, P1)
                .iter()
                .any(|entry| entry.object == secret),
            target == P1
        );
        assert!(st.known_hand_cards(P1, P0).is_empty());
        assert_eq!(st.players[0].hand.len(), 2);
        assert_eq!(life(&st, P0), 20);
    }
}

#[test]
fn pick_your_poison_opponent_chooses_in_all_three_modes() {
    for (mode, name) in [
        (0, "Sol Ring"),
        (1, "Seal of Fire"),
        (2, "Hypnotic Specter"),
    ] {
        let mut st = plains();
        let mine = put(&mut st, P0, name, Zone::Battlefield);
        let ground = put(&mut st, P1, "Wild Mongrel", Zone::Battlefield);
        let first = put(&mut st, P1, name, Zone::Battlefield);
        let second = put(&mut st, P1, name, Zone::Battlefield);
        let spell = put(&mut st, P0, "Pick Your Poison", Zone::Hand);
        pool(&mut st, P0, &[ManaColor::G], 0);
        act(&mut st, Action::CastSpell(spell));
        act(&mut st, Action::ChooseSpellMode(mode));
        let Some(Decision::ChooseEffectTargets {
            player,
            legal_targets,
            ..
        }) = settle(&mut st)
        else {
            panic!("opponent should choose")
        };
        assert_eq!(player, P1);
        assert_eq!(
            legal_targets,
            vec![Target::Object(first), Target::Object(second)]
        );
        act(&mut st, Action::ChooseEffectTarget(Target::Object(second)));
        settled(&mut st);
        assert_eq!(zone(&st, second), Zone::Graveyard);
        for id in [mine, ground, first] {
            assert_eq!(zone(&st, id), Zone::Battlefield);
        }
    }
}

#[test]
fn drown_in_the_loch_rechecks_the_graveyard_after_a_response() {
    let mut st = plains();
    let bear = put(&mut st, P1, "Wild Mongrel", Zone::Battlefield);
    let card = put(&mut st, P1, "Island", Zone::Graveyard);
    put(&mut st, P1, "Swamp", Zone::Graveyard);
    let drown = put(&mut st, P0, "Drown in the Loch", Zone::Hand);
    let cling = put(&mut st, P0, "Cling to Dust", Zone::Hand);
    pool(&mut st, P0, &[ManaColor::U, ManaColor::B, ManaColor::B], 0);
    act(&mut st, Action::CastSpell(drown));
    // No other spell is on the stack, so only the destroy mode is legal.
    act(&mut st, Action::ChooseTarget(Target::Object(bear)));
    act(&mut st, Action::CastSpell(cling));
    act(&mut st, Action::ChooseTarget(Target::Object(card)));
    settled(&mut st);
    assert_eq!(zone(&st, card), Zone::Exile);
    assert_eq!(zone(&st, bear), Zone::Battlefield);
    assert_eq!(zone(&st, drown), Zone::Graveyard);
}

#[test]
fn requiting_hex_blight_can_kill_its_only_target_before_resolution() {
    let mut st = plains();
    let pup = put(&mut st, P0, "Jackal Pup", Zone::Battlefield);
    let hex = put(&mut st, P0, "Requiting Hex", Zone::Hand);
    pool(&mut st, P0, &[ManaColor::B], 0);
    act(&mut st, Action::CastSpell(hex));
    act(&mut st, Action::ChooseEffectOption(1));
    act(&mut st, Action::ChooseTarget(Target::Object(pup)));
    settled(&mut st);
    assert_eq!(zone(&st, pup), Zone::Graveyard);
    assert_eq!(zone(&st, hex), Zone::Graveyard);
    assert_eq!(life(&st, P0), 20);
}
