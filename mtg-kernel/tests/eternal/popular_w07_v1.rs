//! Native rules tests for the December 2026 W07 cards.
#![cfg(feature = "popular-202612-fixtures")]

use mtg_kernel::card_def::{card_id_by_name, Keywords, CARD_DEFS};
use mtg_kernel::engine::{self, Action, Decision, OptionalCostChoice};
use mtg_kernel::event::CommittedEvent;
use mtg_kernel::ids::{ObjectId, PlayerId};
use mtg_kernel::mana::ManaColor;
use mtg_kernel::state::{GameObject, GameState, ObjectStateV4, Step, Target, Zone};

const P0: PlayerId = PlayerId::P0;
const P1: PlayerId = PlayerId::P1;
const THOR: &str = "Thor, God of Thunder";

fn id(name: &str) -> u16 {
    card_id_by_name(name).unwrap_or_else(|| panic!("{name}"))
}

fn game(library: &[&str]) -> GameState {
    let ids: Vec<u16> = library.iter().map(|name| id(name)).collect();
    let mut state = GameState::new_from_libraries(
        &ids,
        &ids,
        |id| CARD_DEFS[id as usize].object_name.into(),
        0x1178_0007,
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

fn keyword(state: &GameState, object: ObjectId, kw: Keywords) -> bool {
    engine::has_effective_keyword(state, object, kw)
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

#[test]
fn thor_recovers_only_own_eligible_cards_and_deals_spell_value_damage() {
    let mut s = plains();
    let equipment = put(&mut s, P0, "Lightning Greaves", Zone::Graveyard);
    let instant = put(&mut s, P0, "Lightning Bolt", Zone::Graveyard);
    let sorcery = put(&mut s, P0, "Ponder", Zone::Graveyard);
    put(&mut s, P0, "Mind Stone", Zone::Graveyard);
    put(&mut s, P1, "Lightning Bolt", Zone::Graveyard);
    let thor = put(&mut s, P0, THOR, Zone::Hand);
    pool(&mut s, P0, &[ManaColor::R; 2], 3);
    cast(&mut s, thor, &[]);
    let Some(Decision::ChooseTargets { legal_targets, .. }) = settle(&mut s) else {
        panic!("expected Thor target")
    };
    assert_eq!(legal_targets.len(), 3);
    for id in [equipment, instant, sorcery] {
        assert!(legal_targets.contains(&Target::Object(id)));
    }
    choose_target(&mut s, Target::Object(equipment));
    settled(&mut s);
    assert!(keyword(&s, thor, Keywords::FLYING));
    assert_eq!(zone(&s, equipment), Zone::Exile);
    to_next_turn(&mut s);
    to_next_turn(&mut s);
    pool(&mut s, P0, &[ManaColor::G], 2);
    let elves = put(&mut s, P0, "Llanowar Elves", Zone::Hand);
    cast(&mut s, elves, &[]);
    settled(&mut s);
    let mut expired = s.clone();
    to_next_turn(&mut expired);
    to_next_turn(&mut expired);
    pool(&mut expired, P0, &[], 2);
    assert!(!castable(&mut expired, equipment));
    cast(&mut s, equipment, &[]);
    choose_target(&mut s, Target::Player(P1));
    settled(&mut s);
    assert_eq!(life(&s, P1), 18);
    assert_eq!(zone(&s, equipment), Zone::Battlefield);
}

#[test]
fn thor_retains_mana_value_after_a_counterspell() {
    let mut s = plains();
    put(&mut s, P0, THOR, Zone::Battlefield);
    let stone = put(&mut s, P0, "Mind Stone", Zone::Hand);
    let counter = put(&mut s, P1, "Counterspell", Zone::Hand);
    pool(&mut s, P0, &[], 2);
    pool(&mut s, P1, &[ManaColor::U; 2], 0);
    cast(&mut s, stone, &[]);
    choose_target(&mut s, Target::Player(P1));
    act(&mut s, Action::Pass);
    cast(&mut s, counter, &[Target::Object(stone)]);
    settled(&mut s);
    assert_eq!(zone(&s, stone), Zone::Graveyard);
    assert_eq!(life(&s, P1), 18);
}

const TABLET: &str = "Tablet of Discovery";

#[test]
fn tablet_menu_encodes_and_consumes_both_red_abilities() {
    use mtg_kernel::card_def::ManaSpendRestrictionDef;
    use mtg_kernel::rl::ActionSemanticV1;
    use mtg_kernel::rl_session::{
        FastActorResponseV1, FastActorSessionV1, FlatActionDecisionSliceBuffersV2, FlatActionKindV1,
    };

    // This environment seed deals the single Tablet to P0. Play it on turn
    // three, then use the next main phase, after its graveyard grant expires.
    let mountains = vec![id("Mountain"); 60];
    let mut deck = mountains.clone();
    deck[0] = id(TABLET);
    let mut session = FastActorSessionV1::reset_with_explicit_decks_and_limits_flat_action_v2_environment_v2_with_starting_player_v1(
        1178, 1186, 128, 128, ["tablet".into(), "mountains".into()], [deck, mountains], P0,
    )
    .unwrap();
    let opening = session.game_state();
    let tablet = *opening.players[0]
        .hand
        .iter()
        .find(|&&object| opening.objects.get(object).card_def == id(TABLET))
        .expect("the seeded opening hand contains Tablet");
    let (header, menu) = loop {
        let FastActorResponseV1::Decision(header) = session.current_response() else {
            panic!(
                "no Tablet priority window: {:?}",
                session.current_response()
            );
        };
        let state = session.game_state();
        let menu = session.diagnostic_current_action_semantics().unwrap();
        let board = &state.players[0].battlefield;
        if header.acting_player == P0.into()
            && state.active_player == P0
            && state.step == Step::Main1
            && board.contains(&tablet)
            && board
                .iter()
                .all(|&object| !state.objects.get(object).tapped)
        {
            break (header, menu);
        }
        let index = menu
            .iter()
            .position(|a| {
                matches!(
                    a,
                    ActionSemanticV1::PlayLand { .. } | ActionSemanticV1::CastSpell { .. }
                )
            })
            .or_else(|| {
                menu.iter()
                    .position(|a| matches!(a, ActionSemanticV1::Pass { .. }))
            })
            .unwrap_or_else(|| panic!("unexpected setup decision: {menu:?}"));
        session
            .step(header.episode_id, header.step, index as u32)
            .unwrap();
    };

    // The ordinary tap has no choice. The second, explicit red row must
    // survive both cache construction and consume-time relation validation.
    let mut actions = vec![Default::default(); menu.len()];
    let slice = session
        .encode_current_flat_action_slice_v2(
            header,
            &mut FlatActionDecisionSliceBuffersV2 {
                actions: &mut actions,
                refs: &mut vec![Default::default(); menu.len()],
                objects: &mut vec![Default::default(); menu.len()],
            },
        )
        .unwrap();
    let mut rows = Vec::new();
    let mut mountain_count = 0;
    for (index, action) in menu.iter().enumerate() {
        if let ActionSemanticV1::ActivateManaAbility {
            actor,
            source,
            mana_choice,
            cost_target,
        } = action
        {
            assert_eq!(*actor, header.acting_player);
            assert!(cost_target.is_none());
            assert_eq!(actions[index].kind, FlatActionKindV1::ActivateManaAbility);
            if ObjectId(source.arena_id) == tablet {
                rows.push((index, *mana_choice));
            } else {
                assert_eq!(source.card_db_id, id("Mountain"));
                assert_eq!(*mana_choice, Some(ManaColor::R));
                assert_eq!(actions[index].mana_choice, 4);
                mountain_count += 1;
            }
        }
    }
    assert_eq!(mountain_count, 3);
    let [(ordinary, None), (double, Some(ManaColor::R))] = rows.as_slice() else {
        panic!("unexpected Tablet rows: {rows:?}");
    };
    assert_eq!(*double, ordinary + 1);
    assert_eq!(actions[*ordinary].mana_choice, 0);
    assert_eq!(actions[*double].mana_choice, 4);
    for (index, red, restricted) in [(*ordinary, 1, 0), (*double, 0, 2)] {
        let mut branch = session.clone();
        branch
            .consume_current_flat_action_slice_v2(slice.binding, index as u32)
            .unwrap();
        let state = branch.game_state();
        assert!(state.objects.get(tablet).tapped);
        let seat = &state.players[0];
        assert_eq!(seat.mana_pool[ManaColor::R.pool_index()], red);
        assert_eq!(seat.restricted_mana_pool.0.len(), restricted);
        assert!(seat
            .restricted_mana_pool
            .0
            .iter()
            .all(|unit| unit.color == ManaColor::R
                && unit.source.object == tablet
                && unit.restriction == ManaSpendRestrictionDef::InstantOrSorcerySpellV1));
    }
}

#[test]
fn tablet_mills_and_allows_one_specific_land_this_turn() {
    let mut s = plains();
    let other = put(&mut s, P0, "Mountain", Zone::Graveyard);
    let top = put(&mut s, P0, "Mountain", Zone::Library);
    let tablet = put(&mut s, P0, TABLET, Zone::Hand);
    pool(&mut s, P0, &[ManaColor::R], 2);
    cast(&mut s, tablet, &[]);
    settled(&mut s);
    assert_eq!(zone(&s, top), Zone::Graveyard);
    let mut expired = s.clone();
    to_next_turn(&mut expired);
    to_next_turn(&mut expired);
    let _ = next(&mut expired);
    assert!(engine::step(&mut expired, Action::PlayLand(top)).is_err());
    let mut denied = s.clone();
    let _ = next(&mut denied);
    assert!(engine::step(&mut denied, Action::PlayLand(other)).is_err());
    act(&mut s, Action::PlayLand(top));
    assert_eq!(zone(&s, top), Zone::Battlefield);
    assert_eq!(s.players[0].lands_played_this_turn, 1);
}

#[test]
fn tablet_casts_milled_instant_with_restricted_double_red() {
    let mut s = plains();
    let top = put(&mut s, P0, "Lightning Strike", Zone::Library);
    let tablet = put(&mut s, P0, TABLET, Zone::Hand);
    let stone = put(&mut s, P0, "Mind Stone", Zone::Hand);
    pool(&mut s, P0, &[ManaColor::R], 2);
    cast(&mut s, tablet, &[]);
    settled(&mut s);
    assert!(!castable(&mut s, stone));
    let mut automatic = s.clone();
    cast(&mut automatic, top, &[Target::Player(P1)]);
    settled(&mut automatic);
    assert_eq!(life(&automatic, P1), 17);
    assert!(automatic.objects.get(tablet).tapped);
    assert!(!castable(&mut automatic, top));
    let mut ordinary = s.clone();
    act(&mut ordinary, Action::ActivateManaAbility(tablet));
    assert_eq!(ordinary.players[0].mana_pool[ManaColor::R.pool_index()], 1);
    assert!(ordinary.players[0].restricted_mana_pool.0.is_empty());
    act(
        &mut s,
        Action::ActivateManaAbilityChoice(tablet, ManaColor::R),
    );
    assert!(s.stack.is_empty());
    assert_eq!(s.players[0].mana_pool[ManaColor::R.pool_index()], 0);
    assert_eq!(s.players[0].restricted_mana_pool.0.len(), 2);
    assert!(!castable(&mut s, stone));
    cast(&mut s, top, &[Target::Player(P1)]);
    settled(&mut s);
    assert_eq!(life(&s, P1), 17);
    assert!(s.players[0].restricted_mana_pool.0.is_empty());
}

#[test]
fn tablet_leftover_red_can_pay_for_a_sorcery_but_not_a_permanent() {
    let mut s = plains();
    put(&mut s, P0, TABLET, Zone::Battlefield);
    let bolt = put(&mut s, P0, "Lightning Bolt", Zone::Hand);
    let artifact = put(&mut s, P0, "Chromatic Star", Zone::Hand);
    let chain = put(&mut s, P0, "Chain Lightning", Zone::Hand);
    cast(&mut s, bolt, &[Target::Player(P1)]);
    settled(&mut s);
    assert_eq!(s.players[0].restricted_mana_pool.0.len(), 1);
    assert!(!castable(&mut s, artifact));
    assert!(castable(&mut s, chain));
}

fn assert_tablet_mana(state: &GameState, tablet: ObjectId, ordinary: u8, restricted: usize) {
    use mtg_kernel::card_def::ManaSpendRestrictionDef;
    use mtg_kernel::mana::RestrictedManaUnitV1;
    use mtg_kernel::state::ObjectLinkV4;

    let mut expected = [0; 6];
    expected[ManaColor::R.pool_index()] = ordinary;
    assert_eq!(state.players[0].mana_pool, expected);
    let red = RestrictedManaUnitV1 {
        color: ManaColor::R,
        restriction: ManaSpendRestrictionDef::InstantOrSorcerySpellV1,
        source: ObjectLinkV4 {
            object: tablet,
            zone_change_count: state.objects.get(tablet).zone_change_count,
        },
        source_card_def: id(TABLET),
    };
    assert_eq!(
        state.players[0].restricted_mana_pool.0,
        vec![red; restricted]
    );
}

#[test]
fn tablet_floating_red_pays_the_pip_and_leaves_one_restricted_red() {
    let mut s = plains();
    let tablet = put(&mut s, P0, TABLET, Zone::Battlefield);
    let strike = put(&mut s, P0, "Lightning Strike", Zone::Hand);
    let star = put(&mut s, P0, "Chromatic Star", Zone::Hand);
    let bolt = put(&mut s, P0, "Lightning Bolt", Zone::Hand);
    pool(&mut s, P0, &[ManaColor::R], 0);

    cast(&mut s, strike, &[Target::Player(P1)]);
    settled(&mut s);
    assert!(s.objects.get(tablet).tapped);
    assert_tablet_mana(&s, tablet, 0, 1);
    assert!(!castable(&mut s, star));
    assert!(engine::step(&mut s, Action::CastSpell(star)).is_err());
    cast(&mut s, bolt, &[Target::Player(P1)]);
    settled(&mut s);
    assert_eq!(life(&s, P1), 14);
    assert_tablet_mana(&s, tablet, 0, 0);
}

#[test]
fn tablet_ordinary_and_wide_generic_payments_keep_the_surplus_and_events() {
    use CommittedEvent::{ManaAdded, Tap};

    // Exsanguinate is FDN-only. Day of Black Sun has the same {X}{B}{B}
    // cost here. At X = 255, floating red plus the double tap reaches 256.
    for (x, floating) in [(2, 1), (255, 254)] {
        let mut s = plains();
        let tablet = put(&mut s, P0, TABLET, Zone::Battlefield);
        let spell = put(&mut s, P0, "Day of Black Sun", Zone::Hand);
        let bolt = put(&mut s, P0, "Lightning Bolt", Zone::Hand);
        pool(&mut s, P0, &[ManaColor::B; 2], 0);
        s.players[0].mana_pool[ManaColor::R.pool_index()] = floating;

        cast_with_x(&mut s, spell, x, &[]);
        assert_eq!(s.stack.last().unwrap().v4.x_value, x);
        assert!(s.objects.get(tablet).tapped);
        assert_tablet_mana(&s, tablet, 0, 1);
        let events: Vec<_> = s
            .engine
            .event_history
            .iter()
            .filter(|event| matches!(event, Tap { .. } | ManaAdded { .. }))
            .cloned()
            .collect();
        let red = ManaAdded {
            player: P0,
            colors: vec![ManaColor::R],
        };
        assert_eq!(events, [Tap { object: tablet }, red.clone(), red]);
        settled(&mut s);
        cast(&mut s, bolt, &[Target::Player(P1)]);
        settled(&mut s);
        assert_eq!(life(&s, P1), 17);
        assert_tablet_mana(&s, tablet, 0, 0);
    }
}

fn assert_tablet_payment(s: &GameState, spell: ObjectId, tablet: ObjectId, total: u16) {
    let records = &s.eternal_v1.as_ref().unwrap().vintage.cast_mana;
    let record = records.iter().find(|r| r.spell.object == spell).unwrap();
    assert_eq!(
        record.spell.zone_change_count,
        s.objects.get(spell).zone_change_count
    );
    assert_eq!(record.total, total);
    assert!(record.colored);
    let mut taps = Vec::new();
    let mut added = Vec::new();
    for event in &s.engine.event_history {
        match event {
            CommittedEvent::Tap { object } => taps.push(*object),
            CommittedEvent::ManaAdded { player: P0, colors } => added.extend_from_slice(colors),
            _ => {}
        }
    }
    assert_eq!(taps, [tablet]);
    assert_eq!(added, [ManaColor::R; 2]);
}

#[test]
fn tablet_mixed_payments_keep_orchard_triggers_and_wild_growth_mana() {
    // Sphere raises X to X + 1 generic. The land pays the second black
    // pip and Tablet pays two generic in both the ordinary and wide plans.
    for x in [2_u16, 255] {
        for orchard in [false, true] {
            let mut s = plains();
            let land = put(
                &mut s,
                P0,
                if orchard {
                    "Forbidden Orchard"
                } else {
                    "Swamp"
                },
                Zone::Battlefield,
            );
            if !orchard {
                let aura = put(&mut s, P0, "Wild Growth", Zone::Hand);
                pool(&mut s, P0, &[ManaColor::G], 0);
                cast(&mut s, aura, &[Target::Object(land)]);
                settled(&mut s);
                assert_eq!(s.objects.get(aura).v4.attached_to.unwrap().object, land);
            }
            let tablet = put(&mut s, P0, TABLET, Zone::Battlefield);
            put(&mut s, P1, "Sphere of Resistance", Zone::Battlefield);
            let spell = put(&mut s, P0, "Day of Black Sun", Zone::Hand);
            pool(&mut s, P0, &[ManaColor::B], 0);
            s.players[0].mana_pool[ManaColor::R.pool_index()] = (x - 1) as u8;
            cast_with_x(&mut s, spell, x, &[]);
            assert!(s.objects.get(land).tapped && s.objects.get(tablet).tapped);
            assert_eq!(s.stack[0].source, spell);
            assert_eq!(s.stack[0].v4.x_value, x);
            assert!(s.players[0].restricted_mana_pool.is_empty());
            let mut expected = [0; 6];
            expected[ManaColor::G.pool_index()] = u8::from(!orchard);
            assert_eq!(s.players[0].mana_pool, expected);
            if orchard {
                // Observe the Spirit before the sweeper resolves.
                assert_eq!(s.stack.len(), 2);
                assert_eq!(s.stack[1].source, land);
                act(&mut s, Action::Pass);
                act(&mut s, Action::Pass);
                assert!(matches!(next(&mut s), Decision::CastSpellOrPass { .. }));
                assert_eq!(s.stack.len(), 1);
                assert!(s.players[1].battlefield.iter().any(|&object| s
                    .objects
                    .get(object)
                    .card_def
                    == id("Colorless Spirit Token")));
            }
            settled(&mut s);
            assert_eq!(zone(&s, spell), Zone::Graveyard);
        }
    }
}

#[test]
fn tablet_memory_deluge_looks_at_four_after_both_red_pay_generic() {
    for explicit in [false, true] {
        let mut s = plains();
        let tablet = put(&mut s, P0, TABLET, Zone::Battlefield);
        let spell = put(&mut s, P0, "Memory Deluge", Zone::Hand);
        pool(&mut s, P0, &[ManaColor::U; 2], 0);
        if explicit {
            act(
                &mut s,
                Action::ActivateManaAbilityChoice(tablet, ManaColor::R),
            );
        }
        cast(&mut s, spell, &[]);
        assert!(matches!(next(&mut s), Decision::CastSpellOrPass { .. }));
        assert_tablet_payment(&s, spell, tablet, 4);
        assert_tablet_mana(&s, tablet, 0, 0);
        assert_eq!(s.stack.last().unwrap().v4.mana_spent.0, 4);
        let top = s.players[0].library[..4].to_vec();
        for (i, card) in [top[0], top[3]].into_iter().enumerate() {
            let Some(Decision::ChooseEffectTargets {
                min_targets: 2,
                max_targets: 2,
                legal_targets,
                selected_count,
                ..
            }) = settle(&mut s)
            else {
                panic!("expected Memory Deluge selection")
            };
            assert_eq!(usize::from(selected_count), i);
            assert_eq!(legal_targets.len(), 4 - i);
            assert!(legal_targets.contains(&Target::Object(card)));
            act(&mut s, Action::ChooseEffectTarget(Target::Object(card)));
        }
        settled(&mut s);
        assert_eq!(zone(&s, top[0]), Zone::Hand);
        assert_eq!(zone(&s, top[3]), Zone::Hand);
    }
}

fn cast_max_spree(s: &mut GameState, spell: ObjectId, target: ObjectId, maximum: u16) {
    cast(s, spell, &[]);
    let mut chose_count = false;
    let mut targeted = false;
    for _ in 0..3 {
        match next(s) {
            Decision::ChooseEffectOption { option_count, .. } => {
                assert_eq!(option_count, maximum + 1);
                chose_count = true;
                act(s, Action::ChooseEffectOption(maximum));
            }
            Decision::ChooseTargets { .. } => {
                targeted = true;
                choose_target(s, Target::Object(target));
            }
            Decision::CastSpellOrPass { .. } => break,
            other => panic!("unexpected Spree cast decision {other:?}"),
        }
    }
    assert!(chose_count && targeted);
}

#[test]
fn tablet_shattering_spree_offers_255_replications_and_pays_the_tax() {
    for explicit in [false, true] {
        let mut s = plains();
        let tablet = put(&mut s, P0, TABLET, Zone::Battlefield);
        let sphere = put(&mut s, P1, "Sphere of Resistance", Zone::Battlefield);
        let spell = put(&mut s, P0, "Shattering Spree", Zone::Hand);
        s.players[0].mana_pool[ManaColor::R.pool_index()] = 255;
        if explicit {
            act(
                &mut s,
                Action::ActivateManaAbilityChoice(tablet, ManaColor::R),
            );
        }
        // 256 colored pips plus the Sphere's generic tax. The last two
        // units come from the same tap when paying automatically.
        cast_max_spree(&mut s, spell, sphere, 255);
        assert_tablet_payment(&s, spell, tablet, 257);
        assert_tablet_mana(&s, tablet, 0, 0);
    }
}

#[test]
fn tablet_skips_an_overflowing_growth_tap_but_keeps_a_payable_replication() {
    // The Mountain is first in the payment order. Without the tax its
    // bonus would overflow green. With the tax, spending one green first
    // leaves room for the triggered unit.
    for (red, taxed, maximum) in [(254, false, 255), (253, false, 254), (254, true, 255)] {
        let mut s = plains();
        let mountain = put(&mut s, P0, "Mountain", Zone::Battlefield);
        let growth = put(&mut s, P0, "Wild Growth", Zone::Hand);
        pool(&mut s, P0, &[ManaColor::G], 0);
        cast(&mut s, growth, &[Target::Object(mountain)]);
        settled(&mut s);
        let tablet = put(&mut s, P0, TABLET, Zone::Battlefield);
        let target = put(
            &mut s,
            P1,
            if taxed {
                "Sphere of Resistance"
            } else {
                "Mind Stone"
            },
            Zone::Battlefield,
        );
        let spell = put(&mut s, P0, "Shattering Spree", Zone::Hand);
        s.players[0].mana_pool[ManaColor::R.pool_index()] = red;
        s.players[0].mana_pool[ManaColor::G.pool_index()] = 255;
        cast_max_spree(&mut s, spell, target, maximum);
        assert_eq!(s.objects.get(mountain).tapped, taxed);
        assert!(s.objects.get(tablet).tapped);
        assert_eq!(s.players[0].mana_pool[ManaColor::G.pool_index()], 255);
        assert_eq!(s.players[0].mana_pool[ManaColor::R.pool_index()], 0);
        assert_eq!(
            s.players[0].restricted_mana_pool.0.len(),
            usize::from(taxed)
        );
    }
}

#[test]
fn tablet_earthquake_uses_all_256_red_whether_floated_or_paid_automatically() {
    for floating in [253_u8, 254, 255] {
        for explicit in [false, true] {
            let mut s = plains();
            let tablet = put(&mut s, P0, TABLET, Zone::Battlefield);
            let spell = put(&mut s, P0, "Earthquake", Zone::Hand);
            s.players[0].mana_pool[ManaColor::R.pool_index()] = floating;
            if explicit {
                act(
                    &mut s,
                    Action::ActivateManaAbilityChoice(tablet, ManaColor::R),
                );
                assert_tablet_mana(&s, tablet, floating, 2);
            }

            // Earthquake costs {X}{R}. With 253 already floating, X = 254
            // exhausts the pool. With 254 or 255, the menu reaches X = 255.
            let x = (u16::from(floating) + 1).min(255);
            act(&mut s, Action::CastSpell(spell));
            assert!(matches!(
                next(&mut s),
                Decision::ChooseEffectOption { option_count, .. } if option_count == x + 1
            ));
            act(&mut s, Action::ChooseEffectOption(x));
            let _ = next(&mut s);
            assert_eq!(s.stack.last().unwrap().v4.x_value, x);
            assert!(s.objects.get(tablet).tapped);
            assert_tablet_payment(&s, spell, tablet, x + 1);
            // Already-floating restricted red is spent first. Autopay
            // spends the ordinary pool before tapping for the final unit.
            let excess = floating == 255;
            assert_tablet_mana(
                &s,
                tablet,
                u8::from(excess && explicit),
                usize::from(excess && !explicit),
            );
        }
    }
}

#[test]
fn tablet_second_tap_owns_the_surplus_after_spending_the_first_double() {
    for float_first in [false, true] {
        let mut s = plains();
        let first = put(&mut s, P0, TABLET, Zone::Battlefield);
        let second = put(&mut s, P0, TABLET, Zone::Battlefield);
        let spell = put(&mut s, P0, "Breath Weapon", Zone::Hand);
        if float_first {
            act(
                &mut s,
                Action::ActivateManaAbilityChoice(first, ManaColor::R),
            );
            assert_tablet_mana(&s, first, 0, 2);
        }
        // The first tap pays {R} and one generic whether it was activated
        // explicitly or by the planner. The remaining red belongs to the second.
        cast(&mut s, spell, &[]);
        settled(&mut s);
        let taps: Vec<_> = s
            .engine
            .event_history
            .iter()
            .filter_map(|event| match event {
                CommittedEvent::Tap { object } => Some(*object),
                _ => None,
            })
            .collect();
        assert_eq!(taps, [first, second]);
        assert_tablet_mana(&s, second, 0, 1);
    }
}

#[test]
fn tablet_manual_taps_preserve_floating_red_near_the_pool_limit() {
    use mtg_kernel::state::{AbilityKindV4, AbilityUseV4};

    for (floating, double) in [(254, false), (254, true), (255, true)] {
        let mut s = plains();
        let tablet = put(&mut s, P0, TABLET, Zone::Battlefield);
        s.players[0].mana_pool[ManaColor::R.pool_index()] = floating;
        let action = if double {
            Action::ActivateManaAbilityChoice(tablet, ManaColor::R)
        } else {
            Action::ActivateManaAbility(tablet)
        };
        act(&mut s, action);
        assert!(s.engine.halted.is_none());
        assert!(s.stack.is_empty());
        let source = s.objects.get(tablet);
        assert!(source.tapped);
        assert_eq!(
            source.v4.ability_uses_this_turn,
            [AbilityUseV4 {
                ability_kind: AbilityKindV4::Mana,
                ability_index: u16::from(double),
                uses: 1,
            }]
        );
        assert_eq!(
            &s.engine.event_history[..],
            &[
                CommittedEvent::Tap { object: tablet },
                CommittedEvent::ManaAdded {
                    player: P0,
                    colors: vec![ManaColor::R; if double { 2 } else { 1 }],
                },
            ]
        );
        if double {
            assert_tablet_mana(&s, tablet, floating, 2);
        } else {
            assert_tablet_mana(&s, tablet, 255, 0);
        }
    }
}

fn cast_with_x(state: &mut GameState, spell: ObjectId, x: u16, targets: &[Target]) {
    assert!(
        castable(state, spell),
        "{} not castable",
        state.objects.get(spell).name
    );
    act(state, Action::CastSpell(spell));
    let mut targets = targets.iter();
    loop {
        match next(state) {
            Decision::ChooseTargets { legal_targets, .. } => {
                let target = targets.next().expect("a target prompt for no target");
                assert!(
                    legal_targets.contains(target),
                    "{target:?} not in {legal_targets:?}"
                );
                act(state, Action::ChooseTarget(*target));
            }
            Decision::ChooseEffectOption { option_count, .. } => {
                assert!(x < option_count, "X = {x} of {option_count} options");
                act(state, Action::ChooseEffectOption(x));
            }
            Decision::ChooseFullRangeCastXValueV59 { .. } => {
                act(state, Action::ChooseEffectOption(x));
            }
            _ => break,
        }
    }
    assert!(targets.next().is_none(), "a target was never asked for");
}

#[test]
fn beza_compares_each_resource_on_resolution_including_itself() {
    for deficit in 0..16 {
        let mut s = plains();
        let beza = put(&mut s, P0, "Beza, the Bounding Spring", Zone::Hand);
        if deficit & 1 != 0 {
            put(&mut s, P1, "Plains", Zone::Battlefield);
        }
        if deficit & 2 != 0 {
            s.players[0].life = 19;
        }
        put(&mut s, P1, "Llanowar Elves", Zone::Battlefield);
        if deficit & 4 != 0 {
            put(&mut s, P1, "Llanowar Elves", Zone::Battlefield);
        }
        if deficit & 8 != 0 {
            put(&mut s, P1, "Plains", Zone::Hand);
        }
        pool(&mut s, P0, &[ManaColor::W; 2], 2);
        cast(&mut s, beza, &[]);
        settled(&mut s);
        let count = |name: &str| {
            s.players[0]
                .battlefield
                .iter()
                .filter(|&&obj| s.objects.get(obj).card_def == id(name))
                .count()
        };
        assert_eq!(count("Treasure Token"), usize::from(deficit & 1 != 0));
        assert_eq!(life(&s, P0), if deficit & 2 != 0 { 23 } else { 20 });
        assert_eq!(count("Fish Token"), 2 * usize::from(deficit & 4 != 0));
        assert_eq!(s.players[0].hand.len(), usize::from(deficit & 8 != 0));
    }
}

#[test]
fn outrageous_robbery_conceals_from_owner_and_permits_land_and_off_color_spell_later() {
    let mut s = plains();
    let spell = put(&mut s, P0, "Outrageous Robbery", Zone::Hand);
    let land = put(&mut s, P1, "Mountain", Zone::Library);
    let elves = put(&mut s, P1, "Llanowar Elves", Zone::Library);
    pool(&mut s, P0, &[ManaColor::B; 2], 2);
    cast_with_x(&mut s, spell, 2, &[Target::Player(P1)]);
    settled(&mut s);
    for card in [land, elves] {
        assert_eq!(zone(&s, card), Zone::Exile);
        assert_eq!(
            s.objects
                .get(card)
                .v4
                .face_down_v1
                .as_ref()
                .unwrap()
                .lookers,
            1
        );
    }
    let surface = mtg_kernel::surface_v2::HarnessSurfaceV2::new();
    let view = |player| mtg_kernel::rl::observe_v2(&s, &surface, player, 0).unwrap();
    assert_eq!(view(P0).known_face_down_cards.len(), 2);
    assert!(view(P1).known_face_down_cards.is_empty());
    to_next_turn(&mut s);
    to_next_turn(&mut s);
    act(&mut s, Action::PlayLand(land));
    assert_eq!(s.objects.get(land).controller, P0);
    cast(&mut s, elves, &[]);
    settled(&mut s);
    assert_eq!(s.objects.get(elves).controller, P0);
    assert_eq!(s.objects.get(elves).owner, P1);
    assert_eq!(zone(&s, elves), Zone::Battlefield);
}

#[test]
fn strategic_betrayal_opponent_chooses_a_creature_and_exiles_graveyard_even_without_one() {
    for creatures in [false, true] {
        let mut s = plains();
        let spell = put(&mut s, P0, "Strategic Betrayal", Zone::Hand);
        let own = put(&mut s, P0, "Plains", Zone::Graveyard);
        let other = put(&mut s, P1, "Plains", Zone::Graveyard);
        let pair = creatures.then(|| {
            [
                put(&mut s, P1, "Llanowar Elves", Zone::Battlefield),
                put(&mut s, P1, "Llanowar Elves", Zone::Battlefield),
            ]
        });
        pool(&mut s, P0, &[ManaColor::B], 1);
        cast(&mut s, spell, &[Target::Player(P1)]);
        if let Some([first, second]) = pair {
            assert!(matches!(
                settle(&mut s),
                Some(Decision::ChooseEffectTargets {
                    player: P1,
                    min_targets: 1,
                    max_targets: 1,
                    ..
                })
            ));
            choose_target(&mut s, Target::Object(second));
            settled(&mut s);
            assert_eq!(zone(&s, first), Zone::Battlefield);
            assert_eq!(zone(&s, second), Zone::Exile);
        } else {
            settled(&mut s);
        }
        assert_eq!(zone(&s, other), Zone::Exile);
        assert_eq!(zone(&s, own), Zone::Graveyard);
    }
}

#[test]
fn day_of_black_sun_removes_indestructible_and_death_abilities_only_through_x() {
    let mut s = plains();
    let lage = put(&mut s, P1, "Marit Lage Token", Zone::Battlefield);
    s.objects.get_mut(lage).v4.is_token = true;
    let small = put(&mut s, P0, "Clockwork Percussionist", Zone::Battlefield);
    let large = put(&mut s, P1, THOR, Zone::Battlefield);
    let spell = put(&mut s, P0, "Day of Black Sun", Zone::Hand);
    assert!(keyword(&s, lage, Keywords::INDESTRUCTIBLE));
    pool(&mut s, P0, &[ManaColor::B; 2], 1);
    cast_with_x(&mut s, spell, 1, &[]);
    settled(&mut s);
    assert_ne!(zone(&s, lage), Zone::Battlefield);
    assert_eq!(zone(&s, small), Zone::Graveyard);
    assert!(s.engine.exile_play_permissions.is_empty());
    assert_eq!(zone(&s, large), Zone::Battlefield);
    assert!(keyword(&s, large, Keywords::FLYING));
}

#[test]
fn dream_beavers_drains_then_scries_one() {
    for bottom in [false, true] {
        let mut s = plains();
        let top = put(&mut s, P0, "Island", Zone::Library);
        let beavers = put(&mut s, P0, "Dream Beavers", Zone::Hand);
        pool(&mut s, P0, &[ManaColor::B], 0);
        cast(&mut s, beavers, &[]);
        assert!(matches!(
            settle(&mut s),
            Some(Decision::ChooseEffectTargets {
                player: P0,
                max_targets: 1,
                ..
            })
        ));
        assert_eq!((life(&s, P0), life(&s, P1)), (21, 19));
        assert!(keyword(&s, beavers, Keywords::FLYING));
        if bottom {
            choose_target(&mut s, Target::Object(top));
        } else {
            act(&mut s, Action::FinishEffectSelection);
        }
        while let Some(d) = settle(&mut s) {
            act(&mut s, first_answer(d));
        }
        let library = &s.players[0].library;
        assert_eq!(
            if bottom {
                library.last()
            } else {
                library.first()
            },
            Some(&top)
        );
    }
}

#[test]
fn we_say_thee_nay_offers_the_target_controller_two_or_four_mana() {
    for (teamwork, budget, pay) in [
        (false, 2, true),
        (false, 2, false),
        (true, 2, false),
        (true, 4, true),
    ] {
        let mut s = plains();
        let stone = put(&mut s, P0, "Mind Stone", Zone::Hand);
        let counter = put(&mut s, P1, "We Say Thee Nay!", Zone::Hand);
        let a = put(&mut s, P1, "Thraben Inspector", Zone::Battlefield);
        let b = put(&mut s, P1, "Thraben Inspector", Zone::Battlefield);
        pool(&mut s, P0, &[], 2 + budget);
        pool(&mut s, P1, &[ManaColor::U], 1);
        cast(&mut s, stone, &[]);
        act(&mut s, Action::Pass);
        act(&mut s, Action::CastSpell(counter));
        let mut offered = false;
        while let Some(d) = settle(&mut s) {
            let action = match d {
                Decision::ChooseCastMode { .. } => Action::ChooseCastMode(if teamwork {
                    engine::CastMode::Alternative
                } else {
                    engine::CastMode::Normal
                }),
                Decision::ChooseEffectBoolean { player: P0, .. } => {
                    offered = true;
                    Action::ChooseEffectBoolean(pay)
                }
                other => first_answer(other),
            };
            act(&mut s, action);
        }
        assert_eq!(offered, !teamwork || budget >= 4);
        assert_eq!(s.objects.get(a).tapped, teamwork);
        assert_eq!(s.objects.get(b).tapped, teamwork);
        assert_eq!(
            zone(&s, stone),
            if pay {
                Zone::Battlefield
            } else {
                Zone::Graveyard
            }
        );
        if pay {
            assert_eq!(s.players[0].mana_pool[ManaColor::C.pool_index()], 0);
        }
    }
}

#[test]
fn deadly_cover_up_evidence_search_selects_any_number_and_replaces_only_hand_cards() {
    for paid in [false, true] {
        let mut s = plains();
        let evidence = put(&mut s, P0, "Gurmag Angler", Zone::Graveyard);
        // A lone evidence candidate is automatically selected.
        let spare = put(&mut s, P0, "Plains", Zone::Graveyard);
        let spell = put(&mut s, P0, "Deadly Cover-Up", Zone::Hand);
        let own = put(&mut s, P0, "Llanowar Elves", Zone::Battlefield);
        let victim = put(&mut s, P1, "Llanowar Elves", Zone::Battlefield);
        let grave = put(&mut s, P1, "Llanowar Elves", Zone::Graveyard);
        let hand = put(&mut s, P1, "Llanowar Elves", Zone::Hand);
        let keep = put(&mut s, P1, "Llanowar Elves", Zone::Hand);
        let lib = put(&mut s, P1, "Llanowar Elves", Zone::Library);
        pool(&mut s, P0, &[ManaColor::B; 2], 3);
        cast(&mut s, spell, &[]);
        act(&mut s, Action::ChooseEffectOption(u16::from(paid)));
        if paid {
            choose_target(&mut s, Target::Object(evidence));
            act(&mut s, Action::FinishEffectSelection);
            assert!(matches!(
                settle(&mut s),
                Some(Decision::ChooseEffectTargets {
                    player: P0,
                    min_targets: 1,
                    ..
                })
            ));
            choose_target(&mut s, Target::Object(victim));
            assert!(matches!(
                next(&mut s),
                Decision::ChooseEffectTargets {
                    player: P0,
                    min_targets: 0,
                    max_targets: 4,
                    ..
                }
            ));
            for card in [grave, hand, lib] {
                choose_target(&mut s, Target::Object(card));
            }
            act(&mut s, Action::FinishEffectSelection);
        }
        settled(&mut s);
        assert_eq!(zone(&s, own), Zone::Graveyard);
        assert_eq!(zone(&s, spare), Zone::Graveyard);
        assert_eq!(zone(&s, keep), Zone::Hand);
        assert_eq!(s.players[1].hand.len(), 2);
        for card in [evidence, victim, grave] {
            assert_eq!(
                zone(&s, card),
                if paid { Zone::Exile } else { Zone::Graveyard }
            );
        }
        assert_eq!(zone(&s, hand), if paid { Zone::Exile } else { Zone::Hand });
        assert_eq!(
            zone(&s, lib),
            if paid { Zone::Exile } else { Zone::Library }
        );
    }
}

#[test]
fn head_of_the_hunt_replaces_opposing_deaths_even_when_it_dies_in_the_same_batch() {
    let mut s = plains();
    let head = put(&mut s, P0, "Head of the Hunt", Zone::Battlefield);
    let mine = put(&mut s, P0, "Thraben Inspector", Zone::Battlefield);
    let theirs = put(&mut s, P1, "Clockwork Percussionist", Zone::Battlefield);
    let their_token = put(&mut s, P1, "Fish Token", Zone::Battlefield);
    s.objects.get_mut(their_token).v4.is_token = true;
    let wipe = put(&mut s, P0, "Damnation", Zone::Hand);
    pool(&mut s, P0, &[ManaColor::B; 2], 2);
    cast(&mut s, wipe, &[]);
    settled(&mut s);
    assert_eq!(zone(&s, head), Zone::Graveyard);
    assert_eq!(zone(&s, mine), Zone::Graveyard);
    assert_eq!(zone(&s, theirs), Zone::Exile);
    assert!(s.engine.exile_play_permissions.is_empty());
    assert_eq!(s.players[0].battlefield.len(), 2);
    for &wolf in &s.players[0].battlefield {
        assert_eq!(s.objects.get(wolf).card_def, id("Wolf Token"));
        assert_eq!(engine::effective_power(&s, wolf), 2);
        assert_eq!(engine::effective_toughness(&s, wolf), 2);
    }
}

#[test]
fn head_of_the_hunt_has_flash_and_the_wolf_is_a_counterable_trigger() {
    let mut s = plains();
    let victim = put(&mut s, P1, "Llanowar Elves", Zone::Battlefield);
    let bolt = put(&mut s, P0, "Lightning Bolt", Zone::Hand);
    let head = put(&mut s, P0, "Head of the Hunt", Zone::Hand);
    let stifle = put(&mut s, P0, "Stifle", Zone::Hand);
    pool(&mut s, P0, &[ManaColor::R, ManaColor::B, ManaColor::B], 2);
    cast(&mut s, bolt, &[Target::Object(victim)]);
    cast(&mut s, head, &[]);
    run_until(
        &mut s,
        |s| {
            s.stack.last().is_some_and(|item| {
                item.source == head
                    && item.kind == mtg_kernel::state::StackItemKind::TriggeredAbility
            })
        },
        |_, _| None,
    );
    assert_eq!(zone(&s, victim), Zone::Exile);
    assert_eq!(s.players[0].battlefield.len(), 1);
    let trigger = s.stack.last().unwrap().v4.stack_item_id;
    pool(&mut s, P0, &[ManaColor::U], 0);
    cast(&mut s, stifle, &[Target::StackItem(trigger)]);
    settled(&mut s);
    assert_eq!(s.players[0].battlefield, vec![head]);
}

fn exile_answer(state: &mut GameState, player: PlayerId, victim: ObjectId, index: u16) {
    let decision = settle(state).expect("competing exile replacements");
    assert!(
        matches!(decision, Decision::ChooseEffectOption {
        player: chooser, source, option_count: 2,
    } if chooser == player && source == victim),
        "{decision:?}"
    );
    let menu = mtg_kernel::event::popular_exile_v1::public_menu(state, player).unwrap();
    assert_eq!((menu.player, menu.source), (player, victim));
    assert_eq!(zone(state, victim), Zone::Battlefield);
    assert!(engine::step(&mut state.clone(), Action::ChooseEffectOption(2)).is_err());
    act(state, Action::ChooseEffectOption(index));
}

fn count_permanents(state: &GameState, player: PlayerId, name: &str) -> usize {
    state.players[player.index()]
        .battlefield
        .iter()
        .filter(|&&object| state.objects.get(object).card_def == id(name))
        .count()
}

#[test]
fn head_of_the_hunt_and_vren_choose_per_creature_before_the_batch_moves() {
    use mtg_kernel::event::{self, ProposedEvent};
    let mut s = plains();
    let head = put(&mut s, P0, "Head of the Hunt", Zone::Battlefield);
    put(&mut s, P0, "Vren, the Relentless", Zone::Battlefield);
    let stolen = put(&mut s, P1, "Llanowar Elves", Zone::Battlefield);
    s.objects.get_mut(stolen).owner = P0;
    let other = put(&mut s, P1, "Thraben Inspector", Zone::Battlefield);
    event::propose_and_commit_batch(
        &mut s,
        [stolen, other]
            .into_iter()
            .map(|object| ProposedEvent::zone_change(object, Zone::Graveyard))
            .collect(),
    );
    let mut replay = s.clone();
    for game in [&mut s, &mut replay] {
        let choice = mtg_kernel::event::popular_exile_v1::public_menu(game, P1).unwrap();
        assert!(matches!(choice.outcomes.as_slice(), [
            mtg_kernel::event::popular_exile_v1::PublicOutcomeV1::Exile,
            mtg_kernel::event::popular_exile_v1::PublicOutcomeV1::ExileWithWolfTrigger { source },
        ] if *source == head));
        exile_answer(game, P1, stolen, 1);
        assert_eq!(zone(game, stolen), Zone::Battlefield);
        assert_eq!(count_permanents(game, P0, "Wolf Token"), 0);
        exile_answer(game, P1, other, 0);
        settled(game);
        assert_eq!(zone(game, stolen), Zone::Exile);
        assert_eq!(zone(game, other), Zone::Exile);
        assert_eq!(count_permanents(game, P0, "Wolf Token"), 1);
        game.step = Step::Main2;
        act(game, Action::Pass);
        act(game, Action::Pass);
        settled(game);
        assert_eq!(game.step, Step::End);
        assert_eq!(count_permanents(game, P0, "Vren Rat Token"), 2);
    }
    assert_eq!(s, replay);
}

#[test]
fn head_of_the_hunt_or_voidwalker_never_awards_both_on_a_lethal_spell() {
    for choose_head in [false, true] {
        let mut s = plains();
        put(&mut s, P0, "Head of the Hunt", Zone::Battlefield);
        put(&mut s, P0, "Dauthi Voidwalker", Zone::Battlefield);
        let victim = put(&mut s, P1, "Llanowar Elves", Zone::Battlefield);
        let bolt = put(&mut s, P0, "Lightning Bolt", Zone::Hand);
        pool(&mut s, P0, &[ManaColor::R], 0);
        cast(&mut s, bolt, &[Target::Object(victim)]);
        exile_answer(&mut s, P1, victim, u16::from(choose_head));
        settled(&mut s);
        assert_eq!(zone(&s, victim), Zone::Exile);
        assert_eq!(
            mtg_kernel::eternal_e9b_v1::has_void_counter(&s, victim),
            !choose_head
        );
        assert_eq!(
            count_permanents(&s, P0, "Wolf Token"),
            usize::from(choose_head)
        );
    }
}

#[test]
fn head_of_the_hunt_and_sanctifier_offer_a_single_move_choice_and_reject_tampering() {
    use mtg_kernel::event::{self, ProposedEvent};
    for choose_head in [false, true] {
        let mut s = plains();
        let head = put(&mut s, P1, "Head of the Hunt", Zone::Battlefield);
        put(&mut s, P0, "Sanctifier en-Vec", Zone::Battlefield);
        let victim = put(&mut s, P0, "Clockwork Percussionist", Zone::Battlefield);
        event::propose_and_commit(&mut s, ProposedEvent::zone_change(victim, Zone::Graveyard));
        let mut stale = s.clone();
        stale.objects.get_mut(head).zone_change_count += 1;
        assert!(mtg_kernel::linked_aura_operation_v1::validate(&stale).is_err());
        exile_answer(&mut s, P0, victim, u16::from(choose_head));
        settled(&mut s);
        assert_eq!(zone(&s, victim), Zone::Exile);
        assert_eq!(
            count_permanents(&s, P1, "Wolf Token"),
            usize::from(choose_head)
        );
    }
}

#[test]
fn head_of_the_hunt_simultaneous_menus_use_active_player_first() {
    use mtg_kernel::event::{self, ProposedEvent};
    let mut s = plains();
    for player in [P0, P1] {
        put(&mut s, player, "Head of the Hunt", Zone::Battlefield);
        put(&mut s, player, "Vren, the Relentless", Zone::Battlefield);
    }
    let first = put(&mut s, P0, "Llanowar Elves", Zone::Battlefield);
    let second = put(&mut s, P1, "Llanowar Elves", Zone::Battlefield);
    event::propose_and_commit_batch(
        &mut s,
        [second, first]
            .into_iter()
            .map(|object| ProposedEvent::zone_change(object, Zone::Graveyard))
            .collect(),
    );
    exile_answer(&mut s, P0, first, 0);
    assert_eq!(zone(&s, first), Zone::Battlefield);
    exile_answer(&mut s, P1, second, 1);
    settled(&mut s);
    assert_eq!(count_permanents(&s, P0, "Wolf Token"), 1);
    assert_eq!(count_permanents(&s, P1, "Wolf Token"), 0);
}

#[test]
fn spider_sense_counters_instants_or_sorceries_but_not_permanent_spells() {
    for name in ["Lightning Bolt", "Chain Lightning", "Mind Stone"] {
        let mut s = plains();
        let spell = put(&mut s, P0, name, Zone::Hand);
        let sense = put(&mut s, P1, "Spider-Sense", Zone::Hand);
        pool(&mut s, P0, &[ManaColor::R], 2);
        pool(&mut s, P1, &[ManaColor::U], 1);
        let permanent = name == "Mind Stone";
        let targets = [Target::Player(P1)];
        cast(&mut s, spell, if permanent { &[] } else { &targets });
        act(&mut s, Action::Pass);
        assert_eq!(castable(&mut s, sense), !permanent);
        if !permanent {
            cast(&mut s, sense, &[Target::Object(spell)]);
            settled(&mut s);
            assert_eq!(zone(&s, spell), Zone::Graveyard);
            assert_eq!(life(&s, P1), 20);
        }
    }
}

#[test]
fn spider_sense_web_slinging_returns_only_a_tapped_creature_to_counter_a_trigger() {
    let mut s = plains();
    let inspector = put(&mut s, P0, "Thraben Inspector", Zone::Hand);
    // A mana creature could pay the normal spell's generic cost.
    let creature = put(&mut s, P1, "Thraben Inspector", Zone::Battlefield);
    let sense = put(&mut s, P1, "Spider-Sense", Zone::Hand);
    pool(&mut s, P0, &[ManaColor::W], 0);
    pool(&mut s, P1, &[ManaColor::U], 0);
    cast(&mut s, inspector, &[]);
    run_until(
        &mut s,
        |s| {
            s.stack
                .last()
                .is_some_and(|i| i.kind == mtg_kernel::state::StackItemKind::TriggeredAbility)
        },
        |_, _| None,
    );
    let trigger = s.stack.last().unwrap().v4.stack_item_id;
    act(&mut s, Action::Pass);
    assert!(!castable(&mut s, sense));
    s.objects.get_mut(creature).tapped = true;
    assert!(castable(&mut s, sense));
    act(&mut s, Action::CastSpell(sense));
    while let Some(d) = settle(&mut s) {
        let action = match d {
            Decision::ChooseTargets { legal_targets, .. } => {
                assert_eq!(legal_targets, vec![Target::StackItem(trigger)]);
                Action::ChooseTarget(Target::StackItem(trigger))
            }
            other => first_answer(other),
        };
        act(&mut s, action);
    }
    assert_eq!(zone(&s, creature), Zone::Hand);
    assert_eq!(s.players[0].battlefield, vec![inspector]);
}

const RIVER: &str = "Riverchurn Monument";

#[test]
fn riverchurn_mills_both_libraries_together_after_each_owner_orders() {
    let mut s = plains();
    let source = put(&mut s, P0, RIVER, Zone::Battlefield);
    let first = s.players[0].library[..2].to_vec();
    let second = s.players[1].library[..2].to_vec();
    pool(&mut s, P0, &[], 1);
    act(&mut s, Action::ActivateAbility(source, 0));
    choose_target(&mut s, Target::Player(P1));
    choose_target(&mut s, Target::Player(P0));
    for (player, cards) in [(P0, &first), (P1, &second)] {
        let decision = settle(&mut s).expect("private mill ordering");
        assert!(
            matches!(decision, Decision::ChooseEffectTargets {player: seat, min_targets: 2, max_targets: 2, ..} if seat == player)
        );
        assert!(s.players.iter().all(|p| p.graveyard.is_empty()));
        // With one card left, the engine appends the forced final card.
        choose_target(&mut s, Target::Object(cards[1]));
    }
    settled(&mut s);
    assert_eq!(
        s.players[0].graveyard,
        first.into_iter().rev().collect::<Vec<_>>()
    );
    assert_eq!(
        s.players[1].graveyard,
        second.into_iter().rev().collect::<Vec<_>>()
    );
}

#[test]
fn riverchurn_exhaust_counts_each_graveyard_on_resolution() {
    let mut s = plains();
    let source = put(&mut s, P0, RIVER, Zone::Battlefield);
    let bolt = put(&mut s, P0, "Lightning Bolt", Zone::Hand);
    put(&mut s, P0, "Island", Zone::Graveyard);
    for _ in 0..3 {
        put(&mut s, P1, "Forest", Zone::Graveyard);
    }
    pool(&mut s, P0, &[ManaColor::U; 2], 2);
    act(&mut s, Action::ActivateAbility(source, 1));
    choose_target(&mut s, Target::Player(P0));
    choose_target(&mut s, Target::Player(P1));
    pool(&mut s, P0, &[ManaColor::R], 0);
    cast(&mut s, bolt, &[Target::Player(P1)]);
    while let Some(choice) = settle(&mut s) {
        act(&mut s, first_answer(choice));
    }
    assert_eq!(s.players[0].graveyard.len(), 4);
    assert_eq!(s.players[1].graveyard.len(), 6);
    assert_eq!(s.players[0].library.len(), 18);
    assert_eq!(s.players[1].library.len(), 17);
}

#[test]
fn riverchurn_exhaust_survives_countering_and_zero_targets_but_is_local_to_the_source() {
    for counter in [true, false] {
        let mut s = plains();
        let source = put(&mut s, P0, RIVER, Zone::Battlefield);
        let other = put(&mut s, P0, RIVER, Zone::Battlefield);
        put(&mut s, P1, "Forest", Zone::Graveyard);
        let stifle = put(&mut s, P0, "Stifle", Zone::Hand);
        pool(&mut s, P0, &[ManaColor::U; 2], 2);
        act(&mut s, Action::ActivateAbility(source, 1));
        if counter {
            choose_target(&mut s, Target::Player(P1));
        }
        act(&mut s, Action::FinishEffectSelection);
        if counter {
            let _ = priority(&mut s);
            let ability = s.stack.last().unwrap().v4.stack_item_id;
            pool(&mut s, P0, &[ManaColor::U], 0);
            cast(&mut s, stifle, &[Target::StackItem(ability)]);
        }
        settled(&mut s);
        assert_eq!(s.players[1].graveyard.len(), 1);
        assert!(s.objects.get(source).tapped);
        to_next_turn(&mut s);
        to_next_turn(&mut s);
        pool(&mut s, P0, &[ManaColor::U; 2], 2);
        let available = priority(&mut s).1;
        assert!(available.contains(&(source, 0)));
        assert!(!available.contains(&(source, 1)));
        assert!(available.contains(&(other, 1)));
        act(&mut s, Action::ActivateAbility(other, 1));
        choose_target(&mut s, Target::Player(P1));
        act(&mut s, Action::FinishEffectSelection);
        settled(&mut s);
        assert_eq!(s.players[1].graveyard.len(), 2);
    }
}
