//! Automatic payment must account for what tapping a permanent by hand adds.
//! Assembled Urza lands produce multiple mana. When Blood Moon, Harbinger of
//! the Seas, Spreading Seas or Alpine Moon replaces printed abilities with
//! granted mana abilities, the planner counts one mana per tap (305.7).
#![cfg(feature = "eternal-fixtures")]

use mtg_kernel::card_def::{card_id_by_name, Keywords, CARD_DEFS};
use mtg_kernel::engine::ReplacedManaAbilityV1::{Printed, Restricted};
use mtg_kernel::engine::{self, Action, Decision};
use mtg_kernel::eternal_sideboard_s1g_v1::{alpine_name_options, alpine_option_name};
use mtg_kernel::event::{self, CommittedEvent, ProposedEvent};
use mtg_kernel::ids::{ObjectId, PlayerId};
use mtg_kernel::mana::{self, ManaColor};
use mtg_kernel::state::{GameObject, GameState, ObjectStateV4, Step, Target, Zone};

#[path = "eternal_moon_payment_v1/activation_restrictions.rs"]
mod activation_restrictions;
#[path = "eternal_moon_payment_v1/creature_tap_triggers.rs"]
mod creature_tap_triggers;
#[path = "eternal_moon_payment_v1/generic_tap_bonus.rs"]
mod generic_tap_bonus;
#[path = "eternal_moon_payment_v1/gloom_mana.rs"]
mod gloom_mana;
#[path = "eternal_moon_payment_v1/grant_lifetimes.rs"]
mod grant_lifetimes;
#[path = "eternal_moon_payment_v1/land_status.rs"]
mod land_status;
#[path = "eternal_moon_payment_v1/rain_grants.rs"]
mod rain_grants;
#[path = "eternal_moon_payment_v1/sacrifice_mana.rs"]
mod sacrifice_mana;

const P0: PlayerId = PlayerId::P0;
const P1: PlayerId = PlayerId::P1;

const COLORS: [ManaColor; 6] = [
    ManaColor::W,
    ManaColor::U,
    ManaColor::B,
    ManaColor::R,
    ManaColor::G,
    ManaColor::C,
];

fn opponent_of(player: PlayerId) -> PlayerId {
    if player == P0 {
        P1
    } else {
        P0
    }
}

/// A first main phase of `actor`, who holds priority. Each library holds
/// twenty Islands, and both hands and battlefields are empty.
fn game(actor: PlayerId) -> GameState {
    game_with_library_size(actor, 20)
}

fn game_with_library_size(actor: PlayerId, size: usize) -> GameState {
    let ids = vec![card_id_by_name("Island").unwrap(); size];
    let mut state = GameState::new_from_libraries(
        &ids,
        &ids,
        |id| CARD_DEFS[id as usize].object_name.into(),
        0x4d4f_4f4e,
    );
    state.active_player = actor;
    state.priority_player = actor;
    state.step = Step::Main1;
    state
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

/// `settle`, answering every target, card selection and option with its
/// first legal answer (Brainstorm's cards put back, Thought-Knot Seer's
/// target).
fn settled_choosing_first(state: &mut GameState) {
    while let Some(decision) = settle(state) {
        match decision {
            Decision::ChooseEffectTargets {
                can_finish: true, ..
            } => act(state, Action::FinishEffectSelection),
            Decision::ChooseEffectTargets { legal_targets, .. } => {
                act(state, Action::ChooseEffectTarget(legal_targets[0]))
            }
            Decision::ChooseTargets { legal_targets, .. } => {
                act(state, Action::ChooseTarget(legal_targets[0]))
            }
            Decision::ChooseEffectOption { .. } => act(state, Action::ChooseEffectOption(0)),
            other => panic!("unexpected choice: {other:?}"),
        }
    }
}

fn castable(state: &mut GameState, spell: ObjectId) -> bool {
    match next(state) {
        Decision::CastSpellOrPass {
            castable_spells, ..
        } => castable_spells.contains(&spell),
        other => panic!("expected priority, got {other:?}"),
    }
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
        match next(state) {
            Decision::ChooseTargets { legal_targets, .. } => {
                assert!(legal_targets.contains(target), "{target:?}");
                act(state, Action::ChooseTarget(*target));
            }
            other => panic!("expected targets, got {other:?}"),
        }
    }
}

/// Casts a permanent from hand using exactly the mana in the pool.
/// For spells that leave mana floating or resolve to the graveyard, use
/// `cast` and `settled` and check the expected state at the call site.
fn cast_from_pool(
    state: &mut GameState,
    player: PlayerId,
    name: &str,
    colored: &[ManaColor],
    colorless: u8,
    targets: &[Target],
) -> ObjectId {
    let card = put(state, player, name, Zone::Hand);
    pool(state, player, colored, colorless);
    cast(state, card, targets);
    settled(state);
    assert_eq!(state.objects.get(card).zone, Zone::Battlefield, "{name}");
    assert_eq!(state.players[player.index()].mana_pool, [0; 6], "{name}");
    card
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

/// How much `color` tapping `source` by hand adds, tried on a copy, or
/// `None` when tapping it for `color` is refused. A source with a single
/// mana choice takes the plain activation.
fn tapped_for(state: &GameState, source: ObjectId, color: ManaColor) -> Option<u8> {
    let player = state.priority_player;
    let before = mana(state, player, color);
    [
        Action::ActivateManaAbilityChoice(source, color),
        Action::ActivateManaAbility(source),
    ]
    .into_iter()
    .find_map(|action| {
        let mut tapped = state.clone();
        engine::step(&mut tapped, action).ok()?;
        let added = mana(&tapped, player, color).checked_sub(before)?;
        (added > 0).then_some(added)
    })
}

/// The planner's choices for `source`, if it plans `source` at all.
fn planned(state: &GameState, player: PlayerId, source: ObjectId) -> Option<mana::ManaSource> {
    mana::gather_sources(player, state)
        .into_iter()
        .find(|planned| planned.id == source)
}

fn sorted(colors: &[ManaColor]) -> Vec<ManaColor> {
    COLORS
        .into_iter()
        .filter(|color| colors.contains(color))
        .collect()
}

/// An Urza's Saga that `actor` played on this turn, at `actor`'s next
/// precombat main phase once its chapter II ability resolved.
fn saga_after_chapter_two(state: &mut GameState, actor: PlayerId) -> ObjectId {
    let opponent = opponent_of(actor);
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

fn alpine_option(land: &str) -> u16 {
    (0..alpine_name_options().len())
        .map(|option| u16::try_from(option).unwrap())
        .find(|&option| alpine_option_name(option) == Some(land))
        .unwrap_or_else(|| panic!("{land} is not a nonbasic land name"))
}

/// Puts an Alpine Moon from `player`'s hand onto the battlefield, naming
/// `land`, and settles the stack.
fn alpine_moon_naming(state: &mut GameState, player: PlayerId, land: &str) -> ObjectId {
    let moon = put(state, player, "Alpine Moon", Zone::Hand);
    event::propose_and_commit(state, ProposedEvent::zone_change(moon, Zone::Battlefield));
    finish_alpine_moon(state, player, moon, land);
    moon
}

fn finish_alpine_moon(state: &mut GameState, player: PlayerId, moon: ObjectId, land: &str) {
    match settle(state) {
        Some(Decision::ChooseEffectOption {
            player: chooser,
            source,
            ..
        }) => {
            assert_eq!((chooser, source), (player, moon));
            act(state, Action::ChooseEffectOption(alpine_option(land)));
        }
        other => panic!("expected the name choice, got {other:?}"),
    }
    settled(state);
}

// ---- Scenarios ------------------------------------------------------------------------

/// A Volcanic Island of `actor`'s under a Blood Moon `actor` cast.
fn volcanic_under_blood_moon(actor: PlayerId) -> (GameState, ObjectId) {
    let mut state = game(actor);
    let volcanic = put(&mut state, actor, "Volcanic Island", Zone::Battlefield);
    cast_from_pool(&mut state, actor, "Blood Moon", &[ManaColor::R], 2, &[]);
    assert!(!state.objects.get(volcanic).tapped);
    (state, volcanic)
}

/// A Volcanic Island of `actor`'s under a Harbinger of the Seas `actor` cast.
fn volcanic_under_harbinger(actor: PlayerId) -> (GameState, ObjectId) {
    let mut state = game(actor);
    let volcanic = put(&mut state, actor, "Volcanic Island", Zone::Battlefield);
    cast_from_pool(
        &mut state,
        actor,
        "Harbinger of the Seas",
        &[ManaColor::U, ManaColor::U],
        1,
        &[],
    );
    assert!(!state.objects.get(volcanic).tapped);
    (state, volcanic)
}

/// A Volcanic Island of `actor`'s enchanted by `actor`'s Spreading Seas.
fn volcanic_under_spreading_seas(actor: PlayerId) -> (GameState, ObjectId) {
    let mut state = game(actor);
    let volcanic = put(&mut state, actor, "Volcanic Island", Zone::Battlefield);
    cast_from_pool(
        &mut state,
        actor,
        "Spreading Seas",
        &[ManaColor::U],
        1,
        &[Target::Object(volcanic)],
    );
    assert!(!state.objects.get(volcanic).tapped);
    (state, volcanic)
}

/// `actor`'s Urza's Tower, Mine and Power Plant, under a Blood Moon `actor`
/// cast when `moon`.
fn urza_lands(actor: PlayerId, moon: bool) -> (GameState, [ObjectId; 3]) {
    let mut state = game(actor);
    let lands = [
        put(&mut state, actor, "Urza's Tower", Zone::Battlefield),
        put(&mut state, actor, "Urza's Mine", Zone::Battlefield),
        put(&mut state, actor, "Urza's Power Plant", Zone::Battlefield),
    ];
    if moon {
        cast_from_pool(&mut state, actor, "Blood Moon", &[ManaColor::R], 2, &[]);
    } else {
        settled(&mut state);
    }
    (state, lands)
}

/// `actor`'s Urza's Tower, Mine and Power Plant, with the opponent's Alpine
/// Moon naming Urza's Tower.
fn urza_lands_under_alpine_moon(actor: PlayerId) -> (GameState, [ObjectId; 3]) {
    let mut state = game(actor);
    let lands = [
        put(&mut state, actor, "Urza's Tower", Zone::Battlefield),
        put(&mut state, actor, "Urza's Mine", Zone::Battlefield),
        put(&mut state, actor, "Urza's Power Plant", Zone::Battlefield),
    ];
    alpine_moon_naming(&mut state, opponent_of(actor), "Urza's Tower");
    (state, lands)
}

/// `actor`'s Urza's Saga after chapter II, then the opponent's Alpine Moon
/// naming it, which removes both chapter grants (613.7).
fn saga_under_later_alpine_moon(actor: PlayerId) -> (GameState, ObjectId) {
    let mut state = game(actor);
    let saga = saga_after_chapter_two(&mut state, actor);
    alpine_moon_naming(&mut state, opponent_of(actor), "Urza's Saga");
    (state, saga)
}

/// `actor`'s Urza's Saga that reached no chapter, under a Blood Moon `actor`
/// cast: a Mountain that taps for {R} only.
fn saga_without_chapters_under_blood_moon(actor: PlayerId) -> (GameState, ObjectId) {
    let mut state = game(actor);
    let saga = put(&mut state, actor, "Urza's Saga", Zone::Battlefield);
    cast_from_pool(&mut state, actor, "Blood Moon", &[ManaColor::R], 2, &[]);
    assert_eq!(state.objects.get(saga).counters.lore, 0);
    (state, saga)
}

/// `actor`'s Volcanic Island beside `actor`'s Urborg, Tomb of Yawgmoth and
/// Yavimaya, Cradle of Growth, which add Swamp and Forest to it while its
/// printed abilities stay.
fn volcanic_with_urborg_and_yavimaya(actor: PlayerId) -> (GameState, ObjectId) {
    let mut state = game(actor);
    let volcanic = put(&mut state, actor, "Volcanic Island", Zone::Battlefield);
    put(
        &mut state,
        actor,
        "Urborg, Tomb of Yawgmoth",
        Zone::Battlefield,
    );
    put(
        &mut state,
        actor,
        "Yavimaya, Cradle of Growth",
        Zone::Battlefield,
    );
    settled(&mut state);
    (state, volcanic)
}

/// `actor`'s Volcanic Island with no effect on it.
fn plain_volcanic(actor: PlayerId) -> (GameState, ObjectId) {
    let mut state = game(actor);
    let volcanic = put(&mut state, actor, "Volcanic Island", Zone::Battlefield);
    settled(&mut state);
    (state, volcanic)
}

// ---- Tests ----------------------------------------------------------------------------

/// Under Blood Moon a Volcanic Island is a Mountain with "{T}: Add {R}." only
/// (305.7): it pays for Lightning Bolt and not for Brainstorm. Under
/// Harbinger of the Seas it is an Island: the other way round. Magus of the
/// Moon shares Blood Moon's path (`moon_timestamp`).
#[test]
fn a_dual_land_under_a_land_type_setter_pays_only_the_setters_color_both_seats() {
    for actor in [P0, P1] {
        let opponent = opponent_of(actor);

        let (mut state, volcanic) = volcanic_under_blood_moon(actor);
        let brainstorm = put(&mut state, actor, "Brainstorm", Zone::Hand);
        let bolt = put(&mut state, actor, "Lightning Bolt", Zone::Hand);
        assert!(!castable(&mut state, brainstorm), "Blood Moon: no {{U}}");
        cast(&mut state, bolt, &[Target::Player(opponent)]);
        settled(&mut state);
        assert!(state.objects.get(volcanic).tapped);
        assert_eq!(state.objects.get(bolt).zone, Zone::Graveyard);
        assert_eq!(state.players[opponent.index()].life, 17);

        let (mut state, volcanic) = volcanic_under_harbinger(actor);
        let brainstorm = put(&mut state, actor, "Brainstorm", Zone::Hand);
        let bolt = put(&mut state, actor, "Lightning Bolt", Zone::Hand);
        assert!(!castable(&mut state, bolt), "Harbinger: no {{R}}");
        let hand = state.players[actor.index()].hand.len();
        cast(&mut state, brainstorm, &[]);
        settled_choosing_first(&mut state);
        assert!(state.objects.get(volcanic).tapped);
        assert_eq!(state.objects.get(brainstorm).zone, Zone::Graveyard);
        // Brainstorm left the hand, three were drawn and two put back.
        assert_eq!(state.players[actor.index()].hand.len(), hand);
    }
}

/// Under Blood Moon the Urza lands are Mountains: each taps for one {R}, so
/// three of them pay three mana and no {C}. Without the Moon they pay seven.
#[test]
fn urza_lands_under_blood_moon_pay_one_red_each_both_seats() {
    for actor in [P0, P1] {
        let (mut state, _) = urza_lands(actor, false);
        let sword = put(&mut state, actor, "Meteor Sword", Zone::Hand);
        assert!(castable(&mut state, sword), "Tron pays seven");

        let (mut state, lands) = urza_lands(actor, true);
        let forge = put(&mut state, actor, "Mystic Forge", Zone::Hand);
        let seer = put(&mut state, actor, "Thought-Knot Seer", Zone::Hand);
        let song = put(&mut state, actor, "Seething Song", Zone::Hand);
        assert!(!castable(&mut state, forge), "three mana, not four");
        pool(&mut state, actor, &[ManaColor::R], 0);
        assert!(!castable(&mut state, seer), "no {{C}} under the Moon");
        state.players[actor.index()].mana_pool = [0; 6];
        cast(&mut state, song, &[]);
        settled(&mut state);
        assert!(lands.iter().all(|&land| state.objects.get(land).tapped));
    }
}

/// Start with {U}{U} and check both the cast and the actual choice Deluge offers.
/// Count mana units across events without requiring a particular event grouping.
fn check_deluge_payment(
    state: &mut GameState,
    float_mine: Option<ObjectId>,
    expected_taps: &[ObjectId],
    expected_mana: &[ManaColor],
    expected_spent: u16,
    remaining_colorless: u8,
) {
    let spell = put(state, P0, "Memory Deluge", Zone::Hand);
    pool(state, P0, &[ManaColor::U; 2], 0);
    let start = state.engine.event_history.len();
    // Replaying from before payment must reproduce the tap, the full mana
    // events and the cast receipt for this particular way of paying.
    let mut replay: GameState =
        serde_json::from_slice(&serde_json::to_vec(state).unwrap()).unwrap();
    for game in [&mut *state, &mut replay] {
        if let Some(mine) = float_mine {
            act(game, Action::ActivateManaAbility(mine));
            assert_eq!(game.players[0].mana_pool, [0, 2, 0, 0, 0, 2]);
        }
        cast(game, spell, &[]);
        assert!(matches!(next(game), Decision::CastSpellOrPass { .. }));
    }
    assert_eq!(*state, replay);
    assert_eq!(state.state_hash(), replay.state_hash());
    let item = state.stack.last().unwrap();
    assert_eq!(item.source, spell);
    let spent = item.v4.mana_spent.0;
    assert_eq!(
        state.players[0].mana_pool,
        [0, 0, 0, 0, 0, remaining_colorless]
    );
    assert!(state.players[0].restricted_mana_pool.0.is_empty());

    let mut taps = Vec::new();
    let mut added = Vec::new();
    for event in state.engine.event_history.range_v2(start..) {
        match event {
            CommittedEvent::Tap { object } => taps.push(*object),
            CommittedEvent::ManaAdded { player, colors } => {
                assert_eq!(*player, P0);
                added.extend_from_slice(colors);
            }
            _ => {}
        }
    }
    assert_eq!(taps.len(), expected_taps.len());
    for land in expected_taps {
        assert!(taps.contains(land) && state.objects.get(*land).tapped);
    }

    let top = state.players[0].library[..usize::from(expected_spent)].to_vec();
    let mut restored: GameState =
        serde_json::from_slice(&serde_json::to_vec(state).unwrap()).unwrap();
    let prompt = settle(state);
    assert_eq!(settle(&mut replay), prompt);
    assert_eq!(settle(&mut restored), prompt);
    assert_eq!(*state, restored);
    let Some(Decision::ChooseEffectTargets {
        player: P0,
        source,
        selected_count: 0,
        min_targets: 2,
        max_targets: 2,
        legal_targets,
        can_finish: false,
    }) = prompt
    else {
        panic!("expected Memory Deluge's two-card selection");
    };
    assert_eq!(source, spell);
    assert_eq!(
        (spent, legal_targets.len()),
        (expected_spent, top.len()),
        "floated Mine {float_mine:?}"
    );
    assert!(top
        .iter()
        .all(|&id| legal_targets.contains(&Target::Object(id))));
    added.sort_by_key(|color| color.pool_index());
    let mut expected = expected_mana.to_vec();
    expected.sort_by_key(|color| color.pool_index());
    assert_eq!(added, expected);

    // Selecting the last card makes the observed look count matter. The
    // remaining cards go to the bottom in a deterministic random order.
    let last = *top.last().unwrap();
    for game in [&mut *state, &mut replay, &mut restored] {
        act(game, Action::ChooseEffectTarget(Target::Object(top[0])));
        act(game, Action::ChooseEffectTarget(Target::Object(last)));
        settled(game);
        assert_eq!(game.objects.get(spell).zone, Zone::Graveyard);
        assert!(game.players[0].hand.contains(&top[0]));
        assert!(game.players[0].hand.contains(&last));
    }
    assert_eq!(*state, replay);
    assert_eq!(*state, restored);
    assert_eq!(state.state_hash(), replay.state_hash());
    assert_eq!(state.state_hash(), restored.state_hash());
}

#[test]
fn deluge_looks_at_four_with_automatic_or_explicit_mine_payment() {
    for float in [true, false] {
        let (mut state, [tower, mine, plant]) = urza_lands(P0, false);
        state.objects.get_mut(tower).tapped = true;
        state.objects.get_mut(plant).tapped = true;
        check_deluge_payment(
            &mut state,
            float.then_some(mine),
            &[mine],
            &[ManaColor::C; 2],
            4,
            0,
        );
    }
}

#[test]
fn deluge_pays_three_generic_with_mine_and_mountain_under_sphere() {
    let (mut state, [tower, mine, plant]) = urza_lands(P0, false);
    state.objects.get_mut(tower).tapped = true;
    state.objects.get_mut(plant).tapped = true;
    put(&mut state, P1, "Sphere of Resistance", Zone::Battlefield);
    let mountain = put(&mut state, P0, "Mountain", Zone::Battlefield);
    check_deluge_payment(
        &mut state,
        None,
        &[mine, mountain],
        &[ManaColor::C, ManaColor::C, ManaColor::R],
        5,
        0,
    );
}

#[test]
fn deluge_spends_only_two_of_towers_three_mana() {
    let (mut state, [tower, mine, plant]) = urza_lands(P0, false);
    state.objects.get_mut(mine).tapped = true;
    state.objects.get_mut(plant).tapped = true;
    check_deluge_payment(&mut state, None, &[tower], &[ManaColor::C; 3], 4, 1);
}

#[test]
fn deluge_counts_one_from_an_unassembled_mine() {
    let mut state = game(P0);
    let mine = put(&mut state, P0, "Urza's Mine", Zone::Battlefield);
    let mountain = put(&mut state, P0, "Mountain", Zone::Battlefield);
    check_deluge_payment(
        &mut state,
        None,
        &[mine, mountain],
        &[ManaColor::C, ManaColor::R],
        4,
        0,
    );
}

#[cfg(feature = "popular-202612-fixtures")]
#[test]
fn deluge_spends_both_mine_units_and_keeps_the_unused_tablet_unit_restricted() {
    let (mut state, [tower, mine, plant]) = urza_lands(P0, false);
    state.objects.get_mut(tower).tapped = true;
    state.objects.get_mut(plant).tapped = true;
    let tablet = put(&mut state, P0, "Tablet of Discovery", Zone::Battlefield);
    put(&mut state, P1, "Sphere of Resistance", Zone::Battlefield);
    let spell = put(&mut state, P0, "Memory Deluge", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::U; 2], 0);
    cast(&mut state, spell, &[]);
    assert!(matches!(next(&mut state), Decision::CastSpellOrPass { .. }));
    assert!(state.objects.get(mine).tapped && state.objects.get(tablet).tapped);
    assert_eq!(state.stack.last().unwrap().v4.mana_spent.0, 5);
    assert_eq!(state.players[0].mana_pool, [0; 6]);
    let restricted = &state.players[0].restricted_mana_pool.0;
    assert_eq!(restricted.len(), 1);
    assert_eq!(restricted[0].source.object, tablet);
    assert_eq!(restricted[0].color, ManaColor::R);
    assert_eq!(
        restricted[0].restriction,
        mtg_kernel::card_def::ManaSpendRestrictionDef::InstantOrSorcerySpellV1
    );
    assert!(
        matches!(settle(&mut state), Some(Decision::ChooseEffectTargets { legal_targets, .. }) if legal_targets.len() == 5)
    );
}

fn gwenna_and_figure(mut state: GameState) -> (GameState, ObjectId, ObjectId) {
    let land = put(&mut state, P0, "Mountain", Zone::Battlefield);
    let growth = put(&mut state, P0, "Wild Growth", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::G], 0);
    cast(&mut state, growth, &[Target::Object(land)]);
    settled(&mut state);
    let figure = put(&mut state, P0, "Figure of Destiny", Zone::Battlefield);
    let gwenna = put(&mut state, P0, "Gwenna, Eyes of Gaea", Zone::Battlefield);
    state.players[0].mana_pool[ManaColor::G.pool_index()] = 253;
    act(&mut state, Action::ActivateAbility(gwenna, 14)); // GG
    assert_eq!(mana(&state, P0, ManaColor::G), 253);
    let restricted = &state.players[0].restricted_mana_pool.0;
    assert_eq!(restricted.len(), 2);
    assert!(restricted
        .iter()
        .all(|unit| unit.color == ManaColor::G && unit.source.object == gwenna));
    (state, land, figure)
}

#[test]
fn gwenna_mana_leaves_ordinary_room_for_wild_growth_during_an_activation() {
    let (state, land, figure) = gwenna_and_figure(game(P0));
    let restricted = &state.players[0].restricted_mana_pool.0;

    // The Mountain is the only source of {R/W}. The two green units from
    // Gwenna cannot pay that pip and stay in their separate pool.
    for green in [253, 254, 255] {
        let mut s = state.clone();
        s.players[0].mana_pool[ManaColor::G.pool_index()] = green;
        let Decision::CastSpellOrPass {
            activatable_abilities,
            ..
        } = next(&mut s)
        else {
            panic!("expected priority");
        };
        assert_eq!(activatable_abilities.contains(&(figure, 0)), green < 255);
        if green < 255 {
            act(&mut s, Action::ActivateAbility(figure, 0));
            settled(&mut s);
            assert_eq!(engine::effective_power(&s, figure), 2);
            assert!(s.objects.get(land).tapped);
            assert_eq!(s.players[0].mana_pool, [0, 0, 0, 0, green + 1, 0]);
        } else {
            assert!(!s.objects.get(land).tapped);
        }
        assert_eq!(&s.players[0].restricted_mana_pool.0, restricted);
    }
}

fn name_source(state: &mut GameState, actor: PlayerId, effect: &str, chosen: &str) -> ObjectId {
    if effect == "Petrified Hamlet" {
        return name_with_hamlet(state, actor, chosen);
    }
    let source = put(state, actor, effect, Zone::Hand);
    match effect {
        "Anointed Peacekeeper" => pool(state, actor, &[ManaColor::W], 2),
        "Disruptor Flute" | "Phyrexian Revoker" => pool(state, actor, &[], 2),
        "Pithing Needle" => pool(state, actor, &[], 1),
        _ => panic!("unexpected naming card {effect}"),
    }
    cast(state, source, &[]);
    if matches!(effect, "Pithing Needle" | "Phyrexian Revoker") {
        use mtg_kernel::eternal_lurrus_v1::{needle_name, needle_name_options};
        use mtg_kernel::eternal_vintage_e7b_v1::statics::revoker_name;
        let revoker = effect == "Phyrexian Revoker";
        assert!(matches!(
            settle(state),
            Some(Decision::ChooseEffectOption { player, .. }) if player == actor
        ));
        let named = card_id_by_name(chosen).unwrap();
        let option = needle_name_options(state, actor)
            .into_iter()
            .filter(|&id| {
                !revoker
                    || !CARD_DEFS[usize::from(id)].has_type(mtg_kernel::card_def::CardType::Land)
            })
            .position(|id| id == named)
            .unwrap();
        act(
            state,
            Action::ChooseEffectOption(u16::try_from(option).unwrap()),
        );
        settled(state);
        let actual = if revoker {
            revoker_name(state, source)
        } else {
            needle_name(state, source)
        };
        assert_eq!(actual, Some(named));
        return source;
    }
    let (group, name) = mtg_kernel::eternal_vintage_v1::nameable_definitions()
        .iter()
        .enumerate()
        .find_map(|(group, ids)| {
            ids.iter()
                .position(|&id| CARD_DEFS[usize::from(id)].object_name == chosen)
                .map(|name| (group, name))
        })
        .unwrap();
    for choice in [group, name] {
        assert!(matches!(
            settle(state),
            Some(Decision::ChooseEffectOption { player, .. }) if player == actor
        ));
        act(
            state,
            Action::ChooseEffectOption(u16::try_from(choice).unwrap()),
        );
    }
    settled(state);
    assert_eq!(state.objects.get(source).zone, Zone::Battlefield);
    source
}

#[test]
fn taxed_figure_spends_ordinary_green_only_when_wild_growth_needs_room() {
    let mut state = game(P0);
    name_source(&mut state, P0, "Anointed Peacekeeper", "Figure of Destiny");

    // The activation costs {2}{R/W}. At 254 green both restricted units
    // can pay the tax. At 255 use one ordinary green to fit the bonus.
    let (state, land, figure) = gwenna_and_figure(state);
    for (green, left) in [(254, 0), (255, 1)] {
        let mut s = state.clone();
        s.players[0].mana_pool[ManaColor::G.pool_index()] = green;
        assert!(matches!(
            next(&mut s),
            Decision::CastSpellOrPass { activatable_abilities, .. }
                if activatable_abilities.contains(&(figure, 0))
        ));
        act(&mut s, Action::ActivateAbility(figure, 0));
        settled(&mut s);
        assert_eq!(engine::effective_power(&s, figure), 2);
        assert!(s.objects.get(land).tapped);
        assert_eq!(s.players[0].mana_pool, [0, 0, 0, 0, 255, 0]);
        assert_eq!(
            s.players[0].restricted_mana_pool.0.as_slice(),
            &state.players[0].restricted_mana_pool.0[2 - left..]
        );
    }
}

#[test]
fn wide_mine_payment_preserves_growth_and_records_both_colorless_units() {
    let (mut state, [tower, mine, plant]) = urza_lands(P0, false);
    state.objects.get_mut(tower).tapped = true;
    state.objects.get_mut(plant).tapped = true;
    let growth = put(&mut state, P0, "Wild Growth", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::G], 0);
    cast(&mut state, growth, &[Target::Object(mine)]);
    settled(&mut state);
    put(&mut state, P1, "Sphere of Resistance", Zone::Battlefield);
    let quake = put(&mut state, P0, "Earthquake", Zone::Hand);
    // {255}{R} plus the tax needs all 254 floating colorless and both
    // Mine units. The mana trigger still adds one green during payment.
    pool(&mut state, P0, &[ManaColor::R], 254);
    let start = state.engine.event_history.len();
    cast(&mut state, quake, &[]);
    assert!(matches!(
        next(&mut state),
        Decision::ChooseEffectOption {
            option_count: 256,
            ..
        }
    ));
    act(&mut state, Action::ChooseEffectOption(255));
    assert!(matches!(next(&mut state), Decision::CastSpellOrPass { .. }));
    assert_eq!(state.stack.last().unwrap().v4.x_value, 255);
    let record = state
        .eternal_v1
        .as_ref()
        .unwrap()
        .vintage
        .cast_mana
        .iter()
        .find(|record| record.spell.object == quake)
        .unwrap();
    assert_eq!(record.total, 257);
    assert_eq!(state.players[0].mana_pool, [0, 0, 0, 0, 1, 0]);
    assert!(state.objects.get(mine).tapped);
    let mut added = Vec::new();
    for event in state.engine.event_history.range_v2(start..) {
        if let CommittedEvent::ManaAdded { player: P0, colors } = event {
            added.extend_from_slice(colors);
        }
    }
    assert_eq!(added, [ManaColor::C, ManaColor::C, ManaColor::G]);
}

/// An Urza's Saga whose chapter grants an Alpine Moon removed has only "{T}:
/// Add one mana of any color.": a {C} pip is not paid from it, a {R} pip is.
#[test]
fn urzas_saga_under_a_later_alpine_moon_pays_no_colorless_pip_both_seats() {
    for actor in [P0, P1] {
        let opponent = opponent_of(actor);
        let (mut state, saga) = saga_under_later_alpine_moon(actor);
        let seer = put(&mut state, actor, "Thought-Knot Seer", Zone::Hand);
        let bolt = put(&mut state, actor, "Lightning Bolt", Zone::Hand);
        pool(
            &mut state,
            actor,
            &[ManaColor::U, ManaColor::U, ManaColor::U],
            0,
        );
        assert!(!castable(&mut state, seer), "no {{C}}");
        cast(&mut state, bolt, &[Target::Player(opponent)]);
        settled(&mut state);
        assert!(state.objects.get(saga).tapped);
        assert_eq!(state.players[opponent.index()].life, 17);
    }
}

/// An Urza's Saga that reached no chapter is, under Blood Moon, a Mountain
/// that taps for {R}: it pays for Lightning Bolt.
#[test]
fn urzas_saga_without_chapters_under_blood_moon_pays_red_both_seats() {
    for actor in [P0, P1] {
        let opponent = opponent_of(actor);
        let (mut state, saga) = saga_without_chapters_under_blood_moon(actor);
        let bolt = put(&mut state, actor, "Lightning Bolt", Zone::Hand);
        cast(&mut state, bolt, &[Target::Player(opponent)]);
        settled(&mut state);
        assert!(state.objects.get(saga).tapped);
        assert_eq!(state.players[opponent.index()].life, 17);
    }
}

/// Spreading Seas: "Enchanted land is an Island." A Volcanic Island it
/// enchants pays {U} and not {R}.
#[test]
fn a_dual_land_under_spreading_seas_pays_only_blue_both_seats() {
    for actor in [P0, P1] {
        let (mut state, volcanic) = volcanic_under_spreading_seas(actor);
        let bolt = put(&mut state, actor, "Lightning Bolt", Zone::Hand);
        let brainstorm = put(&mut state, actor, "Brainstorm", Zone::Hand);
        assert!(!castable(&mut state, bolt), "no {{R}}");
        cast(&mut state, brainstorm, &[]);
        settled_choosing_first(&mut state);
        assert!(state.objects.get(volcanic).tapped);
    }
}

#[test]
fn mountain_sacrifices_use_the_current_land_subtype_both_seats() {
    for actor in [P0, P1] {
        for (spell_name, zone) in [("Fireblast", Zone::Hand), ("Lava Dart", Zone::Graveyard)] {
            for moon in [false, true] {
                let (mut state, _) = urza_lands(actor, moon);
                let spell = put(&mut state, actor, spell_name, zone);
                assert_eq!(
                    castable(&mut state, spell),
                    moon,
                    "{spell_name}: Blood Moon {moon}"
                );
            }

            let (mut plain, _) = plain_volcanic(actor);
            if spell_name == "Fireblast" {
                put(&mut plain, actor, "Mountain", Zone::Battlefield);
            }
            let spell = put(&mut plain, actor, spell_name, zone);
            assert!(
                castable(&mut plain, spell),
                "{spell_name}: unenchanted Volcanic Island"
            );

            let (mut state, _) = volcanic_under_spreading_seas(actor);
            if spell_name == "Fireblast" {
                put(&mut state, actor, "Mountain", Zone::Battlefield);
            }
            let spell = put(&mut state, actor, spell_name, zone);
            assert!(
                !castable(&mut state, spell),
                "{spell_name}: the enchanted Volcanic Island lost Mountain"
            );
        }
    }
}

/// A land an Alpine Moon names has "{T}: Add one mana of any color." only: an
/// Urza's Tower it names is planned for one mana of any color, not for its
/// printed three {C}.
#[test]
fn a_land_alpine_moon_names_is_planned_for_one_mana_of_any_color_both_seats() {
    for actor in [P0, P1] {
        let (state, [tower, _, _]) = urza_lands_under_alpine_moon(actor);
        let source = planned(&state, actor, tower).expect("the Tower is a source");
        assert_eq!(source.yield_per_tap, 1);
        assert_eq!(
            sorted(&source.choices),
            vec![
                ManaColor::W,
                ManaColor::U,
                ManaColor::B,
                ManaColor::R,
                ManaColor::G
            ]
        );
    }
}

/// In every scenario of this module the planner and tapping by hand agree:
/// each color the planner lists for an untapped source is one tapping it by
/// hand adds, in the amount it plans, and each color tapping an untapped
/// permanent by hand adds is one the planner lists for it.
#[test]
fn the_planner_lists_exactly_what_tapping_by_hand_adds_both_seats() {
    for actor in [P0, P1] {
        let states = [
            volcanic_under_blood_moon(actor).0,
            volcanic_under_harbinger(actor).0,
            volcanic_under_spreading_seas(actor).0,
            urza_lands(actor, false).0,
            urza_lands(actor, true).0,
            urza_lands_under_alpine_moon(actor).0,
            saga_under_later_alpine_moon(actor).0,
            saga_without_chapters_under_blood_moon(actor).0,
            volcanic_with_urborg_and_yavimaya(actor).0,
            plain_volcanic(actor).0,
            volcanic_with_growth_under(actor, "Blood Moon").0,
            volcanic_with_growth_under(actor, "Spreading Seas").0,
            tower_named_by_hamlet_under_spreading_seas(actor).0,
            volcanic_under_spreading_seas_then_compass(actor).0,
            volcanic_under_compass_then_spreading_seas(actor).0,
            volcanic_under_spreading_seas_with_urborg(actor, true).0,
            volcanic_under_spreading_seas_with_urborg(actor, false).0,
        ];
        // Under Dress Down a Dryad Arbor with a later land type has no mana
        // source to plan, so these scenarios may list none.
        let without_sources = [
            dryad_arbor_under_dress_down_then(actor, "Yavimaya, Cradle of Growth").0,
            dryad_arbor_under_dress_down_then(actor, "Navigator's Compass").0,
            dryad_arbor_under_dress_down_then(actor, "Abundant Growth").0,
        ];
        let scenarios = states
            .into_iter()
            .map(|state| (state, true))
            .chain(without_sources.into_iter().map(|state| (state, false)));
        for (scenario, (mut state, has_sources)) in scenarios.enumerate() {
            next(&mut state);
            let sources = mana::gather_sources(actor, &state);
            assert!(!has_sources || !sources.is_empty(), "scenario {scenario}");
            for source in &sources {
                for &color in &source.choices {
                    assert_eq!(
                        tapped_for(&state, source.id, color),
                        Some(source.yield_per_tap),
                        "scenario {scenario}: {} for {color:?}",
                        state.objects.get(source.id).name
                    );
                }
            }
            for &permanent in &state.players[actor.index()].battlefield {
                if state.objects.get(permanent).tapped {
                    continue;
                }
                for color in COLORS {
                    let Some(amount) = tapped_for(&state, permanent, color) else {
                        continue;
                    };
                    let source = sources.iter().find(|source| source.id == permanent);
                    assert!(
                        source.is_some_and(|source| {
                            source.choices.contains(&color) && source.yield_per_tap == amount
                        }),
                        "scenario {scenario}: {} taps for {amount} {color:?}, planned {source:?}",
                        state.objects.get(permanent).name
                    );
                }
            }
        }
    }
}

/// The colors tapping `source` by hand adds, in WUBRG then {C} order.
fn tapped_colors(state: &GameState, source: ObjectId) -> Vec<ManaColor> {
    COLORS
        .into_iter()
        .filter(|&color| tapped_for(state, source, color).is_some())
        .collect()
}

/// The colors the planner lists for `source`, in WUBRG then {C} order.
fn planned_colors(state: &GameState, player: PlayerId, source: ObjectId) -> Vec<ManaColor> {
    planned(state, player, source).map_or_else(Vec::new, |planned| sorted(&planned.choices))
}

/// Asserts that tapping `source` by hand and the planner both offer exactly
/// `expected`.
fn assert_offers(state: &mut GameState, source: ObjectId, expected: &[ManaColor], what: &str) {
    next(state);
    let player = state.priority_player;
    assert_eq!(tapped_colors(state, source), expected, "{what}: by hand");
    assert_eq!(
        planned_colors(state, player, source),
        expected,
        "{what}: planner"
    );
}

// ---- Grants beside a removal of printed abilities -------------------------------------

/// `actor`'s Volcanic Island enchanted by `actor`'s Abundant Growth, then
/// `setter` (Blood Moon, or Spreading Seas on the Volcanic Island).
fn volcanic_with_growth_under(actor: PlayerId, setter: &str) -> (GameState, ObjectId) {
    let mut state = game(actor);
    let volcanic = put(&mut state, actor, "Volcanic Island", Zone::Battlefield);
    let growth = put(&mut state, actor, "Abundant Growth", Zone::Hand);
    pool(&mut state, actor, &[ManaColor::G], 0);
    cast(&mut state, growth, &[Target::Object(volcanic)]);
    settled(&mut state);
    assert_eq!(state.objects.get(growth).zone, Zone::Battlefield);
    if setter == "Blood Moon" {
        cast_from_pool(&mut state, actor, setter, &[ManaColor::R], 2, &[]);
    } else {
        cast_from_pool(
            &mut state,
            actor,
            setter,
            &[ManaColor::U],
            1,
            &[Target::Object(volcanic)],
        );
    }
    assert!(!state.objects.get(volcanic).tapped);
    (state, volcanic)
}

/// Play through the entry choice, then leave Hamlet tapped so only the
/// named land can fund the next spell.
fn name_with_hamlet(state: &mut GameState, actor: PlayerId, name: &str) -> ObjectId {
    let hamlet = put(state, actor, "Petrified Hamlet", Zone::Hand);
    act(state, Action::PlayLand(hamlet));
    let named = card_id_by_name(name).unwrap();
    let option = mtg_kernel::eternal_legacy_e5b_v1::hamlet_name_options()
        .iter()
        .position(|&card_def| card_def == named)
        .unwrap();
    match settle(state) {
        Some(Decision::ChooseEffectOption { source, .. }) => {
            assert_eq!(source, hamlet);
            act(
                state,
                Action::ChooseEffectOption(u16::try_from(option).unwrap()),
            );
        }
        other => panic!("expected the name choice, got {other:?}"),
    }
    settled(state);
    assert_eq!(
        mtg_kernel::eternal_legacy_e5b_v1::hamlet_name(state, hamlet),
        Some(named)
    );
    state.objects.get_mut(hamlet).tapped = true;
    hamlet
}

/// Spreading Seas removes Tower's printed tap while Hamlet's grant survives.
fn tower_named_by_hamlet_under_spreading_seas(actor: PlayerId) -> (GameState, ObjectId) {
    let mut state = game(actor);
    let tower = put(&mut state, actor, "Urza's Tower", Zone::Battlefield);
    name_with_hamlet(&mut state, actor, "Urza's Tower");
    cast_from_pool(
        &mut state,
        actor,
        "Spreading Seas",
        &[ManaColor::U],
        1,
        &[Target::Object(tower)],
    );
    assert!(!state.objects.get(tower).tapped);
    (state, tower)
}

/// Activates `actor`'s new Navigator's Compass on `land`, choosing Mountain.
fn compass_makes_a_mountain(state: &mut GameState, actor: PlayerId, land: ObjectId) {
    compass_adds(state, actor, land, 3);
}

/// Activates `actor`'s new Navigator's Compass on `land`, choosing land type
/// option `option` (Plains, Island, Swamp, Mountain, Forest).
fn compass_adds(state: &mut GameState, actor: PlayerId, land: ObjectId, option: u16) {
    let compass = put(state, actor, "Navigator's Compass", Zone::Battlefield);
    next(state);
    act(state, Action::ActivateAbility(compass, 0));
    match next(state) {
        Decision::ChooseTargets { legal_targets, .. } => {
            assert!(legal_targets.contains(&Target::Object(land)));
            act(state, Action::ChooseTarget(Target::Object(land)));
        }
        other => panic!("expected targets, got {other:?}"),
    }
    match settle(state) {
        Some(Decision::ChooseEffectOption { source, .. }) => {
            assert_eq!(source, compass);
            act(state, Action::ChooseEffectOption(option));
        }
        other => panic!("expected the land type choice, got {other:?}"),
    }
    settled(state);
}

/// `actor`'s Volcanic Island under `actor`'s Spreading Seas, then made a
/// Mountain in addition by `actor`'s Navigator's Compass.
fn volcanic_under_spreading_seas_then_compass(actor: PlayerId) -> (GameState, ObjectId) {
    let (mut state, volcanic) = volcanic_under_spreading_seas(actor);
    compass_makes_a_mountain(&mut state, actor, volcanic);
    (state, volcanic)
}

/// `actor`'s Volcanic Island made a Mountain in addition by `actor`'s
/// Navigator's Compass, then enchanted by `actor`'s Spreading Seas.
fn volcanic_under_compass_then_spreading_seas(actor: PlayerId) -> (GameState, ObjectId) {
    let mut state = game(actor);
    let volcanic = put(&mut state, actor, "Volcanic Island", Zone::Battlefield);
    compass_makes_a_mountain(&mut state, actor, volcanic);
    cast_from_pool(
        &mut state,
        actor,
        "Spreading Seas",
        &[ManaColor::U],
        1,
        &[Target::Object(volcanic)],
    );
    (state, volcanic)
}

/// `actor`'s Volcanic Island under `actor`'s Spreading Seas, with `actor`'s
/// Urborg, Tomb of Yawgmoth entering after the Seas when `urborg_later`, or
/// on the battlefield before it.
fn volcanic_under_spreading_seas_with_urborg(
    actor: PlayerId,
    urborg_later: bool,
) -> (GameState, ObjectId) {
    let mut state = game(actor);
    let volcanic = put(&mut state, actor, "Volcanic Island", Zone::Battlefield);
    let urborg = put(&mut state, actor, "Urborg, Tomb of Yawgmoth", Zone::Hand);
    if !urborg_later {
        event::propose_and_commit(
            &mut state,
            ProposedEvent::zone_change(urborg, Zone::Battlefield),
        );
        settled(&mut state);
    }
    cast_from_pool(
        &mut state,
        actor,
        "Spreading Seas",
        &[ManaColor::U],
        1,
        &[Target::Object(volcanic)],
    );
    if urborg_later {
        event::propose_and_commit(
            &mut state,
            ProposedEvent::zone_change(urborg, Zone::Battlefield),
        );
        settled(&mut state);
    }
    assert_eq!(state.objects.get(urborg).zone, Zone::Battlefield);
    (state, volcanic)
}

const WUBRG: [ManaColor; 5] = [
    ManaColor::W,
    ManaColor::U,
    ManaColor::B,
    ManaColor::R,
    ManaColor::G,
];

/// Abundant Growth's grant survives a land-type setter (305.7): a Volcanic
/// Island with it taps for any color under Blood Moon or Spreading Seas, by
/// hand and in the planner, and pays for Brainstorm under Blood Moon.
#[test]
fn abundant_growth_keeps_any_color_under_a_land_type_setter_both_seats() {
    for actor in [P0, P1] {
        for setter in ["Blood Moon", "Spreading Seas"] {
            let (mut state, volcanic) = volcanic_with_growth_under(actor, setter);
            assert_offers(&mut state, volcanic, &WUBRG, setter);
        }
        let (mut state, volcanic) = volcanic_with_growth_under(actor, "Blood Moon");
        let brainstorm = put(&mut state, actor, "Brainstorm", Zone::Hand);
        cast(&mut state, brainstorm, &[]);
        settled_choosing_first(&mut state);
        assert!(state.objects.get(volcanic).tapped);
        assert_eq!(state.objects.get(brainstorm).zone, Zone::Graveyard);
    }
}

// ---- Contamination changes the land's production, not triggered mana -----------------

fn tap_events(state: &mut GameState, action: Action) -> Vec<CommittedEvent> {
    next(state);
    let start = state.engine.event_history.len();
    act(state, action);
    state
        .engine
        .event_history
        .range_v2(start..)
        .iter()
        .cloned()
        .collect()
}

fn added(player: PlayerId, color: ManaColor) -> CommittedEvent {
    CommittedEvent::ManaAdded {
        player,
        colors: vec![color],
    }
}

/// Compare the same tap on either side of Contamination. The unfiltered
/// history also protects the existing order and grouping in Cube games.
fn check_forest_bonus(mut state: GameState, actor: PlayerId, land: ObjectId, bonus: ManaColor) {
    use mtg_kernel::state::{AbilityKindV4, AbilityUseV4};

    pool(&mut state, actor, &[ManaColor::W], 2);
    for contaminated in [false, true] {
        if contaminated {
            put(
                &mut state,
                actor.opponent(),
                "Contamination",
                Zone::Battlefield,
            );
        }
        let first = if contaminated {
            ManaColor::B
        } else {
            ManaColor::G
        };
        let mut manual = state.clone();
        let events = tap_events(&mut manual, Action::ActivateManaAbility(land));
        assert_eq!(
            events,
            [
                CommittedEvent::Tap { object: land },
                added(actor, first),
                added(actor, bonus),
            ]
        );
        assert!(manual.stack.is_empty());
        let object = manual.objects.get(land);
        assert!(object.tapped);
        assert_eq!(
            object.v4.ability_uses_this_turn,
            [AbilityUseV4 {
                ability_kind: AbilityKindV4::Mana,
                ability_index: 0,
                uses: 1,
            }]
        );
        let mut expected = state.players[actor.index()].mana_pool;
        expected[first.pool_index()] += 1;
        expected[bonus.pool_index()] += 1;
        assert_eq!(manual.players[actor.index()].mana_pool, expected);
        assert!(manual.players[actor.index()]
            .restricted_mana_pool
            .is_empty());
        if contaminated {
            // The planner must spend exactly the land's black and leave
            // the same bonus as an explicit tap, even if both are black.
            for game in [&mut state, &mut manual] {
                let spell = put(game, actor, "Dark Ritual", Zone::Hand);
                cast(game, spell, &[]);
                next(game);
                assert_eq!(game.stack.last().unwrap().source, spell);
                assert!(game.objects.get(land).tapped);
                assert!(game.players[actor.index()].restricted_mana_pool.is_empty());
            }
            expected[first.pool_index()] -= 1;
            assert_eq!(state.players[actor.index()].mana_pool, expected);
            assert_eq!(manual.players[actor.index()].mana_pool, expected);
        }
    }
}

#[test]
fn contamination_preserves_nissas_forest_mana_and_cubs_creature_land_mana() {
    for actor in [P0, P1] {
        let mut state = game(actor);
        cast_from_pool(
            &mut state,
            actor,
            "Nissa, Who Shakes the World",
            &[ManaColor::G; 2],
            3,
            &[],
        );
        let forest = put(&mut state, actor, "Forest", Zone::Battlefield);
        check_forest_bonus(state, actor, forest, ManaColor::G);

        let mut state = game(actor);
        put(&mut state, actor, "Badgermole Cub", Zone::Battlefield);
        let arbor = put(&mut state, actor, "Dryad Arbor", Zone::Battlefield);
        check_forest_bonus(state, actor, arbor, ManaColor::G);
    }
}

fn enchant_with_growth(state: &mut GameState, actor: PlayerId, land: ObjectId) {
    cast_from_pool(
        state,
        actor,
        "Wild Growth",
        &[ManaColor::G],
        0,
        &[Target::Object(land)],
    );
}

fn enchant_with_sprawl(state: &mut GameState, actor: PlayerId, land: ObjectId, color: ManaColor) {
    let aura = put(state, actor, "Utopia Sprawl", Zone::Hand);
    pool(state, actor, &[ManaColor::G], 0);
    cast(state, aura, &[Target::Object(land)]);
    assert!(matches!(
        settle(state),
        Some(Decision::ChooseEffectOption { .. })
    ));
    let option = COLORS.iter().position(|&c| c == color).unwrap();
    act(
        state,
        Action::ChooseEffectOption(u16::try_from(option).unwrap()),
    );
    settled(state);
    assert_eq!(state.objects.get(aura).v4.chosen_color, Some(color));
}

#[test]
fn contamination_preserves_wild_growth_and_each_chosen_sprawl_color() {
    for actor in [P0, P1] {
        let mut state = game(actor);
        let forest = put(&mut state, actor, "Forest", Zone::Battlefield);
        enchant_with_growth(&mut state, actor, forest);
        check_forest_bonus(state, actor, forest, ManaColor::G);
        for &color in &COLORS[..5] {
            let mut state = game(actor);
            let forest = put(&mut state, actor, "Forest", Zone::Battlefield);
            enchant_with_sprawl(&mut state, actor, forest, color);
            check_forest_bonus(state, actor, forest, color);
        }
    }
}

#[test]
fn contamination_keeps_stacked_triggers_after_reload_and_checks_their_combined_capacity() {
    for actor in [P0, P1] {
        let mut state = game(actor);
        let forest = put(&mut state, actor, "Forest", Zone::Battlefield);
        enchant_with_growth(&mut state, actor, forest);
        enchant_with_sprawl(&mut state, actor, forest, ManaColor::B);
        put(&mut state, actor, "Contamination", Zone::Battlefield);
        let black = ManaColor::B.pool_index();
        let green = ManaColor::G.pool_index();
        state.players[actor.index()].mana_pool[black] = 253;
        state.players[actor.index()].mana_pool[green] = 254;
        for index in [black, green] {
            let mut full = state.clone();
            full.players[actor.index()].mana_pool[index] += 1;
            let Decision::CastSpellOrPass { mana_abilities, .. } = next(&mut full) else {
                panic!("expected priority");
            };
            assert!(!mana_abilities.contains(&forest));
            let before = full.players[actor.index()].mana_pool;
            let start = full.engine.event_history.len();
            assert!(engine::step(&mut full, Action::ActivateManaAbility(forest)).is_err());
            assert!(!full.objects.get(forest).tapped);
            assert_eq!(full.players[actor.index()].mana_pool, before);
            assert_eq!(full.engine.event_history.len(), start);
        }
        next(&mut state);
        let mut loaded: GameState =
            serde_json::from_slice(&serde_json::to_vec(&state).unwrap()).unwrap();
        for game in [&mut state, &mut loaded] {
            assert_eq!(
                tap_events(game, Action::ActivateManaAbility(forest)),
                [
                    CommittedEvent::Tap { object: forest },
                    added(actor, ManaColor::B),
                    added(actor, ManaColor::G),
                    added(actor, ManaColor::B),
                ]
            );
            assert_eq!(
                game.players[actor.index()].mana_pool,
                [0, 0, 255, 0, 255, 0]
            );
        }
        assert_eq!(state.state_hash(), loaded.state_hash());
    }
}

#[test]
fn contamination_keeps_tomb_damage_between_the_lands_mana_and_wild_growth() {
    for actor in [P0, P1] {
        for sphere in [false, true] {
            let mut state = game(actor);
            let tomb = put(&mut state, actor, "Ancient Tomb", Zone::Battlefield);
            enchant_with_growth(&mut state, actor, tomb);
            put(
                &mut state,
                actor.opponent(),
                "Contamination",
                Zone::Battlefield,
            );
            if sphere {
                put(
                    &mut state,
                    actor.opponent(),
                    "Damping Sphere",
                    Zone::Battlefield,
                );
            }
            // Neither Tomb's two colorless nor Sphere's one enters the pool.
            pool(&mut state, actor, &[], 255);
            assert_eq!(
                tap_events(&mut state, Action::ActivateManaAbility(tomb)),
                [
                    CommittedEvent::Tap { object: tomb },
                    added(actor, ManaColor::B),
                    CommittedEvent::Damage {
                        source: tomb,
                        target: Target::Player(actor),
                        amount: 2
                    },
                    added(actor, ManaColor::G),
                ]
            );
            assert_eq!(state.players[actor.index()].life, 18);
            assert_eq!(state.players[actor.index()].mana_pool, [0, 0, 1, 0, 1, 255]);
        }
    }
}

#[test]
fn contamination_restricts_only_the_mana_from_workshop() {
    for actor in [P0, P1] {
        let mut state = game(actor);
        let land = put(&mut state, actor, "Mishra's Workshop", Zone::Battlefield);
        enchant_with_growth(&mut state, actor, land);
        put(
            &mut state,
            actor.opponent(),
            "Contamination",
            Zone::Battlefield,
        );
        for floating in [0, 2] {
            let mut game = state.clone();
            game.players[actor.index()].mana_pool[ManaColor::B.pool_index()] = floating;
            assert_eq!(
                tap_events(&mut game, Action::ActivateManaAbility(land)),
                [
                    CommittedEvent::Tap { object: land },
                    added(actor, ManaColor::B),
                    added(actor, ManaColor::G),
                ]
            );
            let seat = &game.players[actor.index()];
            assert_eq!(seat.mana_pool, [0, 0, floating, 0, 1, 0]);
            let restricted = &seat.restricted_mana_pool.0;
            assert_eq!(restricted.len(), 1);
            assert_eq!(restricted[0].source.object, land);
            assert_eq!(restricted[0].color, ManaColor::B);
            assert_eq!(
                restricted[0].restriction,
                mtg_kernel::card_def::ManaSpendRestrictionDef::ArtifactSpellV1
            );
            let ritual = put(&mut game, actor, "Dark Ritual", Zone::Hand);
            assert_eq!(castable(&mut game, ritual), floating != 0);
        }
    }
}

#[test]
fn contamination_keeps_the_hamlet_grant_separate_from_printed_costs() {
    for actor in [P0, P1] {
        for (name, separate) in [("Eumidian Hatchery", false), ("Ancient Tomb", true)] {
            let mut state = game(actor);
            name_with_hamlet(&mut state, actor, name);
            let land = put(&mut state, actor, name, Zone::Battlefield);
            enchant_with_growth(&mut state, actor, land);
            put(
                &mut state,
                actor.opponent(),
                "Contamination",
                Zone::Battlefield,
            );
            let grant = if separate {
                Action::ActivateLandTypeManaV1(land, ManaColor::B)
            } else {
                Action::ActivateManaAbility(land)
            };
            assert_eq!(
                tap_events(&mut state, grant),
                [
                    CommittedEvent::Tap { object: land },
                    added(actor, ManaColor::B),
                    added(actor, ManaColor::G),
                ]
            );
            assert_eq!(state.players[actor.index()].life, 20);
            assert_eq!(state.players[actor.index()].mana_pool, [0, 0, 1, 0, 1, 0]);
            assert_eq!(
                mtg_kernel::eternal_legacy_e9a_v1::statics::hatchling_counters(&state, land),
                0
            );
            assert!(state.objects.get(land).v4.ability_uses_this_turn.is_empty());
        }
    }
}

#[test]
fn contamination_replaces_tron_but_does_not_create_mana_for_empty_lands() {
    for actor in [P0, P1] {
        let (mut state, [tower, _, _]) = urza_lands(actor, false);
        enchant_with_growth(&mut state, actor, tower);
        put(&mut state, actor, "Contamination", Zone::Battlefield);
        assert_eq!(
            tap_events(&mut state, Action::ActivateManaAbility(tower)),
            [
                CommittedEvent::Tap { object: tower },
                added(actor, ManaColor::B),
                added(actor, ManaColor::G),
            ]
        );
        assert_eq!(state.players[actor.index()].mana_pool, [0, 0, 1, 0, 1, 0]);

        for name in ["Gaea's Cradle", "Tolarian Academy"] {
            let mut state = game(actor);
            let land = put(&mut state, actor, name, Zone::Battlefield);
            enchant_with_growth(&mut state, actor, land);
            put(&mut state, actor, "Contamination", Zone::Battlefield);
            for initial in [[0; 6], [0, 0, 255, 0, 255, 0]] {
                let mut game = state.clone();
                game.players[actor.index()].mana_pool = initial;
                assert_eq!(
                    tap_events(&mut game, Action::ActivateManaAbility(land)),
                    [CommittedEvent::Tap { object: land }]
                );
                assert_eq!(game.players[actor.index()].mana_pool, initial);
            }
        }
    }
}

fn reload_mana_game(state: &GameState) -> GameState {
    let loaded: GameState = serde_json::from_slice(&serde_json::to_vec(state).unwrap()).unwrap();
    assert_eq!(state.state_hash(), loaded.state_hash());
    loaded
}

fn reject_tap(state: &GameState, action: Action) {
    let mut rejected = state.clone();
    next(&mut rejected);
    let before = rejected.state_hash();
    let start = rejected.engine.event_history.len();
    assert!(engine::step(&mut rejected, action).is_err());
    assert_eq!(rejected.engine.event_history.len(), start);
    assert_eq!(rejected.state_hash(), before);
}

fn first_ability_offered(state: &mut GameState, source: ObjectId) -> bool {
    let Decision::CastSpellOrPass {
        activatable_abilities,
        ..
    } = next(state)
    else {
        panic!("expected priority");
    };
    activatable_abilities.contains(&(source, 0))
}

fn check_arena_mana(
    state: &GameState,
    actor: PlayerId,
    arena: ObjectId,
    color: ManaColor,
    count: usize,
) {
    let land = state.objects.get(arena);
    assert!(land.tapped && land.v4.skip_next_untap);
    assert_eq!(state.priority_player, actor);
    assert!(state.stack.is_empty());
    let units = &state.players[actor.index()].restricted_mana_pool.0;
    assert_eq!(units.len(), count);
    for unit in units {
        assert_eq!(unit.color, color);
        assert_eq!(unit.source.object, arena);
        assert_eq!(unit.source.zone_change_count, land.zone_change_count);
        assert_eq!(unit.source_card_def, land.card_def);
        assert_eq!(
            unit.restriction,
            mtg_kernel::card_def::ManaSpendRestrictionDef::Unrestricted
        );
    }
}

#[test]
fn arena_replaces_only_its_own_mana_and_keeps_both_taps_distinct_after_reload() {
    use ManaColor::{B, C, G, R, U};
    for actor in [P0, P1] {
        for (sphere, contamination, plain, exerted, count) in [
            (false, false, R, R, 2),
            (true, false, R, C, 1),
            (false, true, B, B, 1),
            (true, true, B, B, 1),
        ] {
            let mut state = game(actor);
            let arena = put(&mut state, actor, "Arena of Glory", Zone::Battlefield);
            enchant_with_growth(&mut state, actor, arena);
            if sphere {
                put(
                    &mut state,
                    actor.opponent(),
                    "Damping Sphere",
                    Zone::Battlefield,
                );
            }
            if contamination {
                put(
                    &mut state,
                    actor.opponent(),
                    "Contamination",
                    Zone::Battlefield,
                );
            }
            pool(&mut state, actor, &[U, R], 0);
            assert!(first_ability_offered(&mut state, arena));
            let mut ordinary = state.clone();
            assert_eq!(
                tap_events(&mut ordinary, Action::ActivateManaAbility(arena)),
                [
                    CommittedEvent::Tap { object: arena },
                    added(actor, plain),
                    added(actor, G)
                ]
            );
            assert!(!ordinary.objects.get(arena).v4.skip_next_untap);
            assert!(ordinary.players[actor.index()]
                .restricted_mana_pool
                .0
                .is_empty());

            let mut loaded = reload_mana_game(&state);
            for game in [&mut state, &mut loaded] {
                assert_eq!(
                    tap_events(game, Action::ActivateAbility(arena, 0)),
                    [CommittedEvent::Tap { object: arena }, added(actor, G)]
                );
                assert_eq!(game.players[actor.index()].mana_pool, [0, 1, 0, 0, 1, 0]);
                check_arena_mana(game, actor, arena, exerted, count);
            }
            assert_eq!(loaded.state_hash(), state.state_hash());
            check_arena_mana(&reload_mana_game(&loaded), actor, arena, exerted, count);
        }
    }
}

#[test]
fn a_creature_paid_with_replaced_arena_mana_gets_haste_but_growth_cannot_grant_it() {
    for actor in [P0, P1] {
        for (effect, color) in [
            ("Damping Sphere", ManaColor::C),
            ("Contamination", ManaColor::B),
        ] {
            let mut state = game(actor);
            let arena = put(&mut state, actor, "Arena of Glory", Zone::Battlefield);
            let mite = put(&mut state, actor, "Haywire Mite", Zone::Hand);
            put(&mut state, actor.opponent(), effect, Zone::Battlefield);
            pool(&mut state, actor, &[ManaColor::R], 0);
            act(&mut state, Action::ActivateAbility(arena, 0));
            let mut loaded = reload_mana_game(&state);
            check_arena_mana(&loaded, actor, arena, color, 1);
            cast(&mut loaded, mite, &[]);
            settled(&mut loaded);
            assert_eq!(loaded.objects.get(mite).zone, Zone::Battlefield);
            assert!(engine::has_effective_keyword(
                &loaded,
                mite,
                Keywords::HASTE
            ));
            assert!(loaded.players[actor.index()]
                .restricted_mana_pool
                .0
                .is_empty());
        }

        let mut state = game(actor);
        let arena = put(&mut state, actor, "Arena of Glory", Zone::Battlefield);
        enchant_with_growth(&mut state, actor, arena);
        put(
            &mut state,
            actor.opponent(),
            "Contamination",
            Zone::Battlefield,
        );
        let elves = put(&mut state, actor, "Llanowar Elves", Zone::Hand);
        pool(&mut state, actor, &[ManaColor::R], 0);
        act(&mut state, Action::ActivateAbility(arena, 0));
        cast(&mut state, elves, &[]);
        settled(&mut state);
        assert_eq!(state.objects.get(elves).zone, Zone::Battlefield);
        assert!(!engine::has_effective_keyword(
            &state,
            elves,
            Keywords::HASTE
        ));
        check_arena_mana(&state, actor, arena, ManaColor::B, 1);
    }
}

#[test]
fn arena_excludes_its_own_tap_ignores_peacekeeper_and_skips_exactly_one_untap() {
    for actor in [P0, P1] {
        let mut state = game(actor);
        name_source(&mut state, actor, "Anointed Peacekeeper", "Arena of Glory");
        let arena = put(&mut state, actor, "Arena of Glory", Zone::Battlefield);
        let exert = Action::ActivateAbility(arena, 0);
        assert!(!first_ability_offered(&mut state, arena));
        reject_tap(&state, exert.clone());
        let mountain = put(&mut state, actor, "Mountain", Zone::Battlefield);
        assert!(first_ability_offered(&mut state, arena));
        act(&mut state, exert);
        assert!(state.objects.get(mountain).tapped);
        check_arena_mana(&state, actor, arena, ManaColor::R, 2);
        let mut loaded = reload_mana_game(&state);
        for skipped in [true, false] {
            pass_until(&mut loaded, |s| {
                s.active_player != actor && s.step == Step::Main1
            });
            pass_until(&mut loaded, |s| {
                s.active_player == actor && s.step == Step::Main1
            });
            assert_eq!(loaded.objects.get(arena).tapped, skipped);
            assert!(!loaded.objects.get(arena).v4.skip_next_untap);
            assert!(!loaded.objects.get(mountain).tapped);
        }
    }
}

// Stop after untap, before a Saga can gain its next chapter ability.
fn next_own_upkeep(state: &mut GameState, actor: PlayerId) {
    pass_until(state, |s| {
        s.active_player != actor && s.step == Step::Upkeep
    });
    pass_until(state, |s| {
        s.active_player == actor && s.step == Step::Upkeep
    });
}

fn check_web_untap(state: &mut GameState, actor: PlayerId, land: ObjectId, held: bool) {
    assert!(state.objects.get(land).tapped);
    let mut loaded = reload_mana_game(state);
    for game in [&mut *state, &mut loaded] {
        next_own_upkeep(game, actor);
        assert_eq!(game.objects.get(land).zone, Zone::Battlefield);
        assert_eq!(game.objects.get(land).tapped, held);
    }
    assert_eq!(state.state_hash(), loaded.state_hash());
}

#[test]
fn tsabos_web_checks_the_longbow_grant_even_while_the_land_is_tapped() {
    for actor in [P0, P1] {
        let mut state = game(actor);
        let arbor = put(&mut state, actor, "Dryad Arbor", Zone::Battlefield);
        let web = put(
            &mut state,
            actor.opponent(),
            "Tsabo's Web",
            Zone::Battlefield,
        );
        let mut bare = state.clone();
        act(&mut bare, Action::ActivateManaAbility(arbor));
        check_web_untap(&mut bare, actor, arbor, false);

        let bow = equip_longbow(&mut state, actor, arbor);
        assert_eq!(saga_slots(&mut state, arbor), [0]);
        act(&mut state, Action::ActivateManaAbility(arbor));
        assert!(saga_slots(&mut state, arbor).is_empty());
        let mut no_web = state.clone();
        event::propose_and_commit(
            &mut no_web,
            ProposedEvent::zone_change(web, Zone::Graveyard),
        );
        check_web_untap(&mut no_web, actor, arbor, false);

        // Alpine Moon removes the earlier ability without detaching the Bow.
        let mut stripped = state.clone();
        alpine_moon_naming(&mut stripped, actor.opponent(), "Dryad Arbor");
        check_web_untap(&mut stripped, actor, arbor, false);
        assert_eq!(
            stripped.objects.get(bow).v4.attached_to.unwrap().object,
            arbor
        );

        check_web_untap(&mut state, actor, arbor, true);
        event::propose_and_commit(&mut state, ProposedEvent::zone_change(bow, Zone::Graveyard));
        check_web_untap(&mut state, actor, arbor, false);
    }
}

#[test]
fn tsabos_web_counts_the_longbow_but_not_the_stage_ability_under_seas() {
    for actor in [P0, P1] {
        let (mut state, stage) = stage_copy_in_main(actor, "Dryad Arbor");
        let bow = equip_longbow(&mut state, actor, stage);
        // Spend the Arbor's green on Seas. Only the granted shot survives.
        act(&mut state, Action::ActivateManaAbility(stage));
        cast_from_pool(
            &mut state,
            actor,
            "Spreading Seas",
            &[ManaColor::U],
            0,
            &[Target::Object(stage)],
        );
        put(
            &mut state,
            actor.opponent(),
            "Tsabo's Web",
            Zone::Battlefield,
        );
        check_web_untap(&mut state, actor, stage, true);
        event::propose_and_commit(&mut state, ProposedEvent::zone_change(bow, Zone::Graveyard));
        check_web_untap(&mut state, actor, stage, false);
    }
}

#[test]
fn tsabos_web_distinguishes_borrowed_mana_from_unaffordable_abilities() {
    for actor in [P0, P1] {
        for (donor, held) in [
            ("Llanowar Elves", false),
            ("Gwenna, Eyes of Gaea", false),
            ("Surge Engine", true),
        ] {
            let mut state = game(actor);
            let arbor = put(&mut state, actor, "Dryad Arbor", Zone::Battlefield);
            let cauldron = borrow_abilities(&mut state, actor, arbor, donor);
            put(
                &mut state,
                actor.opponent(),
                "Tsabo's Web",
                Zone::Battlefield,
            );
            pool(&mut state, actor, &[ManaColor::U], 0);
            assert!(saga_slots(&mut state, arbor).contains(&1), "{donor}");
            act(&mut state, Action::ActivateManaAbility(arbor));
            // The pool empties and the only source is tapped. No borrowed
            // ability can be activated, but the nonmana grant still counts.
            pass_until(&mut state, |s| s.step == Step::End);
            assert_eq!(state.players[actor.index()].mana_pool, [0; 6]);
            assert!(saga_slots(&mut state, arbor).is_empty(), "{donor}");
            check_web_untap(&mut state, actor, arbor, held);
            if held {
                event::propose_and_commit(
                    &mut state,
                    ProposedEvent::zone_change(cauldron, Zone::Graveyard),
                );
                assert_eq!(state.objects.get(arbor).counters.plus1_plus1, 1);
                check_web_untap(&mut state, actor, arbor, false);
            }
        }
    }
}

#[test]
fn tsabos_web_keeps_a_cauldron_grant_under_seas_but_not_alpine_moon() {
    for actor in [P0, P1] {
        let mut state = game(actor);
        let arbor = put(&mut state, actor, "Dryad Arbor", Zone::Battlefield);
        let cauldron = borrow_abilities(&mut state, actor, arbor, "Surge Engine");
        put(
            &mut state,
            actor.opponent(),
            "Tsabo's Web",
            Zone::Battlefield,
        );
        act(&mut state, Action::ActivateManaAbility(arbor));

        let mut stripped = state.clone();
        alpine_moon_naming(&mut stripped, actor.opponent(), "Dryad Arbor");
        check_web_untap(&mut stripped, actor, arbor, false);

        // Spend the floating green on Seas. Becoming an Island leaves
        // the earlier grant intact until the Cauldron itself leaves.
        cast_from_pool(
            &mut state,
            actor,
            "Spreading Seas",
            &[ManaColor::U],
            0,
            &[Target::Object(arbor)],
        );
        check_web_untap(&mut state, actor, arbor, true);
        event::propose_and_commit(
            &mut state,
            ProposedEvent::zone_change(cauldron, Zone::Graveyard),
        );
        check_web_untap(&mut state, actor, arbor, false);
    }
}

#[test]
fn tsabos_web_does_not_hold_an_arbor_reconfigured_as_a_vehicle() {
    use mtg_kernel::card_def::CardType;
    for actor in [P0, P1] {
        let mut state = game(actor);
        let arbor = put(&mut state, actor, "Dryad Arbor", Zone::Battlefield);
        put(
            &mut state,
            actor.opponent(),
            "Tsabo's Web",
            Zone::Battlefield,
        );
        act(&mut state, Action::ActivateManaAbility(arbor));
        let aura = put(&mut state, actor, "Swift Reconfiguration", Zone::Hand);
        pool(&mut state, actor, &[ManaColor::W], 0);
        cast(&mut state, aura, &[Target::Object(arbor)]);
        settled(&mut state);
        assert!(engine::object_has_type(&state, arbor, CardType::Artifact));
        assert!(!engine::object_has_type(&state, arbor, CardType::Land));
        check_web_untap(&mut state, actor, arbor, false);
    }
}

#[test]
fn tsabos_web_allows_arena_to_untap_after_its_one_exert_skip() {
    for actor in [P0, P1] {
        let mut state = game(actor);
        put(
            &mut state,
            actor.opponent(),
            "Tsabo's Web",
            Zone::Battlefield,
        );
        let plain = put(&mut state, actor, "Arena of Glory", Zone::Battlefield);
        let exerted = put(&mut state, actor, "Arena of Glory", Zone::Battlefield);
        let bowl = put(&mut state, actor, "Dust Bowl", Zone::Battlefield);
        act(&mut state, Action::ActivateManaAbility(plain));
        act(&mut state, Action::ActivateAbility(exerted, 0));
        act(&mut state, Action::ActivateManaAbility(bowl));
        assert!(state.objects.get(plain).tapped);
        assert!(!state.objects.get(plain).v4.skip_next_untap);
        check_arena_mana(&state, actor, exerted, ManaColor::R, 2);
        assert!(state.objects.get(bowl).tapped);

        let mut loaded = reload_mana_game(&state);
        for skipped in [true, false] {
            for game in [&mut state, &mut loaded] {
                next_own_upkeep(game, actor);
                assert!(!game.objects.get(plain).tapped);
                assert_eq!(game.objects.get(exerted).tapped, skipped);
                assert!(!game.objects.get(exerted).v4.skip_next_untap);
                assert!(game.objects.get(bowl).tapped);
            }
            assert_eq!(state.state_hash(), loaded.state_hash());
        }
    }
}

fn saga_slots(state: &mut GameState, host: ObjectId) -> Vec<u8> {
    let Decision::CastSpellOrPass {
        activatable_abilities,
        ..
    } = next(state)
    else {
        panic!("expected priority");
    };
    activatable_abilities
        .into_iter()
        .filter_map(|(id, index)| (id == host).then_some(index))
        .collect()
}

fn finish_saga_chapter(state: &mut GameState, actor: PlayerId, counter: bool) {
    next(state);
    assert_eq!(state.stack.len(), 1);
    if counter {
        let trigger = Target::StackItem(state.stack[0].v4.stack_item_id);
        let stifle = put(state, actor, "Stifle", Zone::Hand);
        pool(state, actor, &[ManaColor::U], 0);
        cast(state, stifle, &[trigger]);
    }
    settled(state);
}

fn next_saga_chapter(state: &mut GameState, actor: PlayerId) {
    next_own_upkeep(state, actor);
    pass_until(state, |s| s.step == Step::Main1 && !s.stack.is_empty());
    assert_eq!(state.stack.len(), 1);
}

#[test]
fn saga_only_gains_the_chapters_that_resolved_on_this_incarnation() {
    for actor in [P0, P1] {
        for first in [false, true] {
            let mut state = game(actor);
            let saga = put(&mut state, actor, "Urza's Saga", Zone::Hand);
            act(&mut state, Action::PlayLand(saga));
            finish_saga_chapter(&mut state, actor, !first);
            next_saga_chapter(&mut state, actor);
            for second in [false, true] {
                let mut branch = reload_mana_game(&state);
                finish_saga_chapter(&mut branch, actor, !second);
                let mut loaded = reload_mana_game(&branch);
                assert_eq!(loaded.objects.get(saga).counters.lore, 2);
                let expected = if first { vec![ManaColor::C] } else { vec![] };
                assert_offers(&mut loaded, saga, &expected, "resolved chapter I");
                pool(&mut loaded, actor, &[], 2);
                assert_eq!(
                    saga_slots(&mut loaded, saga),
                    if second { vec![0] } else { vec![] }
                );
                if first || second {
                    let abilities = &loaded.eternal_v1.as_ref().unwrap().vintage.saga_abilities;
                    assert_eq!(abilities.len(), 1);
                    assert_eq!(abilities[0].0.object, saga);
                    assert_eq!(abilities[0].1, if second { 2 } else { 1 });
                }
            }
        }
    }
}

#[test]
fn legacy_saga_keeps_chapter_one_when_two_supplies_the_first_timestamp() {
    for actor in [P0, P1] {
        let mut state = game(actor);
        let saga = put(&mut state, actor, "Urza's Saga", Zone::Hand);
        act(&mut state, Action::PlayLand(saga));
        settled(&mut state);
        state
            .eternal_v1
            .as_mut()
            .unwrap()
            .vintage
            .saga_grant_timestamps
            .0
            .clear();
        let mut loaded = reload_mana_game(&state);
        assert_offers(&mut loaded, saga, &[ManaColor::C], "legacy I");
        next_saga_chapter(&mut loaded, actor);
        settled(&mut loaded);
        for legacy in [false, true] {
            if legacy {
                loaded
                    .eternal_v1
                    .as_mut()
                    .unwrap()
                    .vintage
                    .saga_grant_timestamps
                    .0
                    .clear();
            }
            let mut both = reload_mana_game(&loaded);
            assert_offers(&mut both, saga, &[ManaColor::C], "legacy I and resolved II");
            pool(&mut both, actor, &[], 2);
            assert_eq!(saga_slots(&mut both, saga), [0]);
        }
    }
}

fn copy_land_with_stage(state: &mut GameState, stage: ObjectId, slot: u8, land: ObjectId) {
    act(state, Action::ActivateAbility(stage, slot));
    act(state, Action::ChooseTarget(Target::Object(land)));
}

/// Stage became a Saga on the battlefield. It gets no entry counter. Stop
/// with its second chapter on the stack and Stage untapped.
fn stage_waiting_for_chapter_two(actor: PlayerId) -> (GameState, ObjectId) {
    let mut state = game(actor);
    let stage = put(&mut state, actor, "Thespian's Stage", Zone::Battlefield);
    let saga = put(
        &mut state,
        actor.opponent(),
        "Urza's Saga",
        Zone::Battlefield,
    );
    pool(&mut state, actor, &[], 2);
    copy_land_with_stage(&mut state, stage, 0, saga);
    settled(&mut state);
    assert_eq!(
        state.objects.get(stage).card_def,
        state.objects.get(saga).card_def
    );
    assert_eq!(state.objects.get(stage).counters.lore, 0);
    event::propose_and_commit(
        &mut state,
        ProposedEvent::zone_change(saga, Zone::Graveyard),
    );
    next_saga_chapter(&mut state, actor);
    settled(&mut state);
    assert_eq!(state.objects.get(stage).counters.lore, 1);
    next_saga_chapter(&mut state, actor);
    assert_eq!(state.objects.get(stage).counters.lore, 2);
    (state, stage)
}

/// Keep the new land on the opponent's side so it cannot help pay.
fn change_saga_copy(state: &mut GameState, actor: PlayerId, stage: ObjectId, name: &str) {
    let land = put(state, actor.opponent(), name, Zone::Battlefield);
    pool(state, actor, &[], 2);
    copy_land_with_stage(state, stage, 1, land);
    settled(state);
    assert_eq!(
        state.objects.get(stage).card_def,
        state.objects.get(land).card_def
    );
    assert!(state.objects.get(stage).tapped);
}

fn saga_construct_count(state: &GameState, actor: PlayerId) -> usize {
    state.players[actor.index()]
        .battlefield
        .iter()
        .filter(|&&id| {
            CARD_DEFS[usize::from(state.objects.get(id).card_def)].name == "Karn Construct Token"
        })
        .count()
}

#[test]
fn stage_keeps_both_saga_grants_and_its_copy_action_after_becoming_an_island() {
    for actor in [P0, P1] {
        let (mut state, stage) = stage_waiting_for_chapter_two(actor);
        settled(&mut state);
        pool(&mut state, actor, &[], 2);
        assert_eq!(saga_slots(&mut state, stage), [0, 1]);
        let island = put(&mut state, actor.opponent(), "Island", Zone::Battlefield);
        copy_land_with_stage(&mut state, stage, 1, island);
        settled(&mut state);
        let mut loaded = reload_mana_game(&state);
        for game in [&mut state, &mut loaded] {
            next_own_upkeep(game, actor);
            assert_offers(
                game,
                stage,
                &[ManaColor::U, ManaColor::C],
                "Stage as Island",
            );
            pool(game, actor, &[], 1);
            // Neither ability can tap the host for mana and for its cost.
            assert!(saga_slots(game, stage).is_empty());
            pool(game, actor, &[], 1);
            assert_eq!(saga_slots(game, stage), [0, 252]);
        }
        assert_eq!(state.state_hash(), loaded.state_hash());

        let mut copying = loaded.clone();
        let forest = put(&mut copying, actor.opponent(), "Forest", Zone::Battlefield);
        copy_land_with_stage(&mut copying, stage, 0, forest);
        settled(&mut copying);
        assert_eq!(
            copying.objects.get(stage).card_def,
            copying.objects.get(forest).card_def
        );
        next_own_upkeep(&mut copying, actor);
        assert_offers(
            &mut copying,
            stage,
            &[ManaColor::G, ManaColor::C],
            "Stage as Forest",
        );
        pool(&mut copying, actor, &[], 2);
        assert_eq!(saga_slots(&mut copying, stage), [0, 252]);

        act(&mut state, Action::ActivateAbility(stage, 252));
        next(&mut state);
        assert_eq!(state.stack.len(), 1);
        assert_eq!(state.stack[0].source, stage);
        assert!(state.objects.get(stage).tapped);
        assert_eq!(state.players[actor.index()].mana_pool, [0; 6]);
        assert_eq!(saga_construct_count(&state, actor), 0);
        let mut resumed = reload_mana_game(&state);
        settled(&mut state);
        settled(&mut resumed);
        assert_eq!(saga_construct_count(&state, actor), 1);
        assert_eq!(state.state_hash(), resumed.state_hash());
    }
}

#[test]
fn saga_construct_survives_departure_but_the_returning_stage_has_no_grants() {
    for actor in [P0, P1] {
        let (mut state, stage) = stage_waiting_for_chapter_two(actor);
        settled(&mut state);
        change_saga_copy(&mut state, actor, stage, "Island");
        next_own_upkeep(&mut state, actor);
        pool(&mut state, actor, &[], 2);
        act(&mut state, Action::ActivateAbility(stage, 252));
        next(&mut state);
        let count = state.objects.get(stage).zone_change_count;
        event::propose_and_commit(&mut state, ProposedEvent::zone_change(stage, Zone::Hand));
        assert_eq!(
            state.objects.get(stage).card_def,
            card_id_by_name("Thespian's Stage").unwrap()
        );
        assert_eq!(state.stack.len(), 1);
        let mut loaded = reload_mana_game(&state);
        settled(&mut loaded);
        assert_eq!(saga_construct_count(&loaded, actor), 1);
        pass_until(&mut loaded, |s| s.step == Step::Main1);
        act(&mut loaded, Action::PlayLand(stage));
        assert!(loaded.objects.get(stage).zone_change_count > count);
        pool(&mut loaded, actor, &[], 2);
        assert_eq!(saga_slots(&mut loaded, stage), [0]);
        reject_tap(&loaded, Action::ActivateAbility(stage, 252));
        let island = put(&mut loaded, actor.opponent(), "Island", Zone::Battlefield);
        copy_land_with_stage(&mut loaded, stage, 0, island);
        settled(&mut loaded);
        next_own_upkeep(&mut loaded, actor);
        assert_offers(&mut loaded, stage, &[ManaColor::U], "new Stage incarnation");
        pool(&mut loaded, actor, &[], 2);
        assert_eq!(saga_slots(&mut loaded, stage), [0]);
    }
}

#[test]
fn a_pending_saga_chapter_can_grant_to_stage_after_its_name_changed() {
    for actor in [P0, P1] {
        let (mut state, stage) = stage_waiting_for_chapter_two(actor);
        let island = put(&mut state, actor.opponent(), "Island", Zone::Battlefield);
        pool(&mut state, actor, &[], 2);
        assert_eq!(saga_slots(&mut state, stage), [1]);
        copy_land_with_stage(&mut state, stage, 1, island);
        pass_until(&mut state, |s| {
            s.objects.get(stage).card_def == s.objects.get(island).card_def
        });
        assert_eq!(state.stack.len(), 1);
        for counter in [false, true] {
            let mut branch = reload_mana_game(&state);
            finish_saga_chapter(&mut branch, actor, counter);
            next_own_upkeep(&mut branch, actor);
            assert_offers(
                &mut branch,
                stage,
                &[ManaColor::U, ManaColor::C],
                "I before copying",
            );
            pool(&mut branch, actor, &[], 2);
            assert_eq!(
                saga_slots(&mut branch, stage),
                if counter { vec![0] } else { vec![0, 252] }
            );
        }
    }
}

#[test]
fn tsabos_web_sees_only_the_surviving_construct_grant_on_stage_under_seas() {
    for actor in [P0, P1] {
        let (state, stage) = stage_waiting_for_chapter_two(actor);
        for counter in [false, true] {
            let mut branch = reload_mana_game(&state);
            finish_saga_chapter(&mut branch, actor, counter);
            change_saga_copy(&mut branch, actor, stage, "Island");
            cast_from_pool(
                &mut branch,
                actor,
                "Spreading Seas",
                &[ManaColor::U],
                1,
                &[Target::Object(stage)],
            );
            let web = put(
                &mut branch,
                actor.opponent(),
                "Tsabo's Web",
                Zone::Battlefield,
            );
            next_own_upkeep(&mut branch, actor);
            assert_eq!(branch.objects.get(stage).tapped, !counter);
            if !counter {
                // Leave the setter in play, then remove just the Web.
                event::propose_and_commit(
                    &mut branch,
                    ProposedEvent::zone_change(web, Zone::Graveyard),
                );
                next_own_upkeep(&mut branch, actor);
            }
            assert_offers(&mut branch, stage, &[ManaColor::U, ManaColor::C], "Seas");
            pool(&mut branch, actor, &[], 2);
            assert_eq!(
                saga_slots(&mut branch, stage),
                if counter { vec![] } else { vec![252] }
            );
        }
    }
}

fn equip_longbow(state: &mut GameState, actor: PlayerId, host: ObjectId) -> ObjectId {
    let bow = put(state, actor, "Viridian Longbow", Zone::Battlefield);
    equip_bow(state, actor, bow, host);
    bow
}

fn equip_bow(state: &mut GameState, actor: PlayerId, bow: ObjectId, host: ObjectId) {
    pool(state, actor, &[], 3);
    act(state, Action::ActivateAbility(bow, 0));
    act(state, Action::ChooseTarget(Target::Object(host)));
    settled(state);
    assert_eq!(state.objects.get(bow).v4.attached_to.unwrap().object, host);
}

fn borrow_elf_tap(state: &mut GameState, actor: PlayerId, host: ObjectId) {
    borrow_abilities(state, actor, host, "Llanowar Elves");
}

fn borrow_abilities(
    state: &mut GameState,
    actor: PlayerId,
    host: ObjectId,
    creature: &str,
) -> ObjectId {
    let cauldron = put(state, actor, "Agatha's Soul Cauldron", Zone::Battlefield);
    borrow_from_cauldron(state, actor, cauldron, host, creature);
    cauldron
}

fn borrow_from_cauldron(
    state: &mut GameState,
    actor: PlayerId,
    cauldron: ObjectId,
    host: ObjectId,
    creature: &str,
) -> ObjectId {
    let donor = put(state, actor.opponent(), creature, Zone::Graveyard);
    act(state, Action::ActivateAbility(cauldron, 0));
    act(state, Action::ChooseTarget(Target::Object(donor)));
    settled_choosing_first(state);
    assert_eq!(state.objects.get(host).counters.plus1_plus1, 1);
    donor
}

#[test]
fn a_real_arbor_has_no_stage_slot_for_a_longbow_shot() {
    for actor in [P0, P1] {
        let mut state = game(actor);
        let arbor = put(&mut state, actor, "Dryad Arbor", Zone::Battlefield);
        equip_longbow(&mut state, actor, arbor);
        borrow_elf_tap(&mut state, actor, arbor);
        assert_eq!(saga_slots(&mut state, arbor), [0, 1]);
        let mut tap = reload_mana_game(&state);
        act(&mut tap, Action::ActivateAbility(arbor, 1));
        assert!(tap.stack.is_empty());
        assert_eq!(mana(&tap, actor, ManaColor::G), 1);

        act(&mut state, Action::ActivateAbility(arbor, 0));
        act(
            &mut state,
            Action::ChooseTarget(Target::Player(actor.opponent())),
        );
        act(&mut state, Action::Pass);
        act(&mut state, Action::Pass);
        let mut forged = reload_mana_game(&state);
        forged.stack[0].v4.activated_ability_index = Some(1);
        assert!(matches!(
            engine::advance_until_decision(&mut forged),
            Decision::Halted { source, .. } if source == arbor
        ));
        assert_eq!(forged.players[actor.opponent().index()].life, 20);
        settled(&mut state);
        assert_eq!(state.players[actor.opponent().index()].life, 19);
    }
}

#[test]
fn equipped_stage_keeps_longbow_separate_from_its_copy_and_saga_abilities() {
    for actor in [P0, P1] {
        let (mut state, stage) = stage_waiting_for_chapter_two(actor);
        settled(&mut state);
        change_saga_copy(&mut state, actor, stage, "Dryad Arbor");
        let bow = equip_longbow(&mut state, actor, stage);
        next_own_upkeep(&mut state, actor);
        pass_until(&mut state, |s| s.step == Step::Main1);

        for seas in [false, true] {
            let mut branch = reload_mana_game(&state);
            if seas {
                cast_from_pool(
                    &mut branch,
                    actor,
                    "Spreading Seas",
                    &[ManaColor::U],
                    1,
                    &[Target::Object(stage)],
                );
            }
            pool(&mut branch, actor, &[], 2);
            let mut slots = saga_slots(&mut branch, stage);
            slots.sort_unstable();
            assert_eq!(slots, if seas { vec![1, 252] } else { vec![0, 1, 252] });
            if seas {
                reject_tap(&branch, Action::ActivateAbility(stage, 0));
            } else {
                let mut copying = branch.clone();
                let island = put(&mut copying, actor.opponent(), "Island", Zone::Battlefield);
                copy_land_with_stage(&mut copying, stage, 0, island);
                settled(&mut copying);
                assert_eq!(
                    copying.objects.get(stage).card_def,
                    card_id_by_name("Island").unwrap()
                );
                assert_eq!(mana(&copying, actor, ManaColor::C), 0);
            }
            act(&mut branch, Action::ActivateAbility(stage, 1));
            act(
                &mut branch,
                Action::ChooseTarget(Target::Player(actor.opponent())),
            );
            next(&mut branch);
            assert_eq!(branch.stack.len(), 1);
            assert_eq!(branch.stack[0].v4.granted_by.unwrap().source, bow);
            assert_eq!(mana(&branch, actor, ManaColor::C), 2);
            assert!(branch.objects.get(stage).tapped);
            event::propose_and_commit(
                &mut branch,
                ProposedEvent::zone_change(bow, Zone::Graveyard),
            );
            let mut loaded = reload_mana_game(&branch);
            settled(&mut branch);
            settled(&mut loaded);
            assert_eq!(loaded.players[actor.opponent().index()].life, 19);
            assert_eq!(loaded.state_hash(), branch.state_hash());
        }

        // The first Cauldron grant normally uses slot 1 on a creature
        // with no printed activations. Here the Longbow already owns it.
        borrow_elf_tap(&mut state, actor, stage);
        let mut loaded = reload_mana_game(&state);
        let mut slots = saga_slots(&mut loaded, stage);
        slots.sort_unstable();
        assert_eq!(slots, [1, 2]);
        act(&mut loaded, Action::ActivateAbility(stage, 2));
        assert!(loaded.stack.is_empty());
        assert!(loaded.objects.get(stage).tapped);
        assert_eq!(mana(&loaded, actor, ManaColor::G), 1);
    }
}

const RAIN_WITH_GRANT: u8 = 250;

fn rain_slots(state: &mut GameState, host: ObjectId, expected: &[u8]) {
    use mtg_kernel::rl::{legal_action_candidates_v1, ActionSemanticV1, PlayerSeatV1};
    use mtg_kernel::surface::{SurfaceAction, SurfaceDecision};

    let decision = next(state);
    let Decision::CastSpellOrPass {
        player,
        activatable_abilities,
        ..
    } = &decision
    else {
        panic!("expected priority, got {decision:?}");
    };
    assert_eq!(*player, state.objects.get(host).controller);
    let mut slots: Vec<_> = activatable_abilities
        .iter()
        .filter_map(|&(id, slot)| (id == host).then_some(slot))
        .collect();
    slots.sort_unstable();
    assert_eq!(slots, expected);

    let rows = legal_action_candidates_v1(&SurfaceDecision::Decision(decision), state).unwrap();
    let mut encoded = Vec::new();
    for row in rows {
        if let ActionSemanticV1::ActivateAbility {
            actor,
            source,
            ability_index,
            ..
        } = row.record.semantic
        {
            if source.arena_id == host.0 {
                assert_eq!(actor, PlayerSeatV1::from(state.priority_player));
                assert_eq!(
                    row.surface_action,
                    SurfaceAction::Action(Action::ActivateAbility(host, ability_index))
                );
                encoded.push(ability_index);
            }
        }
    }
    encoded.sort_unstable();
    assert_eq!(encoded, expected);
}

fn stage_copy_in_main(actor: PlayerId, name: &str) -> (GameState, ObjectId) {
    let mut state = game(actor);
    let stage = put(&mut state, actor, "Thespian's Stage", Zone::Battlefield);
    let target = put(&mut state, actor.opponent(), name, Zone::Battlefield);
    pool(&mut state, actor, &[], 2);
    copy_land_with_stage(&mut state, stage, 0, target);
    settled(&mut state);
    assert_eq!(
        state.objects.get(stage).card_def,
        state.objects.get(target).card_def
    );
    next_own_upkeep(&mut state, actor);
    pass_until(&mut state, |s| s.step == Step::Main1);
    (state, stage)
}

fn cast_rain(state: &mut GameState, actor: PlayerId) {
    let rain = put(state, actor, "Rain of Filth", Zone::Hand);
    pool(state, actor, &[ManaColor::B], 0);
    cast(state, rain, &[]);
    settled(state);
    assert_eq!(state.objects.get(rain).zone, Zone::Graveyard);
    assert_eq!(mana(state, actor, ManaColor::B), 0);
}

#[test]
fn rain_sacrifices_a_tapped_arbor_without_losing_its_longbow_shot() {
    for actor in [P0, P1] {
        for copied in [false, true] {
            let (mut state, host) = if copied {
                stage_copy_in_main(actor, "Dryad Arbor")
            } else {
                let mut state = game(actor);
                let arbor = put(&mut state, actor, "Dryad Arbor", Zone::Battlefield);
                (state, arbor)
            };
            let bow = equip_longbow(&mut state, actor, host);
            cast_rain(&mut state, actor);
            pool(&mut state, actor, &[], 2);
            let shot = u8::from(copied);
            let slots: &[u8] = if copied {
                &[0, 1, RAIN_WITH_GRANT]
            } else {
                &[0, RAIN_WITH_GRANT]
            };
            rain_slots(&mut state, host, slots);
            let mut loaded = reload_mana_game(&state);
            rain_slots(&mut loaded, host, slots);
            act(&mut loaded, Action::ActivateAbility(host, shot));
            let mut forged = reload_mana_game(&loaded);
            forged
                .engine
                .pending_activation
                .as_mut()
                .unwrap()
                .ability_index = RAIN_WITH_GRANT;
            assert!(matches!(
                engine::advance_until_decision(&mut forged),
                Decision::Halted { source, .. } if source == host
            ));
            assert_eq!(forged.objects.get(host).zone, Zone::Battlefield);
            assert_eq!(mana(&forged, actor, ManaColor::B), 0);

            act(
                &mut loaded,
                Action::ChooseTarget(Target::Player(actor.opponent())),
            );
            rain_slots(&mut loaded, host, &[RAIN_WITH_GRANT]);
            assert!(loaded.objects.get(host).tapped);
            assert_eq!(loaded.stack.len(), 1);
            assert_eq!(loaded.stack[0].v4.granted_by.unwrap().source, bow);
            assert_eq!(loaded.stack[0].v4.activated_ability_index, Some(shot));
            reject_tap(&loaded, Action::ActivateAbility(host, shot));
            let mut resumed = reload_mana_game(&loaded);
            for branch in [&mut loaded, &mut resumed] {
                act(branch, Action::ActivateAbility(host, RAIN_WITH_GRANT));
                assert_eq!(branch.priority_player, actor);
                assert_eq!(branch.objects.get(host).zone, Zone::Graveyard);
                let original = if copied {
                    "Thespian's Stage"
                } else {
                    "Dryad Arbor"
                };
                assert_eq!(
                    branch.objects.get(host).card_def,
                    card_id_by_name(original).unwrap()
                );
                assert_eq!(mana(branch, actor, ManaColor::B), 1);
                assert_eq!(mana(branch, actor, ManaColor::C), 2);
                assert_eq!(branch.stack.len(), 1);
                assert_eq!(branch.stack[0].source, host);
                assert_eq!(branch.stack[0].v4.granted_by.unwrap().source, bow);
            }
            resumed = reload_mana_game(&resumed);
            settled(&mut loaded);
            settled(&mut resumed);
            assert_eq!(resumed.players[actor.opponent().index()].life, 19);
            assert_eq!(resumed.state_hash(), loaded.state_hash());
        }
    }
}

#[test]
fn rain_and_stage_can_each_use_the_island_copy() {
    for actor in [P0, P1] {
        let (mut state, stage) = stage_copy_in_main(actor, "Island");
        cast_rain(&mut state, actor);
        pool(&mut state, actor, &[], 2);
        rain_slots(&mut state, stage, &[0, RAIN_WITH_GRANT]);
        let mut copy = reload_mana_game(&state);
        let forest = put(&mut copy, actor.opponent(), "Forest", Zone::Battlefield);
        copy_land_with_stage(&mut copy, stage, 0, forest);
        settled(&mut copy);
        assert_eq!(
            copy.objects.get(stage).card_def,
            copy.objects.get(forest).card_def
        );
        assert!(copy.objects.get(stage).tapped);
        assert_eq!(mana(&copy, actor, ManaColor::C), 0);
        rain_slots(&mut copy, stage, &[RAIN_WITH_GRANT]);
        act(&mut copy, Action::ActivateAbility(stage, RAIN_WITH_GRANT));
        assert!(copy.stack.is_empty());
        assert_eq!(copy.objects.get(stage).zone, Zone::Graveyard);
        assert_eq!(mana(&copy, actor, ManaColor::B), 1);

        // Abeyance leaves only mana abilities. It does not make the
        // retained slot available to Rain or remove the sacrifice.
        let abeyance = put(&mut state, actor, "Abeyance", Zone::Hand);
        pool(&mut state, actor, &[ManaColor::W], 0);
        cast(&mut state, abeyance, &[Target::Player(actor)]);
        settled(&mut state);
        assert_eq!(state.objects.get(abeyance).zone, Zone::Graveyard);
        assert_eq!(mana(&state, actor, ManaColor::W), 0);
        assert_eq!(mana(&state, actor, ManaColor::C), 1);
        assert!(!state.objects.get(stage).tapped);
        pool(&mut state, actor, &[], 1);
        assert_eq!(mana(&state, actor, ManaColor::C), 2);
        rain_slots(&mut state, stage, &[RAIN_WITH_GRANT]);
        reject_tap(&state, Action::ActivateAbility(stage, 0));
        act(&mut state, Action::ActivateAbility(stage, RAIN_WITH_GRANT));
        assert!(state.stack.is_empty());
        assert_eq!(state.objects.get(stage).zone, Zone::Graveyard);
        assert_eq!(mana(&state, actor, ManaColor::B), 1);
    }
}

#[test]
fn rain_keeps_the_cauldron_donor_and_can_fund_a_spell_after_its_tap() {
    for actor in [P0, P1] {
        let (mut state, host) = stage_copy_in_main(actor, "Dryad Arbor");
        equip_longbow(&mut state, actor, host);
        borrow_elf_tap(&mut state, actor, host);
        cast_rain(&mut state, actor);
        let ritual = put(&mut state, actor, "Dark Ritual", Zone::Hand);
        pool(&mut state, actor, &[], 2);
        rain_slots(&mut state, host, &[0, 1, 2, RAIN_WITH_GRANT]);
        let mut loaded = reload_mana_game(&state);
        act(&mut loaded, Action::ActivateAbility(host, 2));
        assert_eq!(mana(&loaded, actor, ManaColor::G), 1);
        assert_eq!(loaded.objects.get(host).zone, Zone::Battlefield);
        assert!(loaded.objects.get(host).tapped);
        assert!(loaded.stack.is_empty());
        rain_slots(&mut loaded, host, &[RAIN_WITH_GRANT]);
        assert!(!castable(&mut loaded, ritual));
        act(&mut loaded, Action::ActivateAbility(host, RAIN_WITH_GRANT));
        assert_eq!(mana(&loaded, actor, ManaColor::B), 1);
        assert!(loaded.stack.is_empty());
        cast(&mut loaded, ritual, &[]);
        settled(&mut loaded);
        assert_eq!(mana(&loaded, actor, ManaColor::B), 3);
        assert_eq!(mana(&loaded, actor, ManaColor::G), 1);
    }
}

#[test]
fn rain_checks_room_for_black_before_sacrificing_an_island_or_a_stage_copy() {
    for actor in [P0, P1] {
        let (mut state, stage) = stage_copy_in_main(actor, "Island");
        let island = put(&mut state, actor, "Island", Zone::Battlefield);
        cast_rain(&mut state, actor);
        let first = state.engine.next_effect_timestamp;
        cast_rain(&mut state, actor);
        let e8a = &state.eternal_v1.as_ref().unwrap().e8a;
        let grants = &e8a.rain_grant_timestamps.0;
        assert_eq!(e8a.rain_lands.len(), 2);
        assert_eq!(grants.len(), 2);
        assert_eq!(grants[0].2, grants[1].2);
        assert!(grants[0].2 >= first);
        for (land, slot) in [(island, 0), (stage, RAIN_WITH_GRANT)] {
            let mut game = reload_mana_game(&state);
            act(&mut game, Action::ActivateManaAbility(land));
            game.players[actor.index()].mana_pool[ManaColor::B.pool_index()] = 254;
            rain_slots(&mut game, land, &[slot]);
            let mut full = reload_mana_game(&game);
            pool(&mut full, actor, &[ManaColor::B], 0);
            rain_slots(&mut full, land, &[]);
            reject_tap(&full, Action::ActivateAbility(land, slot));
            assert_eq!(full.objects.get(land).zone, Zone::Battlefield);
            act(&mut game, Action::ActivateAbility(land, slot));
            assert_eq!(game.objects.get(land).zone, Zone::Graveyard);
            assert_eq!(mana(&game, actor, ManaColor::B), 255);
            assert_eq!(mana(&game, actor, ManaColor::U), 1);
            assert!(game.stack.is_empty());
        }

        // The Rain effect follows the incarnation it saw and expires
        // before either land gets its controller's next untap.
        event::propose_and_commit(&mut state, ProposedEvent::zone_change(island, Zone::Hand));
        act(&mut state, Action::PlayLand(island));
        rain_slots(&mut state, island, &[]);
        let e8a = &state.eternal_v1.as_ref().unwrap().e8a;
        assert_eq!(e8a.rain_lands.len(), 1);
        assert_eq!(e8a.rain_grant_timestamps.0.len(), 1);
        assert_eq!(e8a.rain_grant_timestamps.0[0].0.object, stage);
        reject_tap(&state, Action::ActivateAbility(island, 0));
        next_own_upkeep(&mut state, actor);
        pool(&mut state, actor, &[], 2);
        rain_slots(&mut state, stage, &[0]);
        reject_tap(&state, Action::ActivateAbility(stage, RAIN_WITH_GRANT));
    }
}

#[test]
fn stage_chapter_one_can_pay_a_spell_beside_a_distinct_printed_colorless_tap() {
    for actor in [P0, P1] {
        let (mut state, stage) = stage_waiting_for_chapter_two(actor);
        settled(&mut state);
        for name in ["Ancient Tomb", "City of Traitors", "Mishra's Workshop"] {
            let mut branch = reload_mana_game(&state);
            change_saga_copy(&mut branch, actor, stage, name);
            next_own_upkeep(&mut branch, actor);
            pass_until(&mut branch, |s| s.step == Step::Main1);
            assert_eq!(saga_slots(&mut branch, stage), [251]);
            assert_eq!(
                colorless_taps(&mut branch, stage),
                [Action::ActivateManaAbility(stage)]
            );
            reject_tap(&branch, Action::ActivateLandTypeManaV1(stage, ManaColor::C));
            let mut printed = branch.clone();
            act(&mut printed, Action::ActivateManaAbility(stage));
            if name == "Mishra's Workshop" {
                assert_eq!(
                    printed.players[actor.index()].restricted_mana_pool.0.len(),
                    3
                );
                assert_eq!(mana(&printed, actor, ManaColor::C), 0);
            } else {
                assert_eq!(mana(&printed, actor, ManaColor::C), 2);
                assert_eq!(
                    printed.players[actor.index()].life,
                    if name == "Ancient Tomb" { 18 } else { 20 }
                );
            }

            let spell = put(&mut branch, actor, "Sol Ring", Zone::Hand);
            let mut automatic = branch.clone();
            act(&mut branch, Action::ActivateAbility(stage, 251));
            assert!(branch.stack.is_empty());
            assert!(branch.objects.get(stage).tapped);
            assert_eq!(mana(&branch, actor, ManaColor::C), 1);
            assert!(branch.players[actor.index()]
                .restricted_mana_pool
                .is_empty());
            assert_eq!(branch.players[actor.index()].life, 20);
            let mut loaded = reload_mana_game(&branch);
            cast(&mut loaded, spell, &[]);
            settled(&mut loaded);
            assert_eq!(loaded.objects.get(spell).zone, Zone::Battlefield);
            assert_eq!(loaded.players[actor.index()].mana_pool, [0; 6]);

            // The planner does not pay damage, make restricted mana or
            // produce a second unit to fund this spell.
            cast(&mut automatic, spell, &[]);
            settled(&mut automatic);
            assert!(automatic.objects.get(stage).tapped);
            let payer = &automatic.players[actor.index()];
            assert_eq!(payer.life, 20);
            assert!(payer.restricted_mana_pool.is_empty());
            assert_eq!(payer.mana_pool, [0; 6]);
        }
    }
}

#[test]
fn saga_mana_on_tomb_is_never_a_pending_activation() {
    for actor in [P0, P1] {
        let (mut state, stage) = stage_waiting_for_chapter_two(actor);
        settled(&mut state);
        change_saga_copy(&mut state, actor, stage, "Ancient Tomb");
        next_own_upkeep(&mut state, actor);
        pool(&mut state, actor, &[], 2);
        assert_eq!(saga_slots(&mut state, stage), [0, 251, 252]);
        act(&mut state, Action::ActivateAbility(stage, 252));
        let mut forged = reload_mana_game(&state);
        forged
            .engine
            .pending_activation
            .as_mut()
            .unwrap()
            .ability_index = 251;
        assert!(matches!(
            engine::advance_until_decision(&mut forged),
            Decision::Halted { source, .. } if source == stage
        ));
        assert!(forged.stack.is_empty());
        assert!(!forged.objects.get(stage).tapped);
        assert_eq!(mana(&forged, actor, ManaColor::C), 2);
        settled(&mut state);
        assert_eq!(saga_construct_count(&state, actor), 1);
    }
}

#[test]
fn action_windows_search_the_separate_saga_tap_as_mana() {
    use mtg_kernel::priority_action_windows_v1::{
        mana_enables_action_v1, offer_v1, withhold_v1, PriorityOptionsV1,
        SeatPriorityWindowsV1::ActionWindowsV1,
    };

    for actor in [P0, P1] {
        let (mut state, stage) = stage_waiting_for_chapter_two(actor);
        settled(&mut state);
        change_saga_copy(&mut state, actor, stage, "Ancient Tomb");
        next_own_upkeep(&mut state, actor);
        let check_window = |state: &mut GameState, sources: &[ObjectId], enables: bool| {
            let Decision::CastSpellOrPass {
                player,
                castable_spells,
                mana_abilities,
                land_drops,
                activatable_abilities,
                plot_actions,
            } = next(state)
            else {
                panic!("expected priority")
            };
            assert_eq!(player, actor);
            assert_eq!(mana_abilities, sources);
            assert_eq!(activatable_abilities, [(stage, 251)]);
            assert!(castable_spells.is_empty() && land_drops.is_empty() && plot_actions.is_empty());
            let options = PriorityOptionsV1 {
                player,
                castable_spells: &castable_spells,
                mana_abilities: &mana_abilities,
                land_drops: &land_drops,
                activatable_abilities: &activatable_abilities,
                plot_actions: &plot_actions,
            };
            assert_eq!(offer_v1(ActionWindowsV1, state, &options), enables);
            assert_eq!(withhold_v1(ActionWindowsV1, state, &options), !enables);
        };

        // Both one C and two C are legal. Neither can pay an ability
        // that also needs the tapped land, even after an Island taps.
        check_window(&mut state, &[stage], false);
        let search = mana_enables_action_v1(&state, actor, &[stage], false);
        assert!(!search.enables);
        assert_eq!(search.activations, 2);
        let mut more = state.clone();
        let island = put(&mut more, actor, "Island", Zone::Battlefield);
        check_window(&mut more, &[stage, island], false);

        // Under Abeyance only the mana ability can be activated. At
        // 254 C the printed tap no longer fits and the land isn't in
        // mana_abilities at all. The grant still triggers Wild Growth.
        pass_until(&mut state, |s| s.step == Step::Main1);
        enchant_with_growth(&mut state, actor, stage);
        let island = put(&mut state, actor, "Island", Zone::Hand);
        act(&mut state, Action::PlayLand(island));
        act(&mut state, Action::ActivateManaAbility(island));
        let abeyance = put(&mut state, actor, "Abeyance", Zone::Hand);
        pool(&mut state, actor, &[ManaColor::W], 0);
        cast(&mut state, abeyance, &[Target::Player(actor)]);
        settled(&mut state);
        pool(&mut state, actor, &[], 254);
        check_window(&mut state, &[], false);
        let elves = put(&mut state, actor, "Llanowar Elves", Zone::Hand);
        check_window(&mut state, &[], true);
        act(&mut state, Action::ActivateAbility(stage, 251));
        assert_eq!(mana(&state, actor, ManaColor::C), 255);
        assert_eq!(mana(&state, actor, ManaColor::G), 1);
        assert_eq!(state.players[actor.index()].life, 20);
        cast(&mut state, elves, &[]);
        settled(&mut state);
        assert_eq!(state.objects.get(elves).zone, Zone::Battlefield);
    }
}

#[test]
fn stage_as_island_pays_a_strict_colorless_pip_and_never_gets_a_second_mana_slot() {
    for actor in [P0, P1] {
        let (mut state, stage) = stage_waiting_for_chapter_two(actor);
        settled(&mut state);
        change_saga_copy(&mut state, actor, stage, "Island");
        next_own_upkeep(&mut state, actor);
        pass_until(&mut state, |s| s.step == Step::Main1);
        let seer = put(&mut state, actor, "Thought-Knot Seer", Zone::Hand);
        pool(&mut state, actor, &[ManaColor::U; 3], 0);
        assert_eq!(saga_slots(&mut state, stage), [0, 252]);
        reject_tap(&state, Action::ActivateAbility(stage, 251));
        cast(&mut state, seer, &[]);
        settled_choosing_first(&mut state);
        assert!(state.objects.get(stage).tapped);
        assert_eq!(state.objects.get(seer).zone, Zone::Battlefield);
        assert_eq!(state.players[actor.index()].mana_pool, [0; 6]);
    }
}

#[test]
fn tsabos_web_sees_the_copy_ability_stage_keeps_until_it_loses_the_text() {
    for actor in [P0, P1] {
        for land in ["Island", "Arena of Glory"] {
            let mut state = game(actor);
            let web = put(
                &mut state,
                actor.opponent(),
                "Tsabo's Web",
                Zone::Battlefield,
            );
            let original = put(&mut state, actor, land, Zone::Battlefield);
            let stage = put(&mut state, actor, "Thespian's Stage", Zone::Battlefield);
            pool(&mut state, actor, &[], 2);
            act(&mut state, Action::ActivateAbility(stage, 0));
            act(&mut state, Action::ChooseTarget(Target::Object(original)));
            settled(&mut state);
            let copied = state.objects.get(original).card_def;
            assert_eq!(state.objects.get(stage).card_def, copied);
            assert!(state.objects.get(stage).tapped);

            // A land-type setter removes Stage's copy ability, even on
            // a copy of an Island that already produces blue.
            let mut stripped = reload_mana_game(&state);
            cast_from_pool(
                &mut stripped,
                actor,
                "Spreading Seas",
                &[ManaColor::U],
                1,
                &[Target::Object(stage)],
            );
            assert!(stripped.objects.get(stage).tapped);
            next_own_upkeep(&mut stripped, actor);
            assert!(!stripped.objects.get(stage).tapped);
            assert_eq!(tapped_for(&stripped, stage, ManaColor::U), Some(1));

            // The tapped copy has its ability even with no mana to pay for it.
            act(&mut state, Action::ActivateManaAbility(original));
            let mut loaded = reload_mana_game(&state);
            next_own_upkeep(&mut loaded, actor);
            assert_eq!(loaded.players[actor.index()].mana_pool, [0; 6]);
            assert!(!loaded.objects.get(original).tapped);
            assert!(loaded.objects.get(stage).tapped);
            assert!(!loaded.objects.get(stage).v4.skip_next_untap);

            let destroy = put(&mut loaded, actor, "Disenchant", Zone::Hand);
            pool(&mut loaded, actor, &[ManaColor::W], 1);
            cast(&mut loaded, destroy, &[Target::Object(web)]);
            settled(&mut loaded);
            assert_eq!(loaded.objects.get(web).zone, Zone::Graveyard);
            next_own_upkeep(&mut loaded, actor);
            assert!(!loaded.objects.get(stage).tapped);
            pool(&mut loaded, actor, &[], 2);
            let Decision::CastSpellOrPass {
                activatable_abilities,
                ..
            } = next(&mut loaded)
            else {
                panic!("expected priority");
            };
            let retained = CARD_DEFS[usize::from(copied)].activated_abilities.len();
            assert!(activatable_abilities.contains(&(stage, u8::try_from(retained).unwrap())));
        }
    }
}

#[test]
fn tsabos_web_waits_until_urzas_saga_gains_the_construct_ability() {
    for actor in [P0, P1] {
        let mut state = game(actor);
        put(&mut state, actor, "Tsabo's Web", Zone::Battlefield);
        let saga = put(&mut state, actor, "Urza's Saga", Zone::Hand);
        act(&mut state, Action::PlayLand(saga));
        settled(&mut state);
        assert_eq!(state.objects.get(saga).counters.lore, 1);
        act(&mut state, Action::ActivateManaAbility(saga));
        assert!(state.objects.get(saga).tapped);
        next_own_upkeep(&mut state, actor);
        assert!(!state.objects.get(saga).tapped);

        // The same two lore counters give opposite outcomes if Stifle
        // counters the grant before it resolves.
        pass_until(&mut state, |s| s.step == Step::Main1 && !s.stack.is_empty());
        assert_eq!(state.stack.len(), 1);
        let trigger = Target::StackItem(state.stack[0].v4.stack_item_id);
        for countered in [false, true] {
            let mut branch = reload_mana_game(&state);
            if countered {
                let stifle = put(&mut branch, actor, "Stifle", Zone::Hand);
                pool(&mut branch, actor, &[ManaColor::U], 0);
                cast(&mut branch, stifle, &[trigger]);
            }
            settled(&mut branch);
            assert_eq!(branch.objects.get(saga).counters.lore, 2);
            pool(&mut branch, actor, &[], 2);
            assert_eq!(first_ability_offered(&mut branch, saga), !countered);
            act(&mut branch, Action::ActivateManaAbility(saga));
            assert!(branch.objects.get(saga).tapped);
            next_own_upkeep(&mut branch, actor);
            assert_eq!(branch.objects.get(saga).tapped, !countered);
        }
    }
}

#[test]
fn tsabos_web_distinguishes_a_later_blood_moon_from_alpine_moon_on_saga() {
    for actor in [P0, P1] {
        let mut state = game(actor);
        let saga = saga_after_chapter_two(&mut state, actor);
        put(&mut state, actor, "Tsabo's Web", Zone::Battlefield);
        for alpine in [false, true] {
            let mut branch = state.clone();
            if alpine {
                alpine_moon_naming(&mut branch, actor.opponent(), "Urza's Saga");
            } else {
                cast_from_pool(&mut branch, actor, "Blood Moon", &[ManaColor::R], 2, &[]);
            }
            // Both lands can tap for red. Only Blood Moon leaves the
            // Construct ability granted by the resolved chapter intact.
            pool(&mut branch, actor, &[], 2);
            assert_eq!(first_ability_offered(&mut branch, saga), !alpine);
            act(
                &mut branch,
                Action::ActivateManaAbilityChoice(saga, ManaColor::R),
            );
            assert!(branch.objects.get(saga).tapped);
            assert_eq!(mana(&branch, actor, ManaColor::R), 1);
            let mut loaded = reload_mana_game(&branch);
            next_own_upkeep(&mut loaded, actor);
            assert_eq!(loaded.objects.get(saga).zone, Zone::Battlefield);
            assert_eq!(loaded.objects.get(saga).counters.lore, 2);
            assert_eq!(loaded.objects.get(saga).tapped, !alpine);
        }
    }
}

#[test]
fn naming_a_land_keeps_arenas_mana_ability_but_stops_wastelands_destruction() {
    for actor in [P0, P1] {
        for effect in ["Pithing Needle", "Petrified Hamlet", "Disruptor Flute"] {
            let mut state = game(actor);
            let arena = put(&mut state, actor, "Arena of Glory", Zone::Battlefield);
            name_source(&mut state, actor, effect, "Arena of Glory");
            put(
                &mut state,
                actor.opponent(),
                "Damping Sphere",
                Zone::Battlefield,
            );
            pool(&mut state, actor, &[ManaColor::R], 0);
            let mut loaded = reload_mana_game(&state);
            assert!(first_ability_offered(&mut loaded, arena), "{effect}");
            act(&mut loaded, Action::ActivateAbility(arena, 0));
            check_arena_mana(&loaded, actor, arena, ManaColor::C, 1);

            let mut control = game(actor);
            let land = put(&mut control, actor, "Wasteland", Zone::Battlefield);
            put(
                &mut control,
                actor.opponent(),
                "Ancient Tomb",
                Zone::Battlefield,
            );
            assert!(first_ability_offered(&mut control, land));
            name_source(&mut control, actor, effect, "Wasteland");
            assert!(!first_ability_offered(&mut control, land), "{effect}");
            assert_eq!(
                land_taps(&mut control, land),
                [Action::ActivateManaAbility(land)]
            );
        }

        // Null Rod has no mana exception once Lattice makes Arena an artifact.
        let mut state = game(actor);
        let arena = put(&mut state, actor, "Arena of Glory", Zone::Battlefield);
        put(
            &mut state,
            actor.opponent(),
            "Mycosynth Lattice",
            Zone::Battlefield,
        );
        pool(&mut state, actor, &[ManaColor::R], 0);
        assert!(first_ability_offered(&mut state, arena));
        put(&mut state, actor.opponent(), "Null Rod", Zone::Battlefield);
        assert!(!first_ability_offered(&mut state, arena));
        assert!(land_taps(&mut state, arena).is_empty());
        reject_tap(&state, Action::ActivateAbility(arena, 0));
    }
}

#[test]
fn named_spirit_guides_pay_no_tax_and_need_room_before_exile() {
    for actor in [P0, P1] {
        for (name, color) in [
            ("Elvish Spirit Guide", ManaColor::G),
            ("Simian Spirit Guide", ManaColor::R),
        ] {
            for effect in ["Pithing Needle", "Disruptor Flute", "Anointed Peacekeeper"] {
                let mut state = game(actor);
                let guide = put(&mut state, actor, name, Zone::Hand);
                name_source(&mut state, actor, effect, name);
                assert_eq!(state.players[actor.index()].mana_pool, [0; 6]);
                assert!(
                    first_ability_offered(&mut state, guide),
                    "{effect} named {name}"
                );
                for initial in [0, 254, 255] {
                    let mut branch = state.clone();
                    branch.players[actor.index()].mana_pool[color.pool_index()] = initial;
                    let action = Action::ActivateAbility(guide, 0);
                    if initial == 255 {
                        assert!(!first_ability_offered(&mut branch, guide));
                        reject_tap(&branch, action);
                        continue;
                    }
                    act(&mut branch, action);
                    assert_eq!(branch.objects.get(guide).zone, Zone::Exile);
                    assert_eq!(mana(&branch, actor, color), initial + 1);
                    assert_eq!(branch.priority_player, actor);
                    assert!(branch.stack.is_empty());
                }
            }
        }
    }
}

#[test]
fn arena_reserves_both_taps_bonuses_before_paying_and_only_ordinary_mana_needs_room() {
    for actor in [P0, P1] {
        let mut state = game(actor);
        let arena = put(&mut state, actor, "Arena of Glory", Zone::Battlefield);
        let mountain = put(&mut state, actor, "Mountain", Zone::Battlefield);
        enchant_with_growth(&mut state, actor, arena);
        enchant_with_growth(&mut state, actor, mountain);
        put(
            &mut state,
            actor.opponent(),
            "Damping Sphere",
            Zone::Battlefield,
        );
        let exert = Action::ActivateAbility(arena, 0);
        for green in [253, 254, 255] {
            let mut branch = state.clone();
            branch.players[actor.index()].mana_pool = [0, 0, 0, 0, green, 255];
            assert_eq!(first_ability_offered(&mut branch, arena), green == 253);
            if green > 253 {
                reject_tap(&branch, exert.clone());
                // The first Mountain's Growth would overflow at 254. An
                // unenchanted payer leaves room for Arena's one trigger.
                let plain = put(&mut branch, actor, "Mountain", Zone::Battlefield);
                assert_eq!(first_ability_offered(&mut branch, arena), green == 254);
                if green == 254 {
                    act(&mut branch, exert.clone());
                    assert!(!branch.objects.get(mountain).tapped);
                    assert!(branch.objects.get(plain).tapped);
                    assert_eq!(mana(&branch, actor, ManaColor::G), 255);
                    check_arena_mana(&branch, actor, arena, ManaColor::C, 1);
                }
                continue;
            }
            assert_eq!(
                tap_events(&mut branch, exert.clone()),
                [
                    CommittedEvent::Tap { object: mountain },
                    added(actor, ManaColor::R),
                    added(actor, ManaColor::G),
                    CommittedEvent::Tap { object: arena },
                    added(actor, ManaColor::G),
                ]
            );
            assert_eq!(
                branch.players[actor.index()].mana_pool,
                [0, 0, 0, 0, 255, 255]
            );
            check_arena_mana(&branch, actor, arena, ManaColor::C, 1);
        }

        // Contamination also replaces the Mountain's output. Floating red
        // pays without tapping it, leaving room for exactly one bonus.
        put(
            &mut state,
            actor.opponent(),
            "Contamination",
            Zone::Battlefield,
        );
        state.players[actor.index()].mana_pool = [0, 0, 255, 0, 254, 0];
        assert!(!first_ability_offered(&mut state, arena));
        reject_tap(&state, exert.clone());
        pool(&mut state, actor, &[ManaColor::R], 0);
        assert!(first_ability_offered(&mut state, arena));
        act(&mut state, exert);
        assert!(!state.objects.get(mountain).tapped);
        assert_eq!(
            state.players[actor.index()].mana_pool,
            [0, 0, 255, 0, 255, 0]
        );
        check_arena_mana(&state, actor, arena, ManaColor::B, 1);
    }
}

#[test]
fn arena_uses_academys_forest_tap_only_when_its_blue_surplus_leaves_no_room() {
    use ManaColor::{G, R, U};
    for actor in [P0, P1] {
        let mut state = game(actor);
        let arena = put(&mut state, actor, "Arena of Glory", Zone::Battlefield);
        put(
            &mut state,
            actor.opponent(),
            "Yavimaya, Cradle of Growth",
            Zone::Battlefield,
        );
        for sprawl_count in [1, 2] {
            enchant_with_sprawl(&mut state, actor, arena, U);
            let mut board = state.clone();
            let academy = put(&mut board, actor, "Tolarian Academy", Zone::Battlefield);
            for _ in 0..255 {
                put(&mut board, actor, "Myr Enforcer", Zone::Battlefield);
            }
            // Neither blue nor green pays the red pip until Lattice enters.
            assert!(!first_ability_offered(&mut board, arena));
            put(
                &mut board,
                actor.opponent(),
                "Mycosynth Lattice",
                Zone::Battlefield,
            );
            let mut loaded = reload_mana_game(&board);
            assert!(first_ability_offered(&mut loaded, arena));
            let events = tap_events(&mut loaded, Action::ActivateAbility(arena, 0));
            let mut expected = vec![CommittedEvent::Tap { object: academy }];
            if sprawl_count == 1 {
                // One blue pays for exert, leaving room for one blue trigger.
                expected.push(added(actor, U));
                expected.push(CommittedEvent::ManaAdded {
                    player: actor,
                    colors: vec![U; 254],
                });
            } else {
                // Two triggers require the same land's one-green ability.
                expected.push(added(actor, G));
            }
            expected.push(CommittedEvent::Tap { object: arena });
            expected.push(CommittedEvent::ManaAdded {
                player: actor,
                colors: vec![U; sprawl_count],
            });
            assert_eq!(events, expected);
            let blue = if sprawl_count == 1 { 255 } else { 2 };
            assert_eq!(
                loaded.players[actor.index()].mana_pool,
                [0, blue, 0, 0, 0, 0]
            );
            check_arena_mana(&loaded, actor, arena, R, 2);
        }
    }
}

// This time the Sprawls are on the payer itself. Academy has its full
// printed yield and a one-green tap. Leave just one Myr able to convoke.
fn academy_with_blue_sprawls(actor: PlayerId, count: usize) -> (GameState, ObjectId, ObjectId) {
    let mut state = game(actor);
    let (academy, myr) = add_academy_with_blue_sprawls(&mut state, actor, count);
    (state, academy, myr)
}

fn add_academy_with_blue_sprawls(
    state: &mut GameState,
    actor: PlayerId,
    count: usize,
) -> (ObjectId, ObjectId) {
    let academy = put(state, actor, "Tolarian Academy", Zone::Battlefield);
    put(
        state,
        actor.opponent(),
        "Yavimaya, Cradle of Growth",
        Zone::Battlefield,
    );
    for _ in 0..count {
        enchant_with_sprawl(state, actor, academy, ManaColor::U);
    }
    let myr = put(state, actor, "Myr Enforcer", Zone::Battlefield);
    for _ in 1..255 {
        let other = put(state, actor, "Myr Enforcer", Zone::Battlefield);
        state.objects.get_mut(other).tapped = true;
    }
    (academy, myr)
}

#[test]
fn treasure_cruise_uses_the_academy_grant_before_exiling_an_extra_card() {
    use ManaColor::{G, U};
    for actor in [P0, P1] {
        // Islands pay first. With seven, the green grant pays the last
        // generic mana. With six, the printed tap can pay two and leave
        // room for two Sprawls. A third Sprawl forces one exile instead.
        for (lands, sprawls, tap, exiled, blue) in [
            (8, 2, None, 0, 0),
            (7, 2, Some(G), 0, 2),
            (6, 2, Some(U), 0, 255),
            (6, 3, Some(G), 1, 3),
        ] {
            let mut state = game(actor);
            let islands = (0..lands)
                .map(|_| put(&mut state, actor, "Island", Zone::Battlefield))
                .collect::<Vec<_>>();
            let (academy, _) = add_academy_with_blue_sprawls(&mut state, actor, sprawls);
            let cruise = put(&mut state, actor, "Treasure Cruise", Zone::Hand);
            let fuel =
                ["Mountain", "Forest"].map(|name| put(&mut state, actor, name, Zone::Graveyard));
            let cost = &CARD_DEFS[state.objects.get(cruise).card_def as usize].cost;
            let (plan, delved) = mana::delve_payment_plan(cost, 0, actor, &state, false).unwrap();
            let mut expected = islands.iter().map(|&id| (id, U)).collect::<Vec<_>>();
            if let Some(color) = tap {
                expected.push((academy, color));
            }
            assert_eq!(plan.taps, expected);
            assert_eq!(plan.granted_taps.contains(&academy), tap == Some(G));
            assert_eq!(delved.as_slice(), &fuel[..exiled]);

            // The live cast independently chooses the smallest payable
            // exile count. Check the actual debit and graveyard after reload.
            cast(&mut state, cruise, &[]);
            assert!(matches!(next(&mut state), Decision::CastSpellOrPass { .. }));
            let mut loaded = reload_mana_game(&state);
            assert_eq!(loaded.stack.last().unwrap().source, cruise);
            assert!(islands.iter().all(|&id| loaded.objects.get(id).tapped));
            assert_eq!(loaded.objects.get(academy).tapped, tap.is_some());
            let paid = &loaded.players[actor.index()];
            assert_eq!(paid.mana_pool, [0, blue, 0, 0, 0, 0]);
            assert_eq!(paid.graveyard.as_slice(), &fuel[exiled..]);
            assert!(fuel[..exiled]
                .iter()
                .all(|&id| loaded.objects.get(id).zone == Zone::Exile));
            settled(&mut loaded);
            assert_eq!(loaded.players[actor.index()].hand.len(), 3);
        }
    }
}

#[test]
fn academy_retries_its_forest_tap_only_when_its_own_sprawls_overflow() {
    use ManaColor::{G, U};
    for actor in [P0, P1] {
        for count in [1, 2] {
            let (mut state, academy, _) = academy_with_blue_sprawls(actor, count);
            let ring = put(&mut state, actor, "Sol Ring", Zone::Hand);
            let ponder = put(&mut state, actor, "Ponder", Zone::Hand);
            let mut game = reload_mana_game(&state);
            // Green can pay the generic cost, never the blue pip.
            assert_eq!(castable(&mut game, ponder), count == 1);
            let cost = &CARD_DEFS[game.objects.get(ring).card_def as usize].cost;
            let plan = mana::can_pay(cost, 0, actor, &game).unwrap();
            let color = if count == 1 { U } else { G };
            assert_eq!(plan.taps, [(academy, color)]);
            if count == 1 {
                assert!(plan.granted_taps.is_empty());
            } else {
                assert_eq!(plan.granted_taps, [academy]);
            }
            let start = game.engine.event_history.len();
            cast(&mut game, ring, &[]);
            assert!(matches!(next(&mut game), Decision::CastSpellOrPass { .. }));
            let loaded = reload_mana_game(&game);
            assert_eq!(loaded.stack.last().unwrap().source, ring);
            assert!(loaded.objects.get(academy).tapped);
            let events = loaded
                .engine
                .event_history
                .range_v2(start..)
                .iter()
                .filter(|event| {
                    matches!(
                        event,
                        CommittedEvent::Tap { .. } | CommittedEvent::ManaAdded { .. }
                    )
                })
                .cloned()
                .collect::<Vec<_>>();
            let mut expected = vec![
                CommittedEvent::Tap { object: academy },
                added(actor, color),
                CommittedEvent::ManaAdded {
                    player: actor,
                    colors: vec![U; count],
                },
            ];
            if count == 1 {
                expected.push(CommittedEvent::ManaAdded {
                    player: actor,
                    colors: vec![U; 254],
                });
            }
            assert_eq!(events, expected);
            let blue = if count == 1 { 255 } else { 2 };
            assert_eq!(
                loaded.players[actor.index()].mana_pool,
                [0, blue, 0, 0, 0, 0]
            );
        }
    }
}

#[test]
fn abundant_growth_can_supply_the_same_blue_pip_as_an_overflowing_academy() {
    use ManaColor::{G, U};
    for actor in [P0, P1] {
        let (mut state, academy, _) = academy_with_blue_sprawls(actor, 2);
        let ponder = put(&mut state, actor, "Ponder", Zone::Hand);
        // Yavimaya grants green only. A plain blue tap needs its own grant.
        reject_tap(&state, Action::CastSpell(ponder));
        cast_from_pool(
            &mut state,
            actor,
            "Abundant Growth",
            &[G],
            0,
            &[Target::Object(academy)],
        );
        let mut game = reload_mana_game(&state);
        let cost = &CARD_DEFS[game.objects.get(ponder).card_def as usize].cost;
        let plan = mana::can_pay_spell(cost, 0, actor, &game, false).unwrap();
        assert_eq!(plan.taps, [(academy, U)]);
        assert_eq!(plan.granted_taps, [academy]);
        assert_eq!(plan.surplus, [0; 6]);
        cast(&mut game, ponder, &[]);
        assert!(matches!(next(&mut game), Decision::CastSpellOrPass { .. }));
        assert_eq!(game.stack.last().unwrap().source, ponder);
        assert!(game.objects.get(academy).tapped);
        assert_eq!(game.players[actor.index()].mana_pool, [0, 2, 0, 0, 0, 0]);
    }
}

#[test]
fn academy_grant_keeps_other_payments_first_and_still_checks_trigger_room() {
    use ManaColor::U;
    for actor in [P0, P1] {
        let (mut state, academy, _) = academy_with_blue_sprawls(actor, 2);
        let mut other = state.clone();
        let mountain = put(&mut other, actor, "Mountain", Zone::Battlefield);
        let ring = put(&mut other, actor, "Sol Ring", Zone::Hand);
        cast(&mut other, ring, &[]);
        assert!(matches!(next(&mut other), Decision::CastSpellOrPass { .. }));
        assert!(!other.objects.get(academy).tapped);
        assert!(other.objects.get(mountain).tapped);
        assert_eq!(other.players[actor.index()].mana_pool, [0; 6]);

        // Paying a green pip leaves all the floating blue in the pool.
        let elves = put(&mut state, actor, "Llanowar Elves", Zone::Hand);
        state.players[actor.index()].mana_pool[U.pool_index()] = 254;
        assert!(!castable(&mut state, elves));
        reject_tap(&state, Action::CastSpell(elves));
        state.players[actor.index()].mana_pool[U.pool_index()] = 253;
        cast(&mut state, elves, &[]);
        assert!(matches!(next(&mut state), Decision::CastSpellOrPass { .. }));
        assert!(state.objects.get(academy).tapped);
        assert_eq!(mana(&state, actor, U), 255);
    }
}

#[test]
fn academy_keeps_both_spell_balances_ahead_of_the_granted_tap() {
    use ManaColor::{G, R, U};
    // Walking Ballista at X = 128 under Sphere of Resistance costs 257.
    // Arena leaves 254 ordinary and two tagged red. Academy must pay one
    // with the full balance or two with the capped balance.
    let cost = mana::Cost {
        pips: &[],
        generic: 1,
        x_count: 2,
    };
    for actor in [P0, P1] {
        for (sprawls, tap, red_left, blue_left) in [(1, U, 0, 255), (2, U, 1, 255), (3, G, 0, 3)] {
            let (mut state, academy, _) = academy_with_blue_sprawls(actor, sprawls);
            let arena = put(&mut state, actor, "Arena of Glory", Zone::Battlefield);
            state.players[actor.index()].mana_pool[R.pool_index()] = 255;
            act(&mut state, Action::ActivateAbility(arena, 0));
            check_arena_mana(&state, actor, arena, R, 2);
            assert_eq!(mana(&state, actor, R), 254);
            put(
                &mut state,
                actor.opponent(),
                "Sphere of Resistance",
                Zone::Battlefield,
            );
            let ballista = put(&mut state, actor, "Walking Ballista", Zone::Hand);
            let plan = mana::can_pay_spell(&cost, 128, actor, &state, true).unwrap();
            assert_eq!(plan.taps, [(academy, tap)]);
            assert_eq!(plan.granted_taps.contains(&academy), tap == G);
            assert_eq!(plan.restricted_pool_used, [0, 1]);
            assert_eq!(plan.pool_used[R.pool_index()], 254 - red_left);
            assert_eq!(
                mana::can_pay_combined_spell(&[&cost], 128, actor, &state, true),
                Some(plan)
            );

            cast(&mut state, ballista, &[]);
            assert!(matches!(
                next(&mut state),
                Decision::ChooseEffectOption { option_count, .. } if option_count > 128
            ));
            let mut loaded = reload_mana_game(&state);
            act(&mut loaded, Action::ChooseEffectOption(128));
            assert!(matches!(
                next(&mut loaded),
                Decision::CastSpellOrPass { .. }
            ));
            let item = loaded.stack.last().unwrap();
            assert_eq!(item.source, ballista);
            assert_eq!(item.v4.x_value, 128);
            assert!(loaded.objects.get(academy).tapped);
            let paid = &loaded.players[actor.index()];
            assert!(paid.restricted_mana_pool.0.is_empty());
            assert_eq!(paid.mana_pool, [0, blue_left, 0, red_left, 0, 0]);
        }
    }
}

#[test]
fn academy_grant_pays_for_exert_after_its_own_sprawls_rule_out_blue() {
    use ManaColor::{G, R, U};
    for actor in [P0, P1] {
        let (mut state, academy, _) = academy_with_blue_sprawls(actor, 2);
        let arena = put(&mut state, actor, "Arena of Glory", Zone::Battlefield);
        assert!(!first_ability_offered(&mut state, arena));
        put(
            &mut state,
            actor.opponent(),
            "Mycosynth Lattice",
            Zone::Battlefield,
        );
        assert!(first_ability_offered(&mut state, arena));
        assert_eq!(
            tap_events(&mut state, Action::ActivateAbility(arena, 0)),
            [
                CommittedEvent::Tap { object: academy },
                added(actor, G),
                CommittedEvent::ManaAdded {
                    player: actor,
                    colors: vec![U, U]
                },
                CommittedEvent::Tap { object: arena },
            ]
        );
        let loaded = reload_mana_game(&state);
        assert_eq!(loaded.players[actor.index()].mana_pool, [0, 2, 0, 0, 0, 0]);
        check_arena_mana(&loaded, actor, arena, R, 2);
    }
}

fn convoke_meeting_after_reload(
    state: &mut GameState,
    actor: PlayerId,
    convoker: ObjectId,
) -> GameState {
    use engine::CastMode;
    let meeting = put(state, actor, "Meeting of Minds", Zone::Hand);
    cast(state, meeting, &[]);
    assert!(matches!(next(state), Decision::ChooseCastMode { .. }));
    act(state, Action::ChooseCastMode(CastMode::Alternative));
    assert!(matches!(
        next(state),
        Decision::ChooseEffectTargets { legal_targets, can_finish: false, .. }
            if legal_targets == [Target::Object(convoker)]
    ));
    act(state, Action::ChooseEffectTarget(Target::Object(convoker)));
    let mut loaded = reload_mana_game(state);
    act(&mut loaded, Action::FinishEffectSelection);
    assert!(matches!(
        next(&mut loaded),
        Decision::CastSpellOrPass { .. }
    ));
    assert_eq!(loaded.stack.last().unwrap().source, meeting);
    assert!(loaded.objects.get(convoker).tapped);
    loaded
}

#[test]
fn academy_grant_keeps_convoke_separate_from_the_mana_tap() {
    for actor in [P0, P1] {
        let (mut state, academy, myr) = academy_with_blue_sprawls(actor, 2);
        // Paying two generic with blue leaves room for both triggers.
        // Convoking one of them leaves only one for Academy to pay.
        pool(&mut state, actor, &[ManaColor::U], 1);
        let loaded = convoke_meeting_after_reload(&mut state, actor, myr);
        assert!(loaded.objects.get(academy).tapped);
        assert_eq!(loaded.players[actor.index()].mana_pool, [0, 2, 0, 0, 0, 0]);
    }
}

#[test]
fn convoke_keeps_a_payable_generic_assignment_before_retrying_the_grant() {
    for actor in [P0, P1] {
        // The Faerie can pay U or one generic. With one Sprawl the
        // Mountains and printed tap pay three generic. With two or three,
        // Academy alone can pay 2U. Only the fourth forces the green grant.
        for (sprawls, tap_mountains, blue) in [
            (1, true, 255),
            (2, false, 254),
            (3, false, 255),
            (4, true, 4),
        ] {
            let mut state = game(actor);
            let mountains = [0, 1].map(|_| put(&mut state, actor, "Mountain", Zone::Battlefield));
            let (academy, myr) = add_academy_with_blue_sprawls(&mut state, actor, sprawls);
            state.objects.get_mut(myr).tapped = true;
            let faerie = put(&mut state, actor, "Faerie Miscreant", Zone::Battlefield);
            let loaded = convoke_meeting_after_reload(&mut state, actor, faerie);
            assert!(loaded.objects.get(academy).tapped);
            for land in mountains {
                assert_eq!(loaded.objects.get(land).tapped, tap_mountains);
            }
            assert_eq!(
                loaded.players[actor.index()].mana_pool,
                [0, blue, 0, 0, 0, 0]
            );
        }
    }
}

#[test]
fn arena_pays_before_sprawl_returns_red_to_a_full_pool() {
    for actor in [P0, P1] {
        let mut state = game(actor);
        let arena = put(&mut state, actor, "Arena of Glory", Zone::Battlefield);
        put(
            &mut state,
            actor.opponent(),
            "Yavimaya, Cradle of Growth",
            Zone::Battlefield,
        );
        enchant_with_sprawl(&mut state, actor, arena, ManaColor::R);
        let mut tagged = state.clone();
        state.players[actor.index()].mana_pool[ManaColor::R.pool_index()] = 255;
        assert!(first_ability_offered(&mut state, arena));
        act(&mut state, Action::ActivateAbility(arena, 0));
        assert_eq!(mana(&state, actor, ManaColor::R), 255);
        check_arena_mana(&state, actor, arena, ManaColor::R, 2);

        // Floating Arena mana is normally spent first, but that would
        // leave no room for the Sprawl trigger in the ordinary pool.
        let first = put(&mut tagged, actor, "Arena of Glory", Zone::Battlefield);
        pool(&mut tagged, actor, &[ManaColor::R], 0);
        act(&mut tagged, Action::ActivateAbility(first, 0));
        tagged.players[actor.index()].mana_pool[ManaColor::R.pool_index()] = 255;
        assert!(first_ability_offered(&mut tagged, arena));
        act(&mut tagged, Action::ActivateAbility(arena, 0));
        assert_eq!(mana(&tagged, actor, ManaColor::R), 255);
        let units = &tagged.players[actor.index()].restricted_mana_pool.0;
        assert_eq!(
            units.iter().map(|u| u.source.object).collect::<Vec<_>>(),
            [first, first, arena, arena]
        );
    }
}

#[test]
fn arena_can_pay_for_another_exert_with_powerstone_mana_also_floating() {
    for actor in [P0, P1] {
        let mut state = game(actor);
        let first = put(&mut state, actor, "Arena of Glory", Zone::Battlefield);
        let second = put(&mut state, actor, "Arena of Glory", Zone::Battlefield);
        let stone = put(
            &mut state,
            actor,
            "The Mightstone and Weakstone",
            Zone::Battlefield,
        );
        act(&mut state, Action::ActivateManaAbility(stone));
        pool(&mut state, actor, &[ManaColor::R], 0);
        act(&mut state, Action::ActivateAbility(first, 0));
        let mut loaded = reload_mana_game(&state);
        assert!(first_ability_offered(&mut loaded, second));
        act(&mut loaded, Action::ActivateAbility(second, 0));
        let seat = &loaded.players[actor.index()];
        assert_eq!(seat.mana_pool, [0; 6]);
        let sources = seat
            .restricted_mana_pool
            .0
            .iter()
            .map(|unit| (unit.source.object, unit.color))
            .collect::<Vec<_>>();
        assert_eq!(
            sources,
            [
                (stone, ManaColor::C),
                (stone, ManaColor::C),
                (first, ManaColor::R),
                (second, ManaColor::R),
                (second, ManaColor::R),
            ]
        );
    }
}

#[test]
fn contamination_keeps_hatcherys_paid_counter_beside_hamlets_free_black_tap() {
    use mtg_kernel::eternal_legacy_e9a_v1::statics::hatchling_counters;
    for actor in [P0, P1] {
        let mut state = game(actor);
        name_with_hamlet(&mut state, actor, "Eumidian Hatchery");
        let land = put(&mut state, actor, "Eumidian Hatchery", Zone::Battlefield);
        enchant_with_growth(&mut state, actor, land);
        let paid = Action::ActivateReplacedManaAbilityV1(land, Printed(ManaColor::B), None);
        reject_tap(&state, paid.clone());
        put(
            &mut state,
            actor.opponent(),
            "Contamination",
            Zone::Battlefield,
        );
        let free = Action::ActivateManaAbility(land);
        let expected = [free.clone(), paid.clone()];
        assert_eq!(land_taps(&mut state, land), expected);
        let mut restored = reload_mana_game(&state);
        assert_eq!(land_taps(&mut restored, land), expected);
        reject_tap(
            &state,
            Action::ActivateReplacedManaAbilityV1(land, Printed(ManaColor::C), None),
        );
        reject_tap(
            &state,
            Action::ActivateReplacedManaAbilityV1(land, Printed(ManaColor::B), Some(land)),
        );
        for (mut game, action, cost) in [(state.clone(), free, 0), (restored, paid.clone(), 1)] {
            let mut events = vec![CommittedEvent::Tap { object: land }];
            if cost == 1 {
                events.push(CommittedEvent::LifeLoss {
                    player: actor,
                    amount: 1,
                });
            }
            events.extend([added(actor, ManaColor::B), added(actor, ManaColor::G)]);
            assert_eq!(tap_events(&mut game, action), events);
            assert_eq!(game.players[actor.index()].life, 20 - cost);
            assert_eq!(game.players[actor.index()].mana_pool, [0, 0, 1, 0, 1, 0]);
            assert_eq!(
                i32::from(hatchling_counters(&reload_mana_game(&game), land)),
                cost
            );
        }
        state.players[actor.index()].mana_pool[ManaColor::G.pool_index()] = 255;
        assert!(land_taps(&mut state, land).is_empty());
        reject_tap(&state, paid);
    }
}

#[test]
fn contamination_prices_the_filter_before_reserving_black_and_each_trigger() {
    for actor in [P0, P1] {
        let mut state = game(actor);
        let land = put(&mut state, actor, "Skycloud Expanse", Zone::Battlefield);
        enchant_with_growth(&mut state, actor, land);
        enchant_with_growth(&mut state, actor, land);
        put(
            &mut state,
            actor.opponent(),
            "Contamination",
            Zone::Battlefield,
        );
        let tap = Action::ActivateManaAbility(land);
        assert!(land_taps(&mut state, land).is_empty());
        for initial in [[0, 0, 255, 0, 254, 0], [0, 0, 255, 0, 0, 1]] {
            // Either Growth will overflow, or the generic payment will
            // spend colorless first, leaving no room for the incoming B.
            state.players[actor.index()].mana_pool = initial;
            assert!(land_taps(&mut state, land).is_empty());
            reject_tap(&state, tap.clone());
        }
        for green in [0, 253] {
            let mut game = state.clone();
            game.players[actor.index()].mana_pool = [0, 0, 255, 0, green, 0];
            assert_eq!(
                land_taps(&mut game, land).as_slice(),
                std::slice::from_ref(&tap)
            );
            let mut loaded = reload_mana_game(&game);
            assert_eq!(
                tap_events(&mut loaded, tap.clone()),
                [
                    CommittedEvent::Tap { object: land },
                    added(actor, ManaColor::B),
                    CommittedEvent::ManaAdded {
                        player: actor,
                        colors: vec![ManaColor::G; 2],
                    },
                ]
            );
            assert_eq!(
                loaded.players[actor.index()].mana_pool,
                [0, 0, 255, 0, green + 2, 0]
            );
        }
    }
}

#[test]
fn contamination_keeps_the_paid_filter_addressable_when_only_it_fits() {
    for actor in [P0, P1] {
        let mut state = game(actor);
        let land = put(
            &mut state,
            actor,
            "Talon Gates of Madara",
            Zone::Battlefield,
        );
        put(&mut state, actor, "Contamination", Zone::Battlefield);
        let paid = Action::ActivateReplacedManaAbilityV1(land, Printed(ManaColor::W), None);
        let free = Action::ActivateManaAbility(land);
        assert_eq!(
            land_taps(&mut state, land).as_slice(),
            std::slice::from_ref(&free)
        );
        state.players[actor.index()].mana_pool[ManaColor::B.pool_index()] = 254;
        assert_eq!(land_taps(&mut state, land), [free.clone(), paid.clone()]);
        let mut ordinary = state.clone();
        act(&mut ordinary, free.clone());
        assert_eq!(mana(&ordinary, actor, ManaColor::B), 255);
        state.players[actor.index()].mana_pool[ManaColor::B.pool_index()] = 255;
        assert_eq!(
            land_taps(&mut state, land).as_slice(),
            std::slice::from_ref(&paid)
        );
        reject_tap(&state, free);
        reject_tap(
            &state,
            Action::ActivateReplacedManaAbilityV1(land, Printed(ManaColor::U), None),
        );
        assert_eq!(
            tap_events(&mut state, paid),
            [
                CommittedEvent::Tap { object: land },
                added(actor, ManaColor::B)
            ]
        );
        assert_eq!(state.players[actor.index()].mana_pool, [0, 0, 255, 0, 0, 0]);
    }
}

#[test]
fn workshop_floats_in_its_own_pool_through_reload_at_the_ordinary_limit() {
    for actor in [P0, P1] {
        let mut state = game(actor);
        let land = put(&mut state, actor, "Mishra's Workshop", Zone::Battlefield);
        enchant_with_growth(&mut state, actor, land);
        let action = Action::ActivateManaAbility(land);
        for (contaminated, color, count) in [(false, ManaColor::C, 3), (true, ManaColor::B, 1)] {
            let mut game = state.clone();
            if contaminated {
                put(&mut game, actor, "Contamination", Zone::Battlefield);
                game.players[actor.index()].mana_pool = [0, 0, 255, 0, 255, 0];
                assert!(land_taps(&mut game, land).is_empty());
                reject_tap(&game, action.clone());
            }
            game.players[actor.index()].mana_pool = [0, 0, 255, 0, 254, 0];
            assert_eq!(
                land_taps(&mut game, land).as_slice(),
                std::slice::from_ref(&action)
            );
            assert_eq!(
                tap_events(&mut game, action.clone()),
                [
                    CommittedEvent::Tap { object: land },
                    CommittedEvent::ManaAdded {
                        player: actor,
                        colors: vec![color; count]
                    },
                    added(actor, ManaColor::G),
                ]
            );
            let restored = reload_mana_game(&game);
            let seat = &restored.players[actor.index()];
            assert_eq!(seat.mana_pool, [0, 0, 255, 0, 255, 0]);
            assert_eq!(seat.restricted_mana_pool.0.len(), count);
            for unit in &seat.restricted_mana_pool.0 {
                assert_eq!(unit.color, color);
                assert_eq!(unit.source.object, land);
                assert_eq!(
                    unit.source.zone_change_count,
                    restored.objects.get(land).zone_change_count
                );
                assert_eq!(unit.source_card_def, restored.objects.get(land).card_def);
                assert_eq!(
                    unit.restriction,
                    mtg_kernel::card_def::ManaSpendRestrictionDef::ArtifactSpellV1
                );
            }
        }
    }
}

#[test]
fn contamination_keeps_creature_sacrifices_explicit_and_out_of_automatic_payment() {
    for actor in [P0, P1] {
        for (name, color) in [
            ("Phyrexian Tower", ManaColor::B),
            ("Lazotep Quarry", ManaColor::W),
        ] {
            let mut state = game(actor);
            let land = put(&mut state, actor, name, Zone::Battlefield);
            let creature = put(&mut state, actor, "Faerie Miscreant", Zone::Battlefield);
            let other = put(
                &mut state,
                actor.opponent(),
                "Faerie Miscreant",
                Zone::Battlefield,
            );
            put(&mut state, actor, "Contamination", Zone::Battlefield);
            let ritual = put(&mut state, actor, "Dark Ritual", Zone::Hand);
            let sacrifice =
                |target| Action::ActivateReplacedManaAbilityV1(land, Printed(color), target);
            let free = Action::ActivateManaAbility(land);
            let paid = sacrifice(Some(creature));
            assert_eq!(land_taps(&mut state, land), [free.clone(), paid.clone()]);
            reject_tap(&state, sacrifice(None));
            reject_tap(&state, sacrifice(Some(other)));
            reject_tap(
                &state,
                Action::ActivateManaAbilityWithCostTarget(land, ManaColor::B, creature),
            );
            let mut chosen = reload_mana_game(&state);
            act(&mut chosen, paid);
            assert_eq!(chosen.objects.get(creature).zone, Zone::Graveyard);
            assert_eq!(chosen.objects.get(other).zone, Zone::Battlefield);
            assert_eq!(chosen.players[actor.index()].mana_pool, [0, 0, 1, 0, 0, 0]);
            assert!(chosen.objects.get(land).tapped);
            for manual in [false, true] {
                let mut game = state.clone();
                if manual {
                    act(&mut game, free.clone());
                }
                cast(&mut game, ritual, &[]);
                settled(&mut game);
                assert!(game.objects.get(land).tapped);
                assert_eq!(game.objects.get(creature).zone, Zone::Battlefield);
                assert_eq!(game.players[actor.index()].mana_pool, [0, 0, 3, 0, 0, 0]);
            }
        }
    }
}

#[test]
fn contamination_counts_only_the_cubs_left_after_the_land_pays_its_cost() {
    for actor in [P0, P1] {
        for (name, color) in [
            ("Phyrexian Tower", ManaColor::B),
            ("Lazotep Quarry", ManaColor::W),
        ] {
            let mut state = game(actor);
            let land = put(&mut state, actor, name, Zone::Battlefield);
            let cub = put(&mut state, actor, "Badgermole Cub", Zone::Hand);
            pool(&mut state, actor, &[ManaColor::G], 1);
            cast(&mut state, cub, &[]);
            settled_choosing_first(&mut state);
            assert!(engine::object_has_type(
                &state,
                land,
                mtg_kernel::card_def::CardType::Creature
            ));
            let other = put(&mut state, actor, "Faerie Miscreant", Zone::Battlefield);
            put(
                &mut state,
                actor.opponent(),
                "Contamination",
                Zone::Battlefield,
            );
            let sacrifice =
                |id| Action::ActivateReplacedManaAbilityV1(land, Printed(color), Some(id));
            for remaining in [0, 1] {
                let mut game = state.clone();
                if remaining == 1 {
                    put(&mut game, actor, "Badgermole Cub", Zone::Battlefield);
                }
                // Exactly enough room for the surviving Cubs. Keeping all
                // of them would require one more green than the pool holds.
                game.players[actor.index()].mana_pool = [0, 0, 0, 0, 255 - remaining, 0];
                let taps = land_taps(&mut game, land);
                assert!(taps.contains(&sacrifice(cub)));
                for unavailable in [Action::ActivateManaAbility(land), sacrifice(other)] {
                    assert!(!taps.contains(&unavailable));
                    reject_tap(&game, unavailable);
                }
                let mut loaded = reload_mana_game(&game);
                act(&mut loaded, sacrifice(cub));
                assert_eq!(loaded.objects.get(cub).zone, Zone::Graveyard);
                assert_eq!(loaded.objects.get(other).zone, Zone::Battlefield);
                assert!(loaded.objects.get(land).tapped);
                assert_eq!(
                    loaded.players[actor.index()].mana_pool,
                    [0, 0, 1, 0, 255, 0]
                );
            }
        }
    }
}

#[test]
fn contamination_replaces_both_crevice_outputs_but_keeps_the_sacrifice() {
    for actor in [P0, P1] {
        let mut state = game(actor);
        let land = put(&mut state, actor, "Geothermal Crevice", Zone::Battlefield);
        put(&mut state, actor, "Contamination", Zone::Battlefield);
        let free = Action::ActivateManaAbility(land);
        let paid = Action::ActivateReplacedManaAbilityV1(land, Printed(ManaColor::B), None);
        assert_eq!(land_taps(&mut state, land), [free.clone(), paid.clone()]);
        for (action, zone) in [(free, Zone::Battlefield), (paid, Zone::Graveyard)] {
            let mut loaded = reload_mana_game(&state);
            act(&mut loaded, action);
            assert_eq!(loaded.objects.get(land).zone, zone);
            assert_eq!(loaded.players[actor.index()].mana_pool, [0, 0, 1, 0, 0, 0]);
        }
    }
}

#[test]
fn contamination_merges_caverns_free_taps_and_preserves_its_spending_rule() {
    use mtg_kernel::card_def::{ManaSpendRestrictionDef, Subtype};
    for actor in [P0, P1] {
        let mut state = game(actor);
        put(&mut state, actor, "Faerie Miscreant", Zone::Hand);
        let land = put(&mut state, actor, "Cavern of Souls", Zone::Hand);
        act(&mut state, Action::PlayLand(land));
        let options = mtg_kernel::eternal_cards_v1::e3::cavern_type_options(&state, actor);
        let index = options
            .iter()
            .position(|s| s.same_subtype_as(Subtype::Faerie))
            .unwrap();
        act(
            &mut state,
            Action::ChooseEffectOption(u16::try_from(index).unwrap()),
        );
        settled(&mut state);
        put(
            &mut state,
            actor.opponent(),
            "Yavimaya, Cradle of Growth",
            Zone::Battlefield,
        );
        put(
            &mut state,
            actor.opponent(),
            "Contamination",
            Zone::Battlefield,
        );
        let ritual = put(&mut state, actor, "Dark Ritual", Zone::Hand);
        let free = Action::ActivateManaAbility(land);
        let typed = Action::ActivateReplacedManaAbilityV1(land, Restricted(ManaColor::W), None);
        assert_eq!(land_taps(&mut state, land), [free.clone(), typed.clone()]);
        reject_tap(&state, Action::ActivateLandTypeManaV1(land, ManaColor::B));
        let mut ordinary = state.clone();
        act(&mut ordinary, free);
        assert!(castable(&mut ordinary, ritual));
        assert!(ordinary.players[actor.index()]
            .restricted_mana_pool
            .0
            .is_empty());
        for initial in [0, 255] {
            let mut chosen = state.clone();
            chosen.players[actor.index()].mana_pool[ManaColor::B.pool_index()] = initial;
            assert_eq!(
                tap_events(&mut chosen, typed.clone()),
                [
                    CommittedEvent::Tap { object: land },
                    added(actor, ManaColor::B)
                ]
            );
            let mut loaded = reload_mana_game(&chosen);
            let seat = &loaded.players[actor.index()];
            assert_eq!(seat.mana_pool, [0, 0, initial, 0, 0, 0]);
            assert_eq!(seat.restricted_mana_pool.0.len(), 1);
            let unit = &seat.restricted_mana_pool.0[0];
            assert_eq!(unit.color, ManaColor::B);
            assert_eq!(
                unit.restriction,
                ManaSpendRestrictionDef::CreatureSpellOfChosenTypeV1
            );
            assert_eq!(unit.source.object, land);
            assert_eq!(castable(&mut loaded, ritual), initial > 0);
        }
    }
}

// ---- Damping Sphere keeps the ability behind a one-colorless output -----------------

#[test]
fn sphere_keeps_every_tower_sacrifice_and_never_chooses_one_for_payment() {
    for actor in [P0, P1] {
        let mut state = game(actor);
        let tower = put(&mut state, actor, "Phyrexian Tower", Zone::Battlefield);
        let first = put(&mut state, actor, "Faerie Miscreant", Zone::Battlefield);
        let second = put(&mut state, actor, "Faerie Miscreant", Zone::Battlefield);
        let other = put(
            &mut state,
            actor.opponent(),
            "Faerie Miscreant",
            Zone::Battlefield,
        );
        let ring = put(&mut state, actor, "Sol Ring", Zone::Hand);
        let sphere = put(
            &mut state,
            actor.opponent(),
            "Damping Sphere",
            Zone::Battlefield,
        );
        let free = Action::ActivateManaAbility(tower);
        let pay =
            |id| Action::ActivateReplacedManaAbilityV1(tower, Printed(ManaColor::B), Some(id));
        let expected = [free.clone(), pay(first), pay(second)];
        assert_eq!(land_taps(&mut state, tower), expected);
        let mut loaded = reload_mana_game(&state);
        assert_eq!(land_taps(&mut loaded, tower), expected);
        reject_tap(&loaded, pay(other));
        reject_tap(
            &loaded,
            Action::ActivateReplacedManaAbilityV1(tower, Printed(ManaColor::B), None),
        );
        reject_tap(
            &loaded,
            Action::ActivateManaAbilityWithCostTarget(tower, ManaColor::B, first),
        );
        for (victim, survivor) in [(first, second), (second, first)] {
            let mut chosen = loaded.clone();
            let events = tap_events(&mut chosen, pay(victim));
            let sacrificed = events
                .iter()
                .position(
                    |e| matches!(e, CommittedEvent::Sacrificed { object, .. } if *object == victim),
                )
                .unwrap();
            let left = events.iter().position(|e| {
                matches!(e, CommittedEvent::ZoneChange { object, to: Zone::Graveyard, .. } if *object == victim)
            }).unwrap();
            assert_eq!(events[0], CommittedEvent::Tap { object: tower });
            assert!(0 < sacrificed && sacrificed < left);
            assert_eq!(events[left + 1..], [added(actor, ManaColor::C)]);
            assert_eq!(chosen.objects.get(victim).zone, Zone::Graveyard);
            assert_eq!(chosen.objects.get(survivor).zone, Zone::Battlefield);
            assert_eq!(chosen.players[actor.index()].mana_pool, [0, 0, 0, 0, 0, 1]);
            cast(&mut chosen, ring, &[]);
            settled(&mut chosen);
            assert_eq!(chosen.objects.get(ring).zone, Zone::Battlefield);
            assert_eq!(chosen.players[actor.index()].mana_pool, [0; 6]);
        }
        for manual in [false, true] {
            let mut game = loaded.clone();
            if manual {
                act(&mut game, free.clone());
            }
            cast(&mut game, ring, &[]);
            settled(&mut game);
            assert!(game.objects.get(tower).tapped);
            assert_eq!(game.objects.get(ring).zone, Zone::Battlefield);
            assert_eq!(game.players[actor.index()].mana_pool, [0; 6]);
            for id in [first, second] {
                assert_eq!(game.objects.get(id).zone, Zone::Battlefield);
            }
        }
        event::propose_and_commit(
            &mut loaded,
            ProposedEvent::zone_change(sphere, Zone::Graveyard),
        );
        reject_tap(&loaded, pay(first));
        act(
            &mut loaded,
            Action::ActivateManaAbilityWithCostTarget(tower, ManaColor::B, first),
        );
        assert_eq!(mana(&loaded, actor, ManaColor::B), 2);
    }
}

#[test]
fn tower_checks_black_space_when_karns_animated_sphere_is_the_sacrifice() {
    for actor in [P0, P1] {
        let mut state = game(actor);
        let karn = cast_from_pool(&mut state, actor, "Karn, the Great Creator", &[], 4, &[]);
        let sphere = put(&mut state, actor, "Damping Sphere", Zone::Battlefield);
        let tower = put(&mut state, actor, "Phyrexian Tower", Zone::Battlefield);
        act(&mut state, Action::ActivateAbility(karn, 0));
        let target = Target::Object(sphere);
        match next(&mut state) {
            Decision::ChooseEffectTargets { legal_targets, .. } => {
                assert!(legal_targets.contains(&target));
                act(&mut state, Action::ChooseEffectTarget(target));
            }
            other => panic!("expected Karn's optional target, got {other:?}"),
        }
        settled(&mut state);
        assert!(engine::object_has_type(
            &state,
            sphere,
            mtg_kernel::card_def::CardType::Creature
        ));

        let sacrifice =
            Action::ActivateReplacedManaAbilityV1(tower, Printed(ManaColor::B), Some(sphere));
        // Paying the cost removes the only Sphere. Even a full C pool
        // fits this tap, but the original BB needs two black slots.
        state.players[actor.index()].mana_pool = [0, 0, 253, 0, 0, 255];
        assert_eq!(
            land_taps(&mut state, tower).as_slice(),
            std::slice::from_ref(&sacrifice)
        );
        let mut paid = reload_mana_game(&state);
        let events = tap_events(&mut paid, sacrifice.clone());
        assert!(events.contains(&CommittedEvent::ManaAdded {
            player: actor,
            colors: vec![ManaColor::B, ManaColor::B],
        }));
        assert_eq!(paid.objects.get(sphere).zone, Zone::Graveyard);
        assert_eq!(
            paid.players[actor.index()].mana_pool,
            [0, 0, 255, 0, 0, 255]
        );

        state.players[actor.index()].mana_pool = [0, 0, 254, 0, 0, 254];
        assert_eq!(
            land_taps(&mut state, tower),
            [Action::ActivateManaAbility(tower)]
        );
        reject_tap(&state, sacrifice.clone());
        // Another Sphere still applies, even when controlled by the other seat.
        put(
            &mut state,
            actor.opponent(),
            "Damping Sphere",
            Zone::Battlefield,
        );
        assert_eq!(
            land_taps(&mut state, tower),
            [Action::ActivateManaAbility(tower), sacrifice.clone()]
        );
        act(&mut state, sacrifice);
        assert_eq!(
            state.players[actor.index()].mana_pool,
            [0, 0, 254, 0, 0, 255]
        );
    }
}

fn animated_contamination(actor: PlayerId) -> (GameState, ObjectId) {
    let mut state = game(actor);
    cast_from_pool(
        &mut state,
        actor,
        "Opalescence",
        &[ManaColor::W, ManaColor::W],
        2,
        &[],
    );
    let contamination = put(&mut state, actor, "Contamination", Zone::Battlefield);
    assert!(engine::object_has_type(
        &state,
        contamination,
        mtg_kernel::card_def::CardType::Creature
    ));
    (state, contamination)
}

#[test]
fn tower_uses_only_replacements_still_present_after_sacrificing_contamination() {
    for actor in [P0, P1] {
        let (mut original, contamination) = animated_contamination(actor);
        let tower = put(&mut original, actor, "Phyrexian Tower", Zone::Battlefield);
        let sacrifice = Action::ActivateReplacedManaAbilityV1(
            tower,
            Printed(ManaColor::B),
            Some(contamination),
        );
        for (remaining, expected) in [
            (None, [0, 0, 2, 0, 0, 0]),
            (Some("Damping Sphere"), [0, 0, 0, 0, 0, 1]),
            (Some("Contamination"), [0, 0, 1, 0, 0, 0]),
        ] {
            let mut state = original.clone();
            if let Some(name) = remaining {
                put(&mut state, actor.opponent(), name, Zone::Battlefield);
            }
            assert_eq!(
                land_taps(&mut state, tower),
                [Action::ActivateManaAbility(tower), sacrifice.clone()]
            );
            act(&mut state, sacrifice.clone());
            assert_eq!(state.objects.get(contamination).zone, Zone::Graveyard);
            assert_eq!(state.players[actor.index()].mana_pool, expected);
        }
    }
}

#[test]
fn quarry_restores_five_colors_only_for_the_victim_that_ends_contamination() {
    for actor in [P0, P1] {
        let (mut state, contamination) = animated_contamination(actor);
        let quarry = put(&mut state, actor, "Lazotep Quarry", Zone::Battlefield);
        let other = put(&mut state, actor, "Faerie Miscreant", Zone::Battlefield);
        put(
            &mut state,
            actor.opponent(),
            "Damping Sphere",
            Zone::Battlefield,
        );
        let pay = |color, victim| {
            Action::ActivateReplacedManaAbilityV1(quarry, Printed(color), Some(victim))
        };
        let rows = land_taps(&mut state, quarry);
        // One ordinary tap, one black-producing sacrifice of the Faerie,
        // and five actual color choices when Contamination itself leaves.
        assert_eq!(rows.len(), 7);
        assert!(rows.contains(&Action::ActivateManaAbility(quarry)));
        assert!(rows.contains(&pay(ManaColor::W, other)));
        reject_tap(&state, pay(ManaColor::U, other));
        for color in [
            ManaColor::W,
            ManaColor::U,
            ManaColor::B,
            ManaColor::R,
            ManaColor::G,
        ] {
            let action = pay(color, contamination);
            assert!(rows.contains(&action));
            let mut game = reload_mana_game(&state);
            act(&mut game, action);
            let mut expected = [0; 6];
            expected[color.pool_index()] = 1;
            assert_eq!(game.players[actor.index()].mana_pool, expected);
        }
        state.players[actor.index()].mana_pool = [0, 0, 255, 0, 0, 0];
        let available = land_taps(&mut state, quarry);
        assert_eq!(available.len(), 4);
        assert!(!available.contains(&pay(ManaColor::B, contamination)));
        assert!(!available.contains(&pay(ManaColor::W, other)));
        reject_tap(&state, pay(ManaColor::B, contamination));
        act(&mut state, pay(ManaColor::U, contamination));
        assert_eq!(state.players[actor.index()].mana_pool, [0, 1, 255, 0, 0, 0]);
    }
}

#[test]
fn sphere_prices_skycloud_before_adding_colorless_and_growth() {
    for actor in [P0, P1] {
        let mut state = game(actor);
        let land = put(&mut state, actor, "Skycloud Expanse", Zone::Battlefield);
        enchant_with_growth(&mut state, actor, land);
        put(
            &mut state,
            actor.opponent(),
            "Damping Sphere",
            Zone::Battlefield,
        );
        let tap = Action::ActivateManaAbility(land);
        assert!(land_taps(&mut state, land).is_empty());
        // The printed W and U never enter either of their full lanes.
        for (initial, final_pool) in [
            ([0, 0, 0, 0, 0, 255], [0, 0, 0, 0, 1, 255]),
            ([255, 255, 0, 0, 254, 255], [255, 255, 0, 0, 255, 255]),
            ([0, 0, 1, 0, 0, 0], [0, 0, 0, 0, 1, 1]),
        ] {
            let mut game = state.clone();
            game.players[actor.index()].mana_pool = initial;
            assert_eq!(
                land_taps(&mut game, land).as_slice(),
                std::slice::from_ref(&tap)
            );
            let mut loaded = reload_mana_game(&game);
            assert_eq!(
                tap_events(&mut loaded, tap.clone()),
                [
                    CommittedEvent::Tap { object: land },
                    added(actor, ManaColor::C),
                    added(actor, ManaColor::G),
                ]
            );
            assert_eq!(loaded.players[actor.index()].mana_pool, final_pool);
        }
        state.players[actor.index()].mana_pool = [0, 0, 0, 0, 255, 255];
        assert!(land_taps(&mut state, land).is_empty());
        reject_tap(&state, tap);
    }
}

fn float_chandra_blue(state: &mut GameState, actor: PlayerId) {
    let chandra = cast_from_pool(
        state,
        actor,
        "Chandra, Chill of Compliance",
        &[ManaColor::U, ManaColor::U],
        1,
        &[],
    );
    act(state, Action::ActivateAbility(chandra, 1));
    settled(state);
    assert_eq!(state.players[actor.index()].restricted_mana_pool.0.len(), 1);
}

#[test]
fn shannas_draw_payment_keeps_the_noncast_pool_limit_after_reload() {
    for actor in [P0, P1] {
        let mut state = game_with_library_size(actor, 260);
        state.step = Step::Main2;
        float_chandra_blue(&mut state, actor);
        let spell_only = state.players[actor.index()].restricted_mana_pool.0[0].clone();
        let shanna = put(
            &mut state,
            actor,
            "Shanna, Purifying Blade",
            Zone::Battlefield,
        );
        let arena = put(&mut state, actor, "Arena of Glory", Zone::Battlefield);
        event::propose_and_commit(&mut state, ProposedEvent::life_gain(actor, 256));
        pass_until(&mut state, |s| {
            s.step == Step::End && s.stack.last().is_some_and(|item| item.source == shanna)
        });
        state.players[actor.index()].mana_pool[ManaColor::R.pool_index()] = 255;
        act(&mut state, Action::ActivateAbility(arena, 0));
        assert_eq!(mana(&state, actor, ManaColor::R), 254);
        assert_eq!(state.players[actor.index()].restricted_mana_pool.0.len(), 2);

        // Arena's two tagged units and 254 ordinary red contribute at most
        // 255 to this resolution payment. A separate land can pay the rest.
        for (with_land, with_spell_only) in [(false, false), (true, false), (false, true)] {
            let mut branch = state.clone();
            if with_spell_only {
                // The main-phase unit normally empties at the phase change.
                // Seed it here to check the payment filter independently.
                branch.players[actor.index()]
                    .restricted_mana_pool
                    .0
                    .push(spell_only.clone());
            }
            let mountain =
                with_land.then(|| put(&mut branch, actor, "Mountain", Zone::Battlefield));
            let amount = 255 + u16::from(with_land);
            assert!(matches!(
                settle(&mut branch),
                Some(Decision::ChooseEffectOption { option_count, .. }) if option_count == amount + 1
            ));
            let mut loaded = reload_mana_game(&branch);
            act(&mut loaded, Action::ChooseEffectOption(amount));
            settled(&mut loaded);
            if let Some(land) = mountain {
                assert!(loaded.objects.get(land).tapped);
            }
            let paid = &loaded.players[actor.index()];
            assert_eq!(paid.hand.len(), usize::from(amount));
            assert_eq!(mana(&loaded, actor, ManaColor::R), 1);
            if with_spell_only {
                assert_eq!(
                    paid.restricted_mana_pool.0.as_slice(),
                    std::slice::from_ref(&spell_only)
                );
            } else {
                assert!(paid.restricted_mana_pool.0.is_empty());
            }
        }
    }
}

fn stream_with_academy(actor: PlayerId, growth: bool) -> (GameState, ObjectId, ObjectId) {
    let mut state = game(actor);
    let academy = put(&mut state, actor, "Tolarian Academy", Zone::Battlefield);
    if growth {
        enchant_with_growth(&mut state, actor, academy);
    }
    float_chandra_blue(&mut state, actor);
    for _ in 0..2 {
        put(&mut state, actor, "Myr Enforcer", Zone::Battlefield);
    }
    let spell = put(&mut state, actor, "Stream of Thought", Zone::Hand);
    (state, academy, spell)
}

#[test]
fn a_spent_academy_credit_does_not_overflow_the_ordinary_spell_debit() {
    use ManaColor::U;
    for actor in [P0, P1] {
        let (mut state, academy, spell) = stream_with_academy(actor, false);
        let replicate = mtg_kernel::eternal_cards_v1::replicate_cost("Stream of Thought").unwrap();
        let mut costs = vec![&CARD_DEFS[usize::from(state.objects.get(spell).card_def)].cost];
        costs.extend(std::iter::repeat_n(&replicate, 128));
        // 257 blue pips and 256 generic. Chandra and the ordinary pool pay
        // 256 blue. Academy pays the last pip and one generic directly.
        for green in [0, 1] {
            state.players[actor.index()].mana_pool = [255, 255, 0, 0, green, 0];
            let plan = mana::can_pay_combined_spell(&costs, 0, actor, &state, false).unwrap();
            assert_eq!(plan.taps, [(academy, U)]);
            assert_eq!(plan.extra_spent, [(academy, 1)]);
            assert_eq!(plan.surplus, [0; 6]);
            assert_eq!(plan.restricted_pool_used, [0]);
            assert_eq!(plan.pool_used, [255, 255, 0, 0, 0, 0]);
        }
        state.players[actor.index()].mana_pool = [254, 255, 0, 0, 0, 0];
        assert!(mana::can_pay_combined_spell(&costs, 0, actor, &state, false).is_none());
    }
}

#[test]
fn replicate_keeps_the_last_academy_payment_when_growth_needs_a_green_slot() {
    for actor in [P0, P1] {
        let (state, academy, spell) = stream_with_academy(actor, true);
        for green in [0, 255] {
            let mut branch = state.clone();
            branch.players[actor.index()].mana_pool = [255, 255, 0, 0, green, 0];
            cast(&mut branch, spell, &[Target::Player(actor.opponent())]);
            assert!(matches!(
                next(&mut branch),
                Decision::ChooseEffectOption {
                    option_count: 129,
                    ..
                }
            ));
            let mut loaded = reload_mana_game(&branch);
            act(&mut loaded, Action::ChooseEffectOption(128));
            assert!(matches!(
                next(&mut loaded),
                Decision::CastSpellOrPass { .. }
            ));
            assert!(loaded.objects.get(academy).tapped);
            let paid = &loaded.players[actor.index()];
            assert!(paid.restricted_mana_pool.0.is_empty());
            // With room, spend both Academy units. With green full, pay
            // one generic with green instead, then Wild Growth refills it.
            assert_eq!(
                paid.mana_pool,
                if green == 255 {
                    [0, 1, 0, 0, 255, 0]
                } else {
                    [0, 0, 0, 0, 1, 0]
                }
            );
            let record = loaded
                .eternal_v1
                .as_ref()
                .unwrap()
                .vintage
                .cast_mana
                .iter()
                .find(|record| record.spell.object == spell)
                .unwrap();
            assert_eq!(record.total, 513);
        }
    }
}

#[test]
fn direct_spell_and_delve_quotes_retry_the_same_growth_payment() {
    use ManaColor::{C, G, R};
    // Earthquake at 255 with a one-mana tax. Only the Mountain can pay R.
    let cost = mana::Cost {
        pips: &[mana::Pip::Colored(R)],
        generic: 1,
        x_count: 1,
    };
    for actor in [P0, P1] {
        let mut state = game(actor);
        let mountain = put(&mut state, actor, "Mountain", Zone::Battlefield);
        enchant_with_growth(&mut state, actor, mountain);
        let arena = put(&mut state, actor, "Arena of Glory", Zone::Battlefield);
        put(
            &mut state,
            actor.opponent(),
            "Damping Sphere",
            Zone::Battlefield,
        );
        pool(&mut state, actor, &[R], 0);
        act(&mut state, Action::ActivateAbility(arena, 0));
        check_arena_mana(&state, actor, arena, C, 1);
        let fuel = put(&mut state, actor, "Mountain", Zone::Graveyard);
        for green in [0, 254, 255] {
            state.players[actor.index()].mana_pool = [0, 0, 0, 0, green, 255];
            let plan = mana::can_pay_spell(&cost, 255, actor, &state, false).unwrap();
            let free_slot = u8::from(green == 255);
            assert_eq!(plan.taps, [(mountain, R)]);
            assert_eq!(plan.restricted_pool_used, [0]);
            assert_eq!(plan.pool_used[C.pool_index()], 255 - free_slot);
            assert_eq!(plan.pool_used[G.pool_index()], free_slot);
            let (delve, exiled) =
                mana::delve_payment_plan(&cost, 255, actor, &state, false).unwrap();
            assert_eq!(delve, plan);
            assert!(exiled.is_empty());
        }
        // One less ordinary C than the zero-green case forces exactly one exile.
        state.players[actor.index()].mana_pool = [0, 0, 0, 0, 0, 254];
        assert!(mana::can_pay_spell(&cost, 255, actor, &state, false).is_none());
        let (delve, exiled) = mana::delve_payment_plan(&cost, 255, actor, &state, false).unwrap();
        assert_eq!(exiled, [fuel]);
        assert_eq!(delve.taps, [(mountain, R)]);
        assert_eq!(delve.restricted_pool_used, [0]);
        assert_eq!(delve.pool_used, [0, 0, 0, 0, 0, 254]);
    }
}

fn float_256_with_workshop(state: &mut GameState, actor: PlayerId, sphere: bool) -> ObjectId {
    let workshop = put(state, actor, "Mishra's Workshop", Zone::Battlefield);
    if sphere {
        put(state, actor.opponent(), "Damping Sphere", Zone::Battlefield);
        pool(state, actor, &[], 255);
        act(state, Action::ActivateManaAbility(workshop));
    } else {
        // Float the three artifact-only units before adding the final ordinary one.
        let land = put(state, actor, "Wasteland", Zone::Battlefield);
        pool(state, actor, &[], 252);
        act(state, Action::ActivateManaAbility(workshop));
        act(state, Action::ActivateManaAbility(land));
    }
    workshop
}

#[test]
fn ballista_spends_256_colorless_across_workshop_and_the_ordinary_pool() {
    use mtg_kernel::card_def::ManaSpendRestrictionDef;
    for actor in [P0, P1] {
        for sphere in [false, true] {
            let mut state = game(actor);
            let ballista = put(&mut state, actor, "Walking Ballista", Zone::Hand);
            let workshop = float_256_with_workshop(&mut state, actor, sphere);
            let mut loaded = reload_mana_game(&state);
            let seat = &loaded.players[actor.index()];
            assert_eq!(
                mana(&loaded, actor, ManaColor::C),
                if sphere { 255 } else { 253 }
            );
            assert_eq!(
                seat.restricted_mana_pool.0.len(),
                if sphere { 1 } else { 3 }
            );
            for unit in &seat.restricted_mana_pool.0 {
                assert_eq!(unit.color, ManaColor::C);
                assert_eq!(unit.restriction, ManaSpendRestrictionDef::ArtifactSpellV1);
                assert_eq!(unit.source.object, workshop);
                assert_eq!(
                    unit.source.zone_change_count,
                    loaded.objects.get(workshop).zone_change_count
                );
                assert_eq!(unit.source_card_def, loaded.objects.get(workshop).card_def);
            }

            cast(&mut loaded, ballista, &[]);
            assert!(matches!(
                next(&mut loaded),
                Decision::ChooseEffectOption {
                    option_count: 129,
                    ..
                }
            ));
            let mut invalid = loaded.clone();
            next(&mut invalid);
            let before = invalid.state_hash();
            assert!(engine::step(&mut invalid, Action::ChooseEffectOption(129)).is_err());
            assert_eq!(invalid.state_hash(), before);
            for (x, left) in [(127, 2), (128, 0)] {
                let mut game = reload_mana_game(&loaded);
                act(&mut game, Action::ChooseEffectOption(x));
                assert!(matches!(next(&mut game), Decision::CastSpellOrPass { .. }));
                let item = game.stack.last().unwrap();
                assert_eq!(item.source, ballista);
                assert_eq!(item.v4.x_value, x);
                let record = game
                    .eternal_v1
                    .as_ref()
                    .unwrap()
                    .vintage
                    .cast_mana
                    .iter()
                    .find(|record| record.spell.object == ballista)
                    .unwrap();
                assert_eq!(record.total, 2 * x);
                assert!(!record.colored);
                let paid = &game.players[actor.index()];
                assert_eq!(paid.mana_pool, [0, 0, 0, 0, 0, left]);
                assert!(paid.restricted_mana_pool.0.is_empty());
                settled(&mut game);
                assert_eq!(game.objects.get(ballista).zone, Zone::Battlefield);
                assert_eq!(
                    game.objects.get(ballista).counters.plus1_plus1,
                    i32::from(x)
                );
            }
        }
    }
}

#[test]
fn escaped_ballista_shows_the_full_workshop_payment_after_reload() {
    for actor in [P0, P1] {
        let mut state = game(actor);
        put(&mut state, actor, "Underworld Breach", Zone::Battlefield);
        let spell = put(&mut state, actor, "Walking Ballista", Zone::Graveyard);
        let fuel = ["Island", "Forest", "Ponder", "Swamp"]
            .map(|name| put(&mut state, actor, name, Zone::Graveyard));
        float_256_with_workshop(&mut state, actor, false);
        cast(&mut state, spell, &[]);
        for &card in &fuel[..3] {
            act(&mut state, Action::ChooseCostTarget(card));
        }
        assert!(matches!(
            next(&mut state),
            Decision::ChooseEffectOption {
                option_count: 129,
                ..
            }
        ));

        let mut loaded = reload_mana_game(&state);
        let mut public = loaded.clone();
        mtg_kernel::rl::enable_public_shroud_v1(&mut public);
        let surface = mtg_kernel::policy_surface_v5::PolicySurfaceV5::new();
        let observation =
            mtg_kernel::rl::observe_policy_v5(&public, &surface, actor, 0, 0, 0, 1).unwrap();
        let view = serde_json::to_value(observation).unwrap();
        assert_eq!(
            view["projection"]["staged_escape"]["stage"]["x_options"],
            serde_json::json!((0..=128).collect::<Vec<_>>())
        );

        act(&mut loaded, Action::ChooseEffectOption(128));
        assert!(matches!(
            next(&mut loaded),
            Decision::CastSpellOrPass { .. }
        ));
        assert_eq!(loaded.stack.last().unwrap().v4.x_value, 128);
        assert_eq!(engine::object_mana_value(&loaded, spell), 256);
        let paid = &loaded.players[actor.index()];
        assert_eq!(paid.mana_pool, [0; 6]);
        assert!(paid.restricted_mana_pool.0.is_empty());
        assert!(fuel[..3]
            .iter()
            .all(|&card| loaded.objects.get(card).zone == Zone::Exile));
        assert_eq!(loaded.objects.get(fuel[3]).zone, Zone::Graveyard);
        settled(&mut loaded);
        assert_eq!(loaded.objects.get(spell).counters.plus1_plus1, 128);
    }
}

#[test]
fn wide_spell_quotes_keep_workshop_units_in_order_and_out_of_earthquake() {
    for actor in [P0, P1] {
        let mut state = game(actor);
        let first = put(&mut state, actor, "Mishra's Workshop", Zone::Battlefield);
        let second = put(&mut state, actor, "Mishra's Workshop", Zone::Battlefield);
        let land = put(&mut state, actor, "Wasteland", Zone::Battlefield);
        let chalice = put(&mut state, actor, "Chalice of the Void", Zone::Hand);
        let quake = put(&mut state, actor, "Earthquake", Zone::Hand);
        pool(&mut state, actor, &[], 249);
        // Float in reverse battlefield order. The fourth unit spent must
        // come from the Workshop that was tapped second.
        for source in [second, first, land] {
            act(&mut state, Action::ActivateManaAbility(source));
        }
        let units = &state.players[actor.index()].restricted_mana_pool.0;
        assert_eq!(units.len(), 6);
        assert!(units[..3].iter().all(|unit| unit.source.object == second));
        assert!(units[3..].iter().all(|unit| unit.source.object == first));
        let mut artifact = reload_mana_game(&state);
        cast(&mut artifact, chalice, &[]);
        assert!(matches!(
            next(&mut artifact),
            Decision::ChooseEffectOption {
                option_count: 129,
                ..
            }
        ));
        act(&mut artifact, Action::ChooseEffectOption(2));
        settled(&mut artifact);
        assert_eq!(artifact.objects.get(chalice).counters.charge, 2);
        assert_eq!(mana(&artifact, actor, ManaColor::C), 250);
        assert_eq!(
            artifact.players[actor.index()]
                .restricted_mana_pool
                .0
                .as_slice(),
            &units[4..]
        );

        let mut sorcery = reload_mana_game(&state);
        pool(&mut sorcery, actor, &[ManaColor::R], 0);
        cast(&mut sorcery, quake, &[]);
        assert!(matches!(
            next(&mut sorcery),
            Decision::ChooseEffectOption {
                option_count: 251,
                ..
            }
        ));
        act(&mut sorcery, Action::ChooseEffectOption(250));
        assert!(matches!(
            next(&mut sorcery),
            Decision::CastSpellOrPass { .. }
        ));
        assert_eq!(sorcery.stack.last().unwrap().v4.x_value, 250);
        let paid = &sorcery.players[actor.index()];
        assert_eq!(paid.mana_pool, [0; 6]);
        assert_eq!(&paid.restricted_mana_pool.0, units);
    }
}

#[test]
fn sphere_workshop_uses_the_restricted_pool_even_at_255_colorless() {
    use mtg_kernel::card_def::ManaSpendRestrictionDef;
    for actor in [P0, P1] {
        let mut state = game(actor);
        name_with_hamlet(&mut state, actor, "Mishra's Workshop");
        let land = put(&mut state, actor, "Mishra's Workshop", Zone::Battlefield);
        enchant_with_growth(&mut state, actor, land);
        put(
            &mut state,
            actor.opponent(),
            "Damping Sphere",
            Zone::Battlefield,
        );
        let own = Action::ActivateManaAbility(land);
        let grant = Action::ActivateLandTypeManaV1(land, ManaColor::C);
        state.players[actor.index()].mana_pool = [0, 0, 0, 0, 254, 254];
        assert_eq!(land_taps(&mut state, land), [own.clone(), grant.clone()]);
        let mut plain = state.clone();
        act(&mut plain, grant.clone());
        assert_eq!(
            plain.players[actor.index()].mana_pool,
            [0, 0, 0, 0, 255, 255]
        );
        assert!(plain.players[actor.index()]
            .restricted_mana_pool
            .0
            .is_empty());

        state.players[actor.index()].mana_pool = [0, 0, 0, 0, 254, 255];
        assert_eq!(
            land_taps(&mut state, land).as_slice(),
            std::slice::from_ref(&own)
        );
        reject_tap(&state, grant);
        let mut game = reload_mana_game(&state);
        assert_eq!(
            tap_events(&mut game, own.clone()),
            [
                CommittedEvent::Tap { object: land },
                added(actor, ManaColor::C),
                added(actor, ManaColor::G),
            ]
        );
        let restored = reload_mana_game(&game);
        let seat = &restored.players[actor.index()];
        assert_eq!(seat.mana_pool, [0, 0, 0, 0, 255, 255]);
        assert_eq!(seat.restricted_mana_pool.0.len(), 1);
        let unit = &seat.restricted_mana_pool.0[0];
        assert_eq!(unit.color, ManaColor::C);
        assert_eq!(unit.restriction, ManaSpendRestrictionDef::ArtifactSpellV1);
        assert_eq!(unit.source.object, land);
        assert_eq!(
            unit.source.zone_change_count,
            restored.objects.get(land).zone_change_count
        );
        assert_eq!(unit.source_card_def, restored.objects.get(land).card_def);

        // Even with room for the granted C, neither tap can fit Growth.
        for colorless in [254, 255] {
            state.players[actor.index()].mana_pool = [0, 0, 0, 0, 255, colorless];
            assert!(land_taps(&mut state, land).is_empty());
            reject_tap(&state, own.clone());
            reject_tap(&state, Action::ActivateLandTypeManaV1(land, ManaColor::C));
        }
    }
}

#[test]
fn sphere_keeps_the_paid_filter_addressable_when_hamlets_free_tap_cannot_fit() {
    for actor in [P0, P1] {
        let mut state = game(actor);
        name_with_hamlet(&mut state, actor, "Skycloud Expanse");
        let land = put(&mut state, actor, "Skycloud Expanse", Zone::Battlefield);
        put(&mut state, actor, "Damping Sphere", Zone::Battlefield);
        let free = Action::ActivateManaAbility(land);
        let filter = Action::ActivateReplacedManaAbilityV1(land, Printed(ManaColor::W), None);
        state.players[actor.index()].mana_pool = [0, 0, 0, 0, 0, 254];
        assert_eq!(land_taps(&mut state, land), [free.clone(), filter.clone()]);
        let mut full = state.clone();
        act(&mut state, free.clone());
        assert_eq!(mana(&state, actor, ManaColor::C), 255);
        full.players[actor.index()].mana_pool = [0, 0, 0, 0, 0, 255];
        assert_eq!(
            land_taps(&mut full, land).as_slice(),
            std::slice::from_ref(&filter)
        );
        reject_tap(&full, free);
        act(&mut full, filter);
        assert!(full.objects.get(land).tapped);
        assert_eq!(full.players[actor.index()].mana_pool, [0, 0, 0, 0, 0, 255]);
    }
}

#[test]
fn sphere_keeps_crevices_red_tap_and_its_sacrifice_with_or_without_hamlet() {
    for actor in [P0, P1] {
        for granted in [false, true] {
            let mut state = game(actor);
            if granted {
                name_with_hamlet(&mut state, actor, "Geothermal Crevice");
            }
            let land = put(&mut state, actor, "Geothermal Crevice", Zone::Battlefield);
            put(&mut state, actor, "Damping Sphere", Zone::Battlefield);
            // The original bundle is never credited to these full pools.
            state.players[actor.index()].mana_pool = [0, 0, 255, 0, 255, 0];
            let red = Action::ActivateManaAbilityChoice(land, ManaColor::R);
            let colorless = Action::ActivateManaAbilityChoice(land, ManaColor::C);
            let sacrifice =
                Action::ActivateReplacedManaAbilityV1(land, Printed(ManaColor::B), None);
            let rows = land_taps(&mut state, land);
            assert_eq!(rows.len(), if granted { 3 } else { 2 });
            assert!(rows.contains(&red) && rows.contains(&colorless));
            assert_eq!(rows.contains(&sacrifice), granted);
            let mut normal = state.clone();
            act(&mut normal, red);
            assert_eq!(
                normal.players[actor.index()].mana_pool,
                [0, 0, 255, 1, 255, 0]
            );
            assert_eq!(normal.objects.get(land).zone, Zone::Battlefield);
            if granted {
                let mut free = state.clone();
                act(&mut free, colorless.clone());
                assert_eq!(
                    free.players[actor.index()].mana_pool,
                    [0, 0, 255, 0, 255, 1]
                );
                assert_eq!(free.objects.get(land).zone, Zone::Battlefield);
            }
            act(&mut state, if granted { sacrifice } else { colorless });
            assert_eq!(
                state.players[actor.index()].mana_pool,
                [0, 0, 255, 0, 255, 1]
            );
            assert_eq!(state.objects.get(land).zone, Zone::Graveyard);
        }
    }
}

#[test]
fn sphere_spends_depletion_counters_only_for_the_printed_tap() {
    use mtg_kernel::eternal_pauper_e8b_v1::depletion_counters;
    for actor in [P0, P1] {
        for (name, color) in [
            ("Hickory Woodlot", ManaColor::G),
            ("Sandstone Needle", ManaColor::R),
        ] {
            let mut state = game(actor.opponent());
            name_with_hamlet(&mut state, actor.opponent(), name);
            pass_until(&mut state, |s| {
                s.active_player == actor && s.step == Step::Main1
            });
            let land = put(&mut state, actor, name, Zone::Hand);
            act(&mut state, Action::PlayLand(land));
            settled(&mut state);
            assert_eq!(depletion_counters(&state, land), 2);
            state.objects.get_mut(land).tapped = false;
            put(&mut state, actor, "Damping Sphere", Zone::Battlefield);
            let free = Action::ActivateManaAbility(land);
            let printed = Action::ActivateReplacedManaAbilityV1(land, Printed(color), None);
            assert_eq!(land_taps(&mut state, land), [free.clone(), printed.clone()]);
            for (action, remaining) in [(free, 2), (printed, 1)] {
                let mut game = reload_mana_game(&state);
                act(&mut game, action);
                assert_eq!(depletion_counters(&game, land), remaining);
                assert_eq!(game.players[actor.index()].mana_pool, [0, 0, 0, 0, 0, 1]);
            }
        }
    }
}

#[test]
fn sphere_checks_the_reduced_output_of_a_double_tap_and_a_two_color_bundle() {
    for actor in [P0, P1] {
        for (name, life) in [("Ancient Tomb", 18), ("Azorius Chancery", 20)] {
            let mut state = game(actor);
            let land = put(&mut state, actor, name, Zone::Battlefield);
            put(&mut state, actor, "Damping Sphere", Zone::Battlefield);
            let tap = Action::ActivateManaAbility(land);
            state.players[actor.index()].mana_pool = [255, 255, 0, 0, 0, 255];
            assert!(land_taps(&mut state, land).is_empty());
            reject_tap(&state, tap.clone());
            state.players[actor.index()].mana_pool = [255, 255, 0, 0, 0, 254];
            assert_eq!(
                land_taps(&mut state, land).as_slice(),
                std::slice::from_ref(&tap)
            );
            act(&mut state, tap);
            assert_eq!(
                state.players[actor.index()].mana_pool,
                [255, 255, 0, 0, 0, 255]
            );
            assert_eq!(state.players[actor.index()].life, life);
        }
    }
}

fn land_taps(state: &mut GameState, land: ObjectId) -> Vec<Action> {
    use mtg_kernel::rl::legal_action_candidates_v1;
    use mtg_kernel::surface::{SurfaceAction, SurfaceDecision};

    let decision = SurfaceDecision::Decision(next(state));
    legal_action_candidates_v1(&decision, state)
        .unwrap()
        .into_iter()
        .filter_map(|row| match row.surface_action {
            SurfaceAction::Action(action)
                if matches!(
                    &action,
                    Action::ActivateManaAbility(id)
                        | Action::ActivateManaAbilityChoice(id, _)
                        | Action::ActivateManaAbilityWithCostTarget(id, ..)
                        | Action::ActivateManaAbilityWithTwoCostTargetsV1(id, ..)
                        | Action::ActivateLandTypeManaV1(id, _)
                        | Action::ActivateReplacedManaAbilityV1(id, ..)
                        if *id == land
                ) =>
            {
                Some(action)
            }
            _ => None,
        })
        .collect()
}

/// The implicit action counts here only for lands with a sole colorless output.
fn colorless_taps(state: &mut GameState, land: ObjectId) -> Vec<Action> {
    land_taps(state, land)
        .into_iter()
        .filter(|action| {
            matches!(
                action,
                Action::ActivateManaAbility(_)
                    | Action::ActivateManaAbilityChoice(_, ManaColor::C)
                    | Action::ActivateLandTypeManaV1(_, ManaColor::C)
            )
        })
        .collect()
}

#[test]
fn hamlet_separates_tombs_damage_and_citys_double_tap_through_reload_and_removal() {
    for actor in [P0, P1] {
        for (name, damage, sphere) in [
            ("Ancient Tomb", 2, false),
            ("Ancient Tomb", 2, true),
            ("City of Traitors", 0, false),
        ] {
            let mut state = game(actor);
            let hamlet = name_with_hamlet(&mut state, actor, name);
            let land = put(&mut state, actor, name, Zone::Battlefield);
            if sphere {
                put(
                    &mut state,
                    actor.opponent(),
                    "Damping Sphere",
                    Zone::Battlefield,
                );
            }
            let own = Action::ActivateManaAbility(land);
            let grant = Action::ActivateLandTypeManaV1(land, ManaColor::C);
            let expected = [own.clone(), grant.clone()];
            assert_eq!(colorless_taps(&mut state, land), expected);
            let mut loaded: GameState =
                serde_json::from_slice(&serde_json::to_vec(&state).unwrap()).unwrap();
            assert_eq!(state.state_hash(), loaded.state_hash());
            assert_eq!(colorless_taps(&mut loaded, land), expected);
            let mut printed = loaded.clone();
            act(&mut printed, own.clone());
            assert_eq!(
                mana(&printed, actor, ManaColor::C),
                if sphere { 1 } else { 2 }
            );
            assert_eq!(printed.players[actor.index()].life, 20 - damage);
            act(&mut loaded, grant.clone());
            assert_eq!(mana(&loaded, actor, ManaColor::C), 1);
            assert_eq!(loaded.players[actor.index()].life, 20);
            assert!(loaded.objects.get(land).tapped);

            event::propose_and_commit(
                &mut state,
                ProposedEvent::zone_change(hamlet, Zone::Graveyard),
            );
            assert_eq!(colorless_taps(&mut state, land), [own]);
            assert!(engine::step(&mut state, grant).is_err());
            assert!(!state.objects.get(land).tapped);
            assert!(planned(&state, actor, land).is_none());
        }
    }
}

#[test]
fn hamlet_pays_one_colorless_pip_without_inheriting_cost_yield_or_restriction() {
    use mtg_kernel::eternal_legacy_e9a_v1::statics::hatchling_counters;

    for actor in [P0, P1] {
        for name in [
            "Ancient Tomb",
            "City of Traitors",
            "Mishra's Workshop",
            "Gaea's Cradle",
            "Eumidian Hatchery",
        ] {
            let mut state = game(actor);
            name_with_hamlet(&mut state, actor, name);
            let land = put(&mut state, actor, name, Zone::Battlefield);
            let seer = put(&mut state, actor, "Thought-Knot Seer", Zone::Hand);
            if name == "Eumidian Hatchery" {
                // The printed tap makes black. Only that choice pays life
                // and adds a counter, even with both abilities on one land.
                for (color, paid) in [(ManaColor::B, true), (ManaColor::C, false)] {
                    let mut tapped = state.clone();
                    act(&mut tapped, Action::ActivateManaAbilityChoice(land, color));
                    assert_eq!(mana(&tapped, actor, color), 1);
                    assert_eq!(
                        tapped.players[actor.index()].life,
                        if paid { 19 } else { 20 }
                    );
                    assert_eq!(hatchling_counters(&tapped, land), u16::from(paid));
                }
            }
            assert_eq!(
                planned_colors(&state, actor, land),
                [ManaColor::C],
                "{name}"
            );
            pool(&mut state, actor, &[ManaColor::U; 2], 0);
            assert!(!castable(&mut state, seer), "{name}");
            pool(&mut state, actor, &[ManaColor::U], 0);
            cast(&mut state, seer, &[]);
            settled_choosing_first(&mut state);
            assert_eq!(state.objects.get(seer).zone, Zone::Battlefield, "{name}");
            assert!(state.objects.get(land).tapped, "{name}");
            let player = &state.players[actor.index()];
            assert_eq!(player.life, 20, "{name}");
            assert_eq!(player.mana_pool, [0; 6], "{name}");
            assert!(player.restricted_mana_pool.is_empty(), "{name}");
            if name == "Eumidian Hatchery" {
                assert_eq!(hatchling_counters(&state, land), 0);
            }
        }
    }
}

#[test]
fn hamlet_and_workshop_float_separate_ordinary_and_artifact_mana() {
    for actor in [P0, P1] {
        let mut state = game(actor);
        name_with_hamlet(&mut state, actor, "Mishra's Workshop");
        let land = put(&mut state, actor, "Mishra's Workshop", Zone::Battlefield);
        let mut printed = state.clone();
        act(&mut printed, Action::ActivateManaAbility(land));
        assert_eq!(
            printed.players[actor.index()].restricted_mana_pool.0.len(),
            3
        );
        assert_eq!(mana(&printed, actor, ManaColor::C), 0);
        act(
            &mut state,
            Action::ActivateLandTypeManaV1(land, ManaColor::C),
        );
        assert!(state.players[actor.index()].restricted_mana_pool.is_empty());
        assert_eq!(mana(&state, actor, ManaColor::C), 1);
    }
}

#[test]
fn hamlet_keeps_towers_three_mana_for_automatic_payment_and_one_for_the_grant() {
    for actor in [P0, P1] {
        let (mut state, [tower, mine, plant]) = urza_lands(actor, false);
        name_with_hamlet(&mut state, actor, "Urza's Tower");
        state.objects.get_mut(mine).tapped = true;
        state.objects.get_mut(plant).tapped = true;
        let cost = mana::Cost {
            pips: &[mana::Pip::Colored(ManaColor::C)],
            generic: 2,
            x_count: 0,
        };
        let plan = mana::can_pay(&cost, 0, actor, &state).unwrap();
        assert_eq!(plan.taps, [(tower, ManaColor::C)]);
        assert!(plan.granted_taps.is_empty());
        // One unit pays the pip. The planner credits the other two to the
        // pool and spends them on the generic part of the same cost.
        assert_eq!(plan.surplus[ManaColor::C.pool_index()], 2);
        assert_eq!(plan.pool_used, plan.surplus);
        let mut printed = state.clone();
        act(&mut printed, Action::ActivateManaAbility(tower));
        assert_eq!(mana(&printed, actor, ManaColor::C), 3);
        act(
            &mut state,
            Action::ActivateLandTypeManaV1(tower, ManaColor::C),
        );
        assert_eq!(mana(&state, actor, ManaColor::C), 1);
        assert!(mana::can_pay(&cost, 0, actor, &state).is_none());
    }
}

#[test]
fn no_hamlet_leaves_tomb_city_and_resolved_saga_with_their_original_actions_and_order() {
    for actor in [P0, P1] {
        let mut state = game(actor);
        let tomb = put(&mut state, actor, "Ancient Tomb", Zone::Battlefield);
        let saga = put(&mut state, actor, "Urza's Saga", Zone::Hand);
        act(&mut state, Action::PlayLand(saga));
        settled(&mut state);
        assert_eq!(state.objects.get(saga).counters.lore, 1);
        let city = put(&mut state, actor, "City of Traitors", Zone::Battlefield);
        let island = put(&mut state, actor, "Island", Zone::Battlefield);
        for land in [tomb, city, saga] {
            assert_eq!(
                colorless_taps(&mut state, land),
                [Action::ActivateManaAbility(land)]
            );
        }
        let cost = mana::Cost {
            pips: &[mana::Pip::Colored(ManaColor::C)],
            generic: 1,
            x_count: 0,
        };
        let plan = mana::can_pay(&cost, 0, actor, &state).unwrap();
        assert_eq!(plan.taps, [(saga, ManaColor::C), (island, ManaColor::U)]);
        assert!(plan.granted_taps.is_empty());
    }
}

#[test]
fn opponents_hamlet_gives_saga_one_tap_before_and_after_chapter_one_resolves() {
    for actor in [P0, P1] {
        let mut state = game(actor.opponent());
        name_with_hamlet(&mut state, actor.opponent(), "Urza's Saga");
        pass_until(&mut state, |s| {
            s.active_player == actor && s.step == Step::Main1
        });
        let saga = put(&mut state, actor, "Urza's Saga", Zone::Hand);
        act(&mut state, Action::PlayLand(saga));
        for pending in [true, false] {
            assert_eq!(
                colorless_taps(&mut state, saga),
                [Action::ActivateManaAbility(saga)]
            );
            assert_eq!(!state.stack.is_empty(), pending);
            assert_eq!(planned_colors(&state, actor, saga), [ManaColor::C]);
            assert_eq!(tapped_for(&state, saga, ManaColor::C), Some(1));
            if pending {
                settled(&mut state);
            }
        }
    }
}

#[test]
fn hamlet_deduplicates_wastelands_plain_tap_and_still_stops_its_other_ability() {
    for actor in [P0, P1] {
        let mut state = game(actor);
        let land = put(&mut state, actor, "Wasteland", Zone::Battlefield);
        put(
            &mut state,
            actor.opponent(),
            "Ancient Tomb",
            Zone::Battlefield,
        );
        let hamlet = name_with_hamlet(&mut state, actor, "Wasteland");
        for active in [true, false] {
            assert_eq!(
                colorless_taps(&mut state, land),
                [Action::ActivateManaAbility(land)]
            );
            assert_eq!(tapped_for(&state, land, ManaColor::C), Some(1));
            let Decision::CastSpellOrPass {
                activatable_abilities,
                ..
            } = next(&mut state)
            else {
                panic!("expected priority");
            };
            assert_eq!(activatable_abilities.contains(&(land, 0)), !active);
            if active {
                event::propose_and_commit(
                    &mut state,
                    ProposedEvent::zone_change(hamlet, Zone::Graveyard),
                );
            }
        }
    }
}

/// Petrified Hamlet's grant to the lands it names, "{T}: Add {C}.", survives
/// Spreading Seas: an Urza's Tower under the Seas taps for {U} or {C}, and
/// pays the {C} of Thought-Knot Seer.
#[test]
fn petrified_hamlets_grant_survives_spreading_seas_both_seats() {
    for actor in [P0, P1] {
        let (mut state, tower) = tower_named_by_hamlet_under_spreading_seas(actor);
        assert_offers(&mut state, tower, &[ManaColor::U, ManaColor::C], "Tower");
        let seer = put(&mut state, actor, "Thought-Knot Seer", Zone::Hand);
        pool(
            &mut state,
            actor,
            &[ManaColor::U, ManaColor::U, ManaColor::U],
            0,
        );
        cast(&mut state, seer, &[]);
        settled_choosing_first(&mut state);
        assert!(state.objects.get(tower).tapped);
        assert_eq!(state.objects.get(seer).zone, Zone::Battlefield);
    }
}

/// Navigator's Compass and Spreading Seas both change land types, in
/// timestamp order (613.7): a Mountain the Compass adds after the Seas stays
/// and taps for {R}; one it added before the Seas is gone.
#[test]
fn navigators_compass_and_spreading_seas_apply_in_timestamp_order_both_seats() {
    for actor in [P0, P1] {
        let opponent = opponent_of(actor);
        let (mut state, volcanic) = volcanic_under_spreading_seas_then_compass(actor);
        assert!(engine::has_effective_subtype(
            &state,
            volcanic,
            mtg_kernel::card_def::Subtype::Mountain
        ));
        assert_offers(
            &mut state,
            volcanic,
            &[ManaColor::U, ManaColor::R],
            "Compass after the Seas",
        );
        let bolt = put(&mut state, actor, "Lightning Bolt", Zone::Hand);
        cast(&mut state, bolt, &[Target::Player(opponent)]);
        settled(&mut state);
        assert!(state.objects.get(volcanic).tapped);
        assert_eq!(state.players[opponent.index()].life, 17);

        let (mut state, volcanic) = volcanic_under_compass_then_spreading_seas(actor);
        assert!(!engine::has_effective_subtype(
            &state,
            volcanic,
            mtg_kernel::card_def::Subtype::Mountain
        ));
        assert_offers(
            &mut state,
            volcanic,
            &[ManaColor::U],
            "Compass before the Seas",
        );
    }
}

/// Urborg, Tomb of Yawgmoth and Spreading Seas, in timestamp order (613.7):
/// an Urborg that entered after the Seas makes the Island a Swamp too, one
/// that was there before does not.
#[test]
fn urborg_and_spreading_seas_apply_in_timestamp_order_both_seats() {
    for actor in [P0, P1] {
        let (mut state, volcanic) = volcanic_under_spreading_seas_with_urborg(actor, true);
        assert_offers(
            &mut state,
            volcanic,
            &[ManaColor::U, ManaColor::B],
            "Urborg after the Seas",
        );
        let (mut state, volcanic) = volcanic_under_spreading_seas_with_urborg(actor, false);
        assert_offers(
            &mut state,
            volcanic,
            &[ManaColor::U],
            "Urborg before the Seas",
        );
    }
}

/// Mana from a basic type carries no life payment, even when the land's
/// own ability of that color costs life.
#[test]
fn free_taps_preserve_life_and_disappear_with_the_grant_both_seats() {
    for actor in [P0, P1] {
        for (name, color) in [
            ("Mana Confluence", ManaColor::G),
            ("Horizon Canopy", ManaColor::G),
            ("Waterlogged Grove", ManaColor::G),
            ("Starting Town", ManaColor::G),
            ("Mana Confluence", ManaColor::B),
            ("Starting Town", ManaColor::B),
        ] {
            let (grant, spell) = if color == ManaColor::B {
                ("Urborg, Tomb of Yawgmoth", "Dark Ritual")
            } else {
                ("Yavimaya, Cradle of Growth", "Veil of Summer")
            };
            let mut state = game(actor);
            let land = put(&mut state, actor, name, Zone::Battlefield);
            let source = put(&mut state, actor.opponent(), grant, Zone::Battlefield);
            let spell = put(&mut state, actor, spell, Zone::Hand);
            let life = state.players[actor.index()].life;
            let mut paid = state.clone();
            cast(&mut paid, spell, &[]);
            next(&mut paid);
            assert!(paid.objects.get(land).tapped, "{name}");
            assert_eq!(paid.players[actor.index()].life, life, "{name}");

            let mut free = state.clone();
            let action = Action::ActivateLandTypeManaV1(land, color);
            act(&mut free, action.clone());
            assert_eq!(free.players[actor.index()].life, life);
            assert_eq!(mana(&free, actor, color), 1);

            event::propose_and_commit(
                &mut state,
                ProposedEvent::zone_change(source, Zone::Graveyard),
            );
            next(&mut state);
            assert!(engine::step(&mut state, action).is_err());
            assert!(!state.objects.get(land).tapped);
            act(&mut state, Action::ActivateManaAbilityChoice(land, color));
            assert_eq!(state.players[actor.index()].life, life - 1);
            assert_eq!(mana(&state, actor, color), 1);
        }
    }
}

#[test]
fn talon_gates_keep_their_filter_when_both_land_types_are_granted() {
    for actor in [P0, P1] {
        let mut state = game(actor);
        let gates = put(
            &mut state,
            actor,
            "Talon Gates of Madara",
            Zone::Battlefield,
        );
        for grant in ["Urborg, Tomb of Yawgmoth", "Yavimaya, Cradle of Growth"] {
            put(&mut state, actor.opponent(), grant, Zone::Battlefield);
        }
        assert_eq!(
            planned_colors(&state, actor, gates),
            [ManaColor::B, ManaColor::G, ManaColor::C]
        );
        let mut ordinary = state.clone();
        act(&mut ordinary, Action::ActivateManaAbility(gates));
        assert_eq!(mana(&ordinary, actor, ManaColor::C), 1);
        for color in [ManaColor::G, ManaColor::B] {
            let mut free = state.clone();
            act(&mut free, Action::ActivateLandTypeManaV1(gates, color));
            assert_eq!(mana(&free, actor, color), 1);
            let mut filter = state.clone();
            next(&mut filter);
            let paid = Action::ActivateManaAbilityChoice(gates, color);
            assert!(engine::step(&mut filter, paid.clone()).is_err());
            pool(&mut filter, actor, &[], 1);
            act(&mut filter, paid);
            assert_eq!(mana(&filter, actor, color), 1);
            assert_eq!(mana(&filter, actor, ManaColor::C), 0);
        }
    }
}

#[test]
fn cradle_forest_tap_adds_one_regardless_of_creature_count_and_sphere() {
    for actor in [P0, P1] {
        for (count, sphere) in [(0u8, false), (3, false), (3, true)] {
            let mut state = game(actor);
            let cradle = put(&mut state, actor, "Gaea's Cradle", Zone::Battlefield);
            put(
                &mut state,
                actor.opponent(),
                "Yavimaya, Cradle of Growth",
                Zone::Battlefield,
            );
            for _ in 0..count {
                put(&mut state, actor, "Squirrel Token", Zone::Battlefield);
            }
            if sphere {
                put(
                    &mut state,
                    actor.opponent(),
                    "Damping Sphere",
                    Zone::Battlefield,
                );
            }
            let mut printed = state.clone();
            act(&mut printed, Action::ActivateManaAbility(cradle));
            assert_eq!(
                mana(&printed, actor, ManaColor::G),
                if sphere { 0 } else { count }
            );
            assert_eq!(mana(&printed, actor, ManaColor::C), u8::from(sphere));
            act(
                &mut state,
                Action::ActivateLandTypeManaV1(cradle, ManaColor::G),
            );
            assert_eq!(mana(&state, actor, ManaColor::G), 1);
            assert_eq!(mana(&state, actor, ManaColor::C), 0);
        }
    }
}

#[test]
fn a_free_swamp_tap_never_sacrifices_the_creature_for_phyrexian_tower() {
    for actor in [P0, P1] {
        let mut state = game(actor);
        let tower = put(&mut state, actor, "Phyrexian Tower", Zone::Battlefield);
        put(
            &mut state,
            actor.opponent(),
            "Urborg, Tomb of Yawgmoth",
            Zone::Battlefield,
        );
        let mut alone = state.clone();
        act(
            &mut alone,
            Action::ActivateLandTypeManaV1(tower, ManaColor::B),
        );
        assert_eq!(mana(&alone, actor, ManaColor::B), 1);
        let creature = put(&mut state, actor, "Faerie Miscreant", Zone::Battlefield);
        let mut paid = state.clone();
        act(
            &mut paid,
            Action::ActivateManaAbilityWithCostTarget(tower, ManaColor::B, creature),
        );
        assert_eq!(mana(&paid, actor, ManaColor::B), 2);
        assert_eq!(paid.objects.get(creature).zone, Zone::Graveyard);
        act(
            &mut state,
            Action::ActivateLandTypeManaV1(tower, ManaColor::B),
        );
        assert_eq!(mana(&state, actor, ManaColor::B), 1);
        assert_eq!(state.objects.get(creature).zone, Zone::Battlefield);
    }
}

#[test]
fn a_land_type_seed_on_one_reflecting_pool_is_visible_to_the_other() {
    for actor in [P0, P1] {
        let mut state = game(actor);
        let first = put(&mut state, actor, "Reflecting Pool", Zone::Battlefield);
        let second = put(&mut state, actor, "Reflecting Pool", Zone::Battlefield);
        assert!(planned_colors(&state, actor, second).is_empty());
        compass_adds(&mut state, actor, first, 1); // Island
        assert_eq!(planned_colors(&state, actor, second), [ManaColor::U]);
        act(
            &mut state,
            Action::ActivateLandTypeManaV1(first, ManaColor::U),
        );
        act(&mut state, Action::ActivateManaAbility(second));
        assert_eq!(mana(&state, actor, ManaColor::U), 2);
    }
}

#[test]
fn a_new_forest_keeps_its_plain_tap_beside_a_condition_or_another_grant() {
    use mtg_kernel::rl::{legal_action_candidates_v1, ActionSemanticV1};
    use mtg_kernel::surface::SurfaceDecision;

    for actor in [P0, P1] {
        for name in ["Tainted Wood", "Mirrex"] {
            let mut state = game(actor);
            let land = put(&mut state, actor, name, Zone::Battlefield);
            state.objects.get_mut(land).v4.entered_battlefield_this_turn = false;
            put(
                &mut state,
                actor.opponent(),
                "Yavimaya, Cradle of Growth",
                Zone::Battlefield,
            );
            // No Swamp and no entry this turn. The land's printed tap
            // still offers only colorless, using its implicit action.
            let mut original = state.clone();
            act(&mut original, Action::ActivateManaAbility(land));
            assert_eq!(mana(&original, actor, ManaColor::C), 1);
            act(
                &mut state,
                Action::ActivateLandTypeManaV1(land, ManaColor::G),
            );
            assert_eq!(mana(&state, actor, ManaColor::G), 1);
        }

        let mut state = game(actor);
        let confluence = put(&mut state, actor, "Mana Confluence", Zone::Battlefield);
        let forest = put(&mut state, actor, "Forest", Zone::Battlefield);
        put(
            &mut state,
            actor.opponent(),
            "Yavimaya, Cradle of Growth",
            Zone::Battlefield,
        );
        cast_from_pool(
            &mut state,
            actor,
            "Abundant Growth",
            &[ManaColor::G],
            0,
            &[Target::Object(confluence)],
        );
        let decision = SurfaceDecision::Decision(next(&mut state));
        let rows = legal_action_candidates_v1(&decision, &state).unwrap();
        let mut separate = Vec::new();
        for row in rows {
            if let ActionSemanticV1::ActivateLandTypeManaV1 {
                source,
                mana_choice,
                ..
            } = row.record.semantic
            {
                assert_eq!(source.arena_id, confluence.0);
                separate.push(mana_choice);
            }
        }
        assert_eq!(separate.len(), 5);
        assert_eq!(sorted(&separate), COLORS[..5]);
        assert!(engine::step(
            &mut state,
            Action::ActivateLandTypeManaV1(forest, ManaColor::G)
        )
        .is_err());
        act(
            &mut state,
            Action::ActivateLandTypeManaV1(confluence, ManaColor::U),
        );
        assert_eq!(mana(&state, actor, ManaColor::U), 1);
        assert_eq!(state.players[actor.index()].life, 20);
    }
}

#[test]
fn the_towers_forest_ability_cannot_spend_three_green_even_with_tron() {
    for actor in [P0, P1] {
        let (mut state, [tower, mine, plant]) = urza_lands(actor, false);
        state.objects.get_mut(mine).tapped = true;
        state.objects.get_mut(plant).tapped = true;
        put(
            &mut state,
            actor.opponent(),
            "Yavimaya, Cradle of Growth",
            Zone::Battlefield,
        );
        let cost = mana::Cost {
            pips: &[mana::Pip::Colored(ManaColor::G)],
            generic: 1,
            x_count: 0,
        };
        assert!(mana::can_pay(&cost, 0, actor, &state).is_none());
        let one = mana::Cost { generic: 0, ..cost };
        let plan = mana::can_pay(&one, 0, actor, &state).unwrap();
        assert_eq!(plan.taps, [(tower, ManaColor::G)]);
        assert_eq!(plan.surplus, [0; 6]);
        next(&mut state);
        assert_eq!(tapped_for(&state, tower, ManaColor::G), Some(1));
        assert_eq!(tapped_for(&state, tower, ManaColor::C), Some(3));
        put(
            &mut state,
            actor.opponent(),
            "Damping Sphere",
            Zone::Battlefield,
        );
        next(&mut state);
        assert_eq!(
            planned_colors(&state, actor, tower),
            [ManaColor::G, ManaColor::C]
        );
        assert_eq!(tapped_for(&state, tower, ManaColor::G), Some(1));
        assert_eq!(tapped_for(&state, tower, ManaColor::C), Some(1));
    }
}

/// Unchanged: a land whose printed abilities stay keeps its printed colors
/// beside the land types Urborg and Yavimaya add, and a land with no effect
/// on it is planned for its printed colors.
#[test]
fn land_grants_beside_active_printed_abilities_are_planned_as_before_both_seats() {
    for actor in [P0, P1] {
        let (state, volcanic) = volcanic_with_urborg_and_yavimaya(actor);
        let source = planned(&state, actor, volcanic).expect("a source");
        assert_eq!(source.yield_per_tap, 1);
        assert_eq!(
            sorted(&source.choices),
            vec![ManaColor::U, ManaColor::B, ManaColor::R, ManaColor::G]
        );

        let (mut state, volcanic) = plain_volcanic(actor);
        let source = planned(&state, actor, volcanic).expect("a source");
        assert_eq!(source.yield_per_tap, 1);
        assert_eq!(sorted(&source.choices), vec![ManaColor::U, ManaColor::R]);
        let bolt = put(&mut state, actor, "Lightning Bolt", Zone::Hand);
        let brainstorm = put(&mut state, actor, "Brainstorm", Zone::Hand);
        assert!(castable(&mut state, bolt));
        assert!(castable(&mut state, brainstorm));
    }
}

// ---- A removal of all abilities and the mana of a land type -------------------------

/// `actor`'s Dryad Arbor under `actor`'s Dress Down ("Creatures lose all
/// abilities"), then `after`: Yavimaya, Cradle of Growth entering, Navigator's
/// Compass making the Arbor a Forest, or Abundant Growth enchanting it.
fn dryad_arbor_under_dress_down_then(actor: PlayerId, after: &str) -> (GameState, ObjectId) {
    let mut state = game(actor);
    let arbor = put(&mut state, actor, "Dryad Arbor", Zone::Battlefield);
    cast_from_pool(&mut state, actor, "Dress Down", &[ManaColor::U], 1, &[]);
    match after {
        "Yavimaya, Cradle of Growth" => {
            let yavimaya = put(&mut state, actor, after, Zone::Hand);
            event::propose_and_commit(
                &mut state,
                ProposedEvent::zone_change(yavimaya, Zone::Battlefield),
            );
            settled(&mut state);
        }
        "Navigator's Compass" => compass_adds(&mut state, actor, arbor, 4),
        "Abundant Growth" => {
            let growth = put(&mut state, actor, after, Zone::Hand);
            pool(&mut state, actor, &[ManaColor::G], 0);
            cast(&mut state, growth, &[Target::Object(arbor)]);
            settled(&mut state);
            assert_eq!(state.objects.get(growth).zone, Zone::Battlefield);
        }
        other => panic!("{other}"),
    }
    assert!(!state.objects.get(arbor).tapped);
    (state, arbor)
}

/// The mana ability that comes with a basic land type belongs to the type
/// (305.6), and Dress Down's "lose all abilities" removes it in layer 6
/// whatever the timestamp of the effect that gave the type (613.1): a Dryad
/// Arbor under Dress Down does not tap for {G} when Yavimaya enters or
/// Navigator's Compass makes it a Forest later, by hand or in the planner.
#[test]
fn a_later_land_type_does_not_give_mana_through_dress_down_both_seats() {
    for actor in [P0, P1] {
        for after in ["Yavimaya, Cradle of Growth", "Navigator's Compass"] {
            let (mut state, arbor) = dryad_arbor_under_dress_down_then(actor, after);
            assert!(engine::has_effective_subtype(
                &state,
                arbor,
                mtg_kernel::card_def::Subtype::Forest
            ));
            next(&mut state);
            assert_eq!(tapped_colors(&state, arbor), Vec::new(), "{after}: by hand");
            assert!(planned(&state, actor, arbor).is_none(), "{after}: planner");
        }
    }
}

/// Abundant Growth's grant is a layer-6 effect: one that enchants a Dryad
/// Arbor after Dress Down has the later timestamp and applies (613.7), so the
/// Arbor taps for any color.
#[test]
fn abundant_growth_after_dress_down_gives_any_color_both_seats() {
    for actor in [P0, P1] {
        let (mut state, arbor) = dryad_arbor_under_dress_down_then(actor, "Abundant Growth");
        assert_offers(
            &mut state,
            arbor,
            &WUBRG,
            "Abundant Growth after Dress Down",
        );
    }
}

/// A Navigator's Compass record saved before records carried a timestamp
/// loads with timestamp 0, so a land type it added under a land-type setter
/// counts as earlier than the setter: the land has the setter's type only.
#[test]
fn a_compass_record_without_a_timestamp_loads_as_earlier_than_the_setter_both_seats() {
    for actor in [P0, P1] {
        let (state, volcanic) = volcanic_under_spreading_seas_then_compass(actor);
        let mut json = serde_json::to_value(&state).unwrap();
        let records = json["eternal_v1"]["s1d"]["extra_land_types"]
            .as_array_mut()
            .expect("the Compass record");
        assert_eq!(records.len(), 1);
        assert!(records[0]["timestamp"].as_u64().unwrap() > 0);
        records[0].as_object_mut().unwrap().remove("timestamp");
        let mut loaded: GameState = serde_json::from_value(json).unwrap();
        let reloaded = serde_json::to_value(&loaded).unwrap();
        assert_eq!(
            reloaded["eternal_v1"]["s1d"]["extra_land_types"][0]["timestamp"],
            serde_json::json!(0)
        );
        assert!(!engine::has_effective_subtype(
            &loaded,
            volcanic,
            mtg_kernel::card_def::Subtype::Mountain
        ));
        assert_offers(&mut loaded, volcanic, &[ManaColor::U], "an old record");
    }
}
