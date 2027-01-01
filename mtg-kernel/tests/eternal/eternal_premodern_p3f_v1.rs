//! Premodern sideboard wave P3f: native rules tests for the cards that
//! complete Mono-Black Control's 75.
#![cfg(feature = "eternal-fixtures")]

use mtg_kernel::card_def::{
    card_id_by_name, mana_color_mask, CardCapability, CardDef, CardType, Keywords, Subtype,
    CARD_DEFS,
};
use mtg_kernel::engine::{self, Action, CastMode, Decision};
use mtg_kernel::eternal_premodern_p3f_v1::{
    minus_two_minus_one_counters, processor_payment, read_state,
};
use mtg_kernel::ids::{ObjectId, PlayerId};
use mtg_kernel::mana::ManaColor;
use mtg_kernel::state::{GameObject, GameState, ObjectStateV4, StackItemKind, Step, Target, Zone};

const P0: PlayerId = PlayerId::P0;
const P1: PlayerId = PlayerId::P1;

const P3F_CARDS: [&str; 3] = ["Contagion", "Lurking Skirge", "Phyrexian Processor"];

fn def(name: &str) -> &'static CardDef {
    &CARD_DEFS[id(name) as usize]
}

fn id(name: &str) -> u16 {
    card_id_by_name(name).unwrap_or_else(|| panic!("{name}"))
}

/// A first main phase with P0 active and holding priority. Each library
/// holds twenty Islands, and both hands are empty.
fn islands() -> GameState {
    let ids = vec![id("Island"); 20];
    let mut state = GameState::new_from_libraries(
        &ids,
        &ids,
        |id| CARD_DEFS[id as usize].object_name.into(),
        0x5033_4600_0001,
    );
    state.active_player = P0;
    state.priority_player = P0;
    state.step = Step::Main1;
    assert!(state.players.iter().all(|seat| seat.hand.is_empty()));
    state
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

fn life(state: &GameState, player: PlayerId) -> i32 {
    state.players[player.index()].life
}

fn power_toughness(state: &GameState, object: ObjectId) -> (i32, i32) {
    (
        engine::effective_power(state, object),
        engine::effective_toughness(state, object),
    )
}

fn has_type(state: &GameState, object: ObjectId, card_type: CardType) -> bool {
    engine::object_has_type(state, object, card_type)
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

fn choose_target(state: &mut GameState, target: Target) {
    match next(state) {
        Decision::ChooseTargets { legal_targets, .. } => {
            assert!(
                legal_targets.contains(&target),
                "{target:?} not in {legal_targets:?}"
            );
            act(state, Action::ChooseTarget(target));
        }
        other => panic!("expected targets, got {other:?}"),
    }
}

/// Casts `spell` for its mana cost, answering each target prompt from
/// `targets` in order.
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

/// A serialized round trip of `state`.
fn restored(state: &GameState) -> GameState {
    serde_json::from_slice(&serde_json::to_vec(state).unwrap()).unwrap()
}

/// Plays on until `stop` holds before a decision, passing priority, not
/// attacking or blocking and keeping triggers in order.
fn pass_until(state: &mut GameState, stop: impl Fn(&GameState) -> bool) {
    for _ in 0..3000 {
        let decision = next(state);
        if stop(state) {
            return;
        }
        let action = match decision {
            Decision::CastSpellOrPass { .. } => Action::Pass,
            Decision::DeclareAttackers { .. } => Action::DeclareAttackers(Vec::new()),
            Decision::DeclareBlockers { .. } => Action::DeclareBlockers(Vec::new()),
            Decision::OrderTriggers { pending, .. } => {
                Action::OrderTriggers((0..pending.len()).collect())
            }
            other => panic!("unexpected choice: {other:?}"),
        };
        act(state, action);
    }
    panic!("condition never held");
}

// ---- Characteristics -----------------------------------------------------------

#[test]
fn p3f_cards_are_full_with_their_printed_characteristics() {
    for name in P3F_CARDS {
        assert_eq!(def(name).capability, CardCapability::Full, "{name}");
        assert!(!def(name).is_token, "{name}");
    }
    let contagion = def("Contagion");
    assert!(contagion.has_type(CardType::Instant));
    assert_eq!(
        (contagion.mana_value, contagion.colors),
        (5, &[ManaColor::B][..])
    );
    let skirge = def("Lurking Skirge");
    assert!(skirge.has_type(CardType::Enchantment) && !skirge.has_type(CardType::Creature));
    assert_eq!((skirge.mana_value, skirge.colors), (2, &[ManaColor::B][..]));
    let processor = def("Phyrexian Processor");
    assert!(processor.has_type(CardType::Artifact));
    assert_eq!((processor.mana_value, processor.colors), (4, &[][..]));
    assert_eq!(processor.activated_abilities.len(), 1);
    let minion = def("Phyrexian Minion Token");
    assert!(minion.is_token && minion.has_type(CardType::Creature));
    assert_eq!(minion.colors, &[ManaColor::B][..]);
    assert_eq!(minion.subtypes, &[Subtype::Phyrexian, Subtype::Minion][..]);
}

// ---- Contagion ------------------------------------------------------------------

#[test]
fn contagion_divides_two_minus_two_minus_one_counters_among_its_targets() {
    let mut state = islands();
    let angler = put(&mut state, P1, "Gurmag Angler", Zone::Battlefield);
    state.objects.get_mut(angler).counters.plus1_plus1 = 1;
    let elves = put(&mut state, P1, "Llanowar Elves", Zone::Battlefield);
    let island = put(&mut state, P1, "Island", Zone::Battlefield);
    let first = put(&mut state, P0, "Contagion", Zone::Hand);
    let second = put(&mut state, P0, "Contagion", Zone::Hand);

    // The other Contagion in hand could pay the alternative cost, so the
    // mode is asked. Two picks among creatures only: two targets get one
    // counter each.
    pool(&mut state, P0, &[ManaColor::B, ManaColor::B], 3);
    assert!(castable(&mut state, first));
    act(&mut state, Action::CastSpell(first));
    let mut picks = vec![Target::Object(elves), Target::Object(angler)];
    let mut mode_asked = false;
    while let Some(decision) = settle(&mut state) {
        let action = match decision {
            Decision::ChooseCastMode { options, .. } => {
                assert!(options.contains(&CastMode::Alternative));
                mode_asked = true;
                Action::ChooseCastMode(CastMode::Normal)
            }
            Decision::ChooseTargets { legal_targets, .. } => {
                assert!(legal_targets.contains(&Target::Object(angler)));
                assert!(legal_targets.contains(&Target::Object(elves)));
                assert!(!legal_targets.contains(&Target::Object(island)), "a land");
                assert!(!legal_targets.contains(&Target::Player(P1)), "a player");
                Action::ChooseTarget(picks.pop().expect("two picks"))
            }
            other => panic!("unexpected choice: {other:?}"),
        };
        act(&mut state, action);
    }
    assert!(mode_asked && picks.is_empty());
    assert_eq!(zone(&state, second), Zone::Hand, "paid with mana");
    assert_eq!(minus_two_minus_one_counters(&state, angler), 1);
    assert_eq!(power_toughness(&state, angler), (4, 5), "a 6/6 with one");
    assert_ne!(zone(&state, elves), Zone::Battlefield, "a 1/1 dies at -1/0");

    // One creature picked twice is one target with both counters. -2/-1
    // counters don't annihilate with +1/+1 counters (704.5q).
    pool(&mut state, P0, &[ManaColor::B, ManaColor::B], 3);
    cast(
        &mut state,
        second,
        &[Target::Object(angler), Target::Object(angler)],
    );
    let mut copy = restored(&state);
    assert_eq!(state.state_hash(), copy.state_hash());
    for continued in [&mut state, &mut copy] {
        settled(continued);
        assert_eq!(minus_two_minus_one_counters(continued, angler), 3);
        assert_eq!(continued.objects.get(angler).counters.plus1_plus1, 1);
        assert_eq!(power_toughness(continued, angler), (0, 3));
    }
    assert_eq!(state.state_hash(), copy.state_hash());

    // The Elves' counter is dropped as the next turn begins.
    assert_eq!(read_state(&state).unwrap().minus_two_minus_one.len(), 2);
    pass_until(&mut state, |state| state.active_player == P1);
    assert_eq!(read_state(&state).unwrap().minus_two_minus_one.len(), 1);
    assert_eq!(minus_two_minus_one_counters(&state, angler), 3);
}

#[test]
fn contagion_can_be_cast_for_one_life_and_another_black_card() {
    let mut state = islands();
    let elves = put(&mut state, P1, "Llanowar Elves", Zone::Battlefield);
    let contagion = put(&mut state, P0, "Contagion", Zone::Hand);

    // Without mana and without another black card it can't be cast.
    assert!(!castable(&mut state, contagion), "it can't exile itself");

    let ritual = put(&mut state, P0, "Dark Ritual", Zone::Hand);
    assert!(castable(&mut state, contagion));
    act(&mut state, Action::CastSpell(contagion));
    let mut picks = 0;
    while let Some(decision) = settle(&mut state) {
        let action = match decision {
            Decision::ChooseCastMode { options, .. } => {
                assert!(options.contains(&CastMode::Alternative));
                Action::ChooseCastMode(CastMode::Alternative)
            }
            Decision::ChooseCostTargets { candidates, .. } => {
                assert_eq!(candidates, vec![ritual], "only another black card");
                Action::ChooseCostTarget(ritual)
            }
            Decision::ChooseTargets { .. } => {
                picks += 1;
                Action::ChooseTarget(Target::Object(elves))
            }
            other => panic!("unexpected choice: {other:?}"),
        };
        act(&mut state, action);
    }
    assert_eq!(picks, 2);
    assert_eq!(life(&state, P0), 19);
    assert_eq!(zone(&state, ritual), Zone::Exile);
    assert_eq!(zone(&state, contagion), Zone::Graveyard);
    assert_ne!(zone(&state, elves), Zone::Battlefield);
}

// ---- Lurking Skirge -------------------------------------------------------------

/// Settles like `settled`, returning the most triggers of `source` that
/// waited at once, pending or on the stack.
fn settle_counting_triggers(state: &mut GameState, source: ObjectId) -> usize {
    let mut most = 0;
    for _ in 0..200 {
        let decision = next(state);
        let waiting = state
            .stack
            .iter()
            .filter(|item| item.kind == StackItemKind::TriggeredAbility && item.source == source)
            .count()
            + state
                .engine
                .pending_triggers
                .iter()
                .filter(|trigger| trigger.source == source)
                .count();
        most = most.max(waiting);
        match decision {
            Decision::OrderTriggers { pending, .. } => {
                act(state, Action::OrderTriggers((0..pending.len()).collect()))
            }
            Decision::CastSpellOrPass { .. }
                if state.stack.is_empty() && state.engine.pending_triggers.is_empty() =>
            {
                return most
            }
            Decision::CastSpellOrPass { .. } => act(state, Action::Pass),
            other => panic!("unexpected choice: {other:?}"),
        }
    }
    panic!("did not settle");
}

#[test]
fn lurking_skirge_becomes_a_flying_imp_when_an_opponents_creature_dies() {
    let mut state = islands();
    let skirge = put(&mut state, P0, "Lurking Skirge", Zone::Battlefield);
    let mine = put(&mut state, P0, "Llanowar Elves", Zone::Battlefield);
    let elves = put(&mut state, P1, "Llanowar Elves", Zone::Battlefield);
    let goblin = token(&mut state, P1, "Goblin Token");
    let fanatic = put(&mut state, P1, "Mogg Fanatic", Zone::Battlefield);
    let first_bolt = put(&mut state, P0, "Lightning Bolt", Zone::Hand);
    let second_bolt = put(&mut state, P0, "Lightning Bolt", Zone::Hand);
    let pyroclasm = put(&mut state, P0, "Pyroclasm", Zone::Hand);

    // A creature put into its controller's own graveyard doesn't trigger it.
    pool(&mut state, P0, &[ManaColor::R], 0);
    cast(&mut state, first_bolt, &[Target::Object(mine)]);
    assert_eq!(settle_counting_triggers(&mut state, skirge), 0);
    assert_eq!(zone(&state, mine), Zone::Graveyard);
    assert!(has_type(&state, skirge, CardType::Enchantment));
    assert!(!has_type(&state, skirge, CardType::Creature));

    // Three of the opponent's creatures die at once, a token among them:
    // three triggers. The first to resolve changes the Skirge; the others
    // find it no longer an enchantment (603.4).
    pool(&mut state, P0, &[ManaColor::R], 1);
    cast(&mut state, pyroclasm, &[]);
    let mut copy = restored(&state);
    assert_eq!(state.state_hash(), copy.state_hash());
    for continued in [&mut state, &mut copy] {
        assert_eq!(settle_counting_triggers(continued, skirge), 3);
        assert_eq!(read_state(continued).unwrap().skirges.len(), 1);
    }
    assert_eq!(state.state_hash(), copy.state_hash());
    for object in [elves, goblin, fanatic] {
        assert_ne!(zone(&state, object), Zone::Battlefield);
    }

    // A 3/2 black Phyrexian Imp creature with flying, and no longer an
    // enchantment.
    assert!(has_type(&state, skirge, CardType::Creature));
    assert!(!has_type(&state, skirge, CardType::Enchantment));
    assert!(engine::has_effective_subtype(
        &state,
        skirge,
        Subtype::Phyrexian
    ));
    assert!(engine::has_effective_subtype(&state, skirge, Subtype::Imp));
    assert_eq!(power_toughness(&state, skirge), (3, 2));
    assert!(engine::has_effective_keyword(
        &state,
        skirge,
        Keywords::FLYING
    ));
    assert_eq!(
        engine::object_color_mask(&state, skirge),
        mana_color_mask(ManaColor::B)
    );

    // The change has no duration, and a later death doesn't trigger it.
    let turn = state.turn;
    pass_until(&mut state, |state| {
        state.active_player == P0 && state.step == Step::Main1 && state.turn > turn
    });
    assert!(has_type(&state, skirge, CardType::Creature));
    assert_eq!(power_toughness(&state, skirge), (3, 2));
    let elves = put(&mut state, P1, "Llanowar Elves", Zone::Battlefield);
    pool(&mut state, P0, &[ManaColor::R], 0);
    cast(&mut state, second_bolt, &[Target::Object(elves)]);
    assert_eq!(settle_counting_triggers(&mut state, skirge), 0);
    assert_eq!(zone(&state, elves), Zone::Graveyard);
    assert_eq!(read_state(&state).unwrap().skirges.len(), 1);
}

// ---- Phyrexian Processor --------------------------------------------------------

#[test]
fn phyrexian_processor_pays_life_as_it_enters_for_its_minions() {
    let mut state = islands();
    let processor = put(&mut state, P0, "Phyrexian Processor", Zone::Hand);
    let crumble = put(&mut state, P1, "Crumble", Zone::Hand);

    pool(&mut state, P0, &[], 4);
    cast(&mut state, processor, &[]);
    match settle(&mut state) {
        Some(Decision::ChooseEffectOption {
            player,
            source,
            option_count,
        }) => {
            // Any amount from 0 to its controller's life (119.4).
            assert_eq!((player, source, option_count), (P0, processor, 21));
        }
        other => panic!("expected the life payment, got {other:?}"),
    }
    let mut probe = state.clone();
    assert!(engine::step(&mut probe, Action::ChooseEffectOption(21)).is_err());
    let mut copy = restored(&state);
    assert_eq!(state.state_hash(), copy.state_hash());
    for continued in [&mut state, &mut copy] {
        act(continued, Action::ChooseEffectOption(7));
        settled(continued);
        assert_eq!(life(continued, P0), 13);
        assert_eq!(processor_payment(continued, processor), Some(7));
    }

    // "{4}, {T}: Create an X/X black Phyrexian Minion creature token": X is
    // the life paid, still known when the Processor is destroyed in
    // response.
    pool(&mut state, P0, &[], 4);
    assert!(priority(&mut state).1.contains(&(processor, 0)));
    act(&mut state, Action::ActivateAbility(processor, 0));
    assert!(matches!(
        next(&mut state),
        Decision::CastSpellOrPass { player, .. } if player == P0
    ));
    act(&mut state, Action::Pass);
    pool(&mut state, P1, &[ManaColor::G], 0);
    assert!(castable(&mut state, crumble), "P1 holds priority");
    act(&mut state, Action::CastSpell(crumble));
    choose_target(&mut state, Target::Object(processor));
    settled(&mut state);
    assert_eq!(zone(&state, processor), Zone::Graveyard);
    assert_eq!(life(&state, P0), 17, "Crumble's 4 life");
    let minions = state.players[0]
        .battlefield
        .iter()
        .copied()
        .filter(|&object| {
            CARD_DEFS[state.objects.get(object).card_def as usize].name == "Phyrexian Minion Token"
        })
        .collect::<Vec<_>>();
    assert_eq!(minions.len(), 1);
    let minion = minions[0];
    assert!(state.objects.get(minion).v4.is_token);
    assert_eq!(power_toughness(&state, minion), (7, 7));
    assert!(has_type(&state, minion, CardType::Creature));
    assert!(engine::has_effective_subtype(
        &state,
        minion,
        Subtype::Minion
    ));
    assert!(engine::has_effective_subtype(
        &state,
        minion,
        Subtype::Phyrexian
    ));
    let mut copy = restored(&state);
    assert_eq!(state.state_hash(), copy.state_hash());
    assert_eq!(power_toughness(&copy, minion), (7, 7));

    // The payment of the incarnation that left is dropped as the next turn
    // begins; the Minion keeps its size.
    pass_until(&mut copy, |state| state.active_player == P1);
    let records = read_state(&copy).unwrap();
    assert!(records.payments.is_empty());
    assert_eq!(records.minions.len(), 1);
    assert_eq!(power_toughness(&copy, minion), (7, 7));
}

#[test]
fn phyrexian_processor_that_paid_nothing_makes_minions_that_die() {
    let mut state = islands();
    let processor = put(&mut state, P0, "Phyrexian Processor", Zone::Hand);
    pool(&mut state, P0, &[], 4);
    cast(&mut state, processor, &[]);
    match settle(&mut state) {
        Some(Decision::ChooseEffectOption { option_count, .. }) => assert_eq!(option_count, 21),
        other => panic!("expected the life payment, got {other:?}"),
    }
    act(&mut state, Action::ChooseEffectOption(0));
    settled(&mut state);
    assert_eq!(life(&state, P0), 20, "paying 0 life is allowed");
    assert_eq!(processor_payment(&state, processor), Some(0));
    pool(&mut state, P0, &[], 4);
    act(&mut state, Action::ActivateAbility(processor, 0));
    settled(&mut state);
    assert!(
        state.players[0].battlefield.iter().all(|&object| {
            CARD_DEFS[state.objects.get(object).card_def as usize].name != "Phyrexian Minion Token"
        }),
        "a 0/0 Minion dies"
    );
}

// ---- Records about a permanent that phases out ----------------------------------

/// #1573. A permanent that phases out and back in is the same permanent: its
/// counters stay, and the choices made for it as it entered are not made again
/// (702.26d). While it is phased out it is treated as though it does not exist
/// (702.26b).
mod records_survive_phasing {
    use super::*;
    use mtg_kernel::card_def::Supertype;
    use mtg_kernel::state::ObjectLinkV4;
    use mtg_kernel::{
        eternal_pauper_e8b_v1 as e8b, eternal_premodern_p2a_v1 as p2a,
        eternal_premodern_p2b_v1 as p2b, eternal_premodern_p2d_v1 as p2d,
        eternal_premodern_p3b_v1 as p3b,
    };

    const SEATS: [PlayerId; 2] = [P0, P1];
    /// The first option of "unless you pay": paying.
    const PAY: Action = Action::ChooseEffectOption(0);

    /// `player`'s first main phase.
    fn main_of(player: PlayerId) -> GameState {
        let mut state = islands();
        state.active_player = player;
        state.priority_player = player;
        state
    }

    fn phased_out(state: &GameState, object: ObjectId) -> bool {
        mtg_kernel::state::object_is_phased_out(state, object)
    }

    /// Plays on to `player`'s next first main phase. `answer` replies to the
    /// choices it knows. Priority is passed, nobody attacks or blocks, and any
    /// other choice fails the test.
    fn play_to_main(
        state: &mut GameState,
        player: PlayerId,
        mut answer: impl FnMut(&GameState, &Decision) -> Option<Action>,
    ) {
        let mut turn_ended = state.active_player != player;
        for _ in 0..1000 {
            let decision = next(state);
            turn_ended |= state.active_player != player;
            if turn_ended
                && state.active_player == player
                && state.step == Step::Main1
                && matches!(decision, Decision::CastSpellOrPass { .. })
                && state.stack.is_empty()
                && state.engine.pending_triggers.is_empty()
            {
                return;
            }
            let action = answer(state, &decision).unwrap_or_else(|| match decision {
                Decision::CastSpellOrPass { .. } => Action::Pass,
                Decision::DeclareAttackers { .. } => Action::DeclareAttackers(Vec::new()),
                Decision::DeclareBlockers { .. } => Action::DeclareBlockers(Vec::new()),
                Decision::OrderTriggers { pending, .. } => {
                    Action::OrderTriggers((0..pending.len()).collect())
                }
                other => panic!("unexpected choice: {other:?}"),
            });
            act(state, action);
        }
        panic!("{player:?} never reached their main phase");
    }

    /// The same, when nobody may be asked for anything.
    fn to_main_of(state: &mut GameState, player: PlayerId) {
        play_to_main(state, player, |_, _| None);
    }

    /// Passes until `player` has priority.
    fn priority_of(state: &mut GameState, player: PlayerId) {
        for _ in 0..4 {
            match next(state) {
                Decision::CastSpellOrPass { player: holder, .. } if holder == player => return,
                Decision::CastSpellOrPass { .. } => act(state, Action::Pass),
                other => panic!("expected priority, got {other:?}"),
            }
        }
        panic!("{player:?} never had priority");
    }

    /// `player` phases `object` out: a creature with Talon Gates of Madara, an
    /// artifact with Vision Charm, and anything else with Vision Charm once
    /// Liquimetal Coating has made it an artifact.
    fn phase_out(state: &mut GameState, player: PlayerId, object: ObjectId) {
        if has_type(state, object, CardType::Artifact) {
            phase_out_with_charm(state, player, object);
        } else if has_type(state, object, CardType::Creature) {
            phase_out_with_gates(state, player, object);
        } else {
            let coating = put(state, player, "Liquimetal Coating", Zone::Battlefield);
            priority_of(state, player);
            act(state, Action::ActivateAbility(coating, 0));
            choose_target(state, Target::Object(object));
            settled(state);
            phase_out_with_charm(state, player, object);
        }
        settled(state);
        assert!(phased_out(state, object));
    }

    /// "Target artifact phases out."
    fn phase_out_with_charm(state: &mut GameState, player: PlayerId, artifact: ObjectId) {
        let charm = put(state, player, "Vision Charm", Zone::Hand);
        priority_of(state, player);
        pool(state, player, &[ManaColor::U], 0);
        act(state, Action::CastSpell(charm));
        match next(state) {
            Decision::ChooseSpellMode { legal_modes, .. } => {
                assert!(legal_modes.contains(&2));
                act(state, Action::ChooseSpellMode(2));
            }
            other => panic!("expected Vision Charm's modes, got {other:?}"),
        }
        choose_target(state, Target::Object(artifact));
    }

    /// Talon Gates enters from the hand for {4}, and its trigger phases the
    /// creature out.
    fn phase_out_with_gates(state: &mut GameState, player: PlayerId, creature: ObjectId) {
        let gates = put(state, player, "Talon Gates of Madara", Zone::Hand);
        priority_of(state, player);
        pool(state, player, &[], 4);
        act(state, Action::ActivateAbility(gates, 0));
        for _ in 0..60 {
            match next(state) {
                Decision::ChooseTargets { .. } => choose_target(state, Target::Object(creature)),
                _ if phased_out(state, creature) => return,
                Decision::CastSpellOrPass { .. } => act(state, Action::Pass),
                other => panic!("unexpected choice: {other:?}"),
            }
        }
        panic!("the creature never phased out");
    }

    /// Saves and reloads the game, plays the same stretch in both copies, and
    /// checks that they are still the same game.
    fn live_and_reloaded(mut live: GameState, play: impl Fn(&mut GameState)) {
        next(&mut live);
        let mut reloaded = restored(&live);
        assert!(live == reloaded, "the reload changed the game");
        play(&mut live);
        play(&mut reloaded);
        assert_eq!(next(&mut live), next(&mut reloaded));
        assert!(live == reloaded, "the reloaded game went another way");
        assert_eq!(live.state_hash(), reloaded.state_hash());
    }

    /// `owner`'s opponent phases `object` out in `owner`'s turn, so that it is
    /// away during the opponent's whole turn, or in their own. `check` starts
    /// in the opponent's main phase, before the untap step it returns in.
    fn phased_out_in_each_turn(
        start: &GameState,
        owner: PlayerId,
        object: ObjectId,
        check: impl Fn(&mut GameState),
    ) {
        let other = owner.opponent();
        for turn in [owner, other] {
            let mut state = start.clone();
            if state.active_player != turn {
                to_main_of(&mut state, turn);
            }
            phase_out(&mut state, other, object);
            live_and_reloaded(state, |game| {
                if turn == owner {
                    to_main_of(game, other);
                }
                assert!(phased_out(game, object));
                check(game);
            });
        }
    }

    /// `object` phases in as `owner`'s next turn begins, and nobody is asked
    /// for anything on the way to the main phase.
    fn phases_in(state: &mut GameState, owner: PlayerId, object: ObjectId) {
        to_main_of(state, owner);
        assert!(!phased_out(state, object));
        assert_eq!(zone(state, object), Zone::Battlefield);
    }

    /// `owner` returns `object` to their hand with Boomerang Basics. That is a
    /// real departure, unlike phasing out.
    fn bounce(state: &mut GameState, owner: PlayerId, object: ObjectId) {
        let basics = put(state, owner, "Boomerang Basics", Zone::Hand);
        pool(state, owner, &[ManaColor::U], 0);
        cast(state, basics, &[Target::Object(object)]);
        settled(state);
        assert_eq!(zone(state, object), Zone::Hand);
    }

    /// Fills `player`'s hand up to six cards or more, and returns how many.
    fn six_cards(state: &mut GameState, player: PlayerId) -> i32 {
        while state.players[player.index()].hand.len() < 6 {
            put(state, player, "Forest", Zone::Hand);
        }
        i32::try_from(state.players[player.index()].hand.len()).unwrap()
    }

    // ---- Black Vise ----

    fn cast_vise(state: &mut GameState, owner: PlayerId, vise: ObjectId) {
        pool(state, owner, &[], 1);
        cast(state, vise, &[]);
        settled(state);
        assert_eq!(zone(state, vise), Zone::Battlefield);
    }

    /// Position 1. The Vise still knows its chosen player after it phased in.
    #[test]
    fn black_vise_still_damages_its_chosen_player_after_phasing_in() {
        for owner in SEATS {
            let other = owner.opponent();
            let mut state = main_of(owner);
            let vise = put(&mut state, owner, "Black Vise", Zone::Hand);
            cast_vise(&mut state, owner, vise);
            phased_out_in_each_turn(&state, owner, vise, |game| {
                phases_in(game, owner, vise);
                assert_eq!(life(game, other), 20);
                let cards = six_cards(game, other);
                to_main_of(game, other);
                // Without the fix it deals no damage, now or later.
                assert_eq!(life(game, other), 20 - (cards - 4), "{owner:?}");
                assert_eq!(life(game, owner), 20);
            });
        }
    }

    /// While the Vise is phased out, its chosen player's upkeep passes without
    /// damage. The next one, with the Vise back, deals it.
    #[test]
    fn black_vise_does_nothing_in_an_upkeep_it_is_phased_out_for() {
        for owner in SEATS {
            let other = owner.opponent();
            let mut state = main_of(owner);
            let vise = put(&mut state, owner, "Black Vise", Zone::Hand);
            cast_vise(&mut state, owner, vise);
            phase_out(&mut state, other, vise);
            six_cards(&mut state, other);
            live_and_reloaded(state, |game| {
                to_main_of(game, other);
                assert!(phased_out(game, vise));
                assert_eq!(life(game, other), 20, "phased out");
                phases_in(game, owner, vise);
                let cards = six_cards(game, other);
                to_main_of(game, other);
                assert_eq!(life(game, other), 20 - (cards - 4), "{owner:?}");
            });
        }
    }

    /// A Vise that phased in, went to its owner's hand and was cast again is a
    /// new object with one choice, not two.
    #[test]
    fn black_vise_cast_again_after_phasing_deals_its_damage_once() {
        for owner in SEATS {
            let other = owner.opponent();
            let mut state = main_of(owner);
            let vise = put(&mut state, owner, "Black Vise", Zone::Hand);
            cast_vise(&mut state, owner, vise);
            phased_out_in_each_turn(&state, owner, vise, |game| {
                phases_in(game, owner, vise);
                bounce(game, owner, vise);
                cast_vise(game, owner, vise);
                assert_eq!(p2a::read_state(game).unwrap().vises.len(), 1);
                let cards = six_cards(game, other);
                to_main_of(game, other);
                assert_eq!(life(game, other), 20 - (cards - 4), "{owner:?}");
            });
        }
    }

    // ---- Phyrexian Processor ----

    /// `owner` casts Phyrexian Processor, is asked for `life + 1` amounts and
    /// pays `amount`.
    fn cast_processor(state: &mut GameState, owner: PlayerId, processor: ObjectId, amount: u16) {
        let options = u16::try_from(life(state, owner) + 1).unwrap();
        pool(state, owner, &[], 4);
        cast(state, processor, &[]);
        match settle(state) {
            Some(Decision::ChooseEffectOption {
                player,
                source,
                option_count,
            }) => assert_eq!((player, source, option_count), (owner, processor, options)),
            other => panic!("expected the life payment, got {other:?}"),
        }
        act(state, Action::ChooseEffectOption(amount));
        settled(state);
        assert_eq!(processor_payment(state, processor), Some(i32::from(amount)));
    }

    /// The Minion token the Processor's ability makes.
    fn make_minion(state: &mut GameState, owner: PlayerId, processor: ObjectId) -> ObjectId {
        pool(state, owner, &[], 4);
        act(state, Action::ActivateAbility(processor, 0));
        settled(state);
        let minion = *state.players[owner.index()].battlefield.last().unwrap();
        assert_eq!(
            CARD_DEFS[state.objects.get(minion).card_def as usize].name,
            "Phyrexian Minion Token"
        );
        minion
    }

    /// Position 2. The payment is not asked again, and the Minions are as big
    /// as before.
    #[test]
    fn phyrexian_processor_keeps_its_payment_through_phasing() {
        for owner in SEATS {
            let mut state = main_of(owner);
            let processor = put(&mut state, owner, "Phyrexian Processor", Zone::Hand);
            cast_processor(&mut state, owner, processor, 5);
            phased_out_in_each_turn(&state, owner, processor, |game| {
                // Without the fix this asks for the payment again.
                phases_in(game, owner, processor);
                assert_eq!(processor_payment(game, processor), Some(5), "{owner:?}");
                assert_eq!(life(game, owner), 15);
                let minion = make_minion(game, owner, processor);
                assert_eq!(power_toughness(game, minion), (5, 5));
            });
        }
    }

    /// The Processor that then goes to its owner's hand and is cast again is
    /// new: it asks again, and its Minions have the new size. The Minion made
    /// before keeps its own.
    #[test]
    fn phyrexian_processor_cast_again_after_phasing_asks_again() {
        for owner in SEATS {
            let mut state = main_of(owner);
            let processor = put(&mut state, owner, "Phyrexian Processor", Zone::Hand);
            cast_processor(&mut state, owner, processor, 5);
            phased_out_in_each_turn(&state, owner, processor, |game| {
                phases_in(game, owner, processor);
                let old = make_minion(game, owner, processor);
                bounce(game, owner, processor);
                cast_processor(game, owner, processor, 2);
                assert_eq!(life(game, owner), 13, "{owner:?}");
                let new = make_minion(game, owner, processor);
                assert_eq!(power_toughness(game, new), (2, 2));
                assert_eq!(power_toughness(game, old), (5, 5));
                // The old payment goes with the next turn.
                to_main_of(game, owner.opponent());
                assert_eq!(read_state(game).unwrap().payments.len(), 1);
            });
        }
    }

    /// A Minion token's size is recorded for it alone. Without it the token
    /// is a 0/0 and dies.
    #[test]
    fn a_phyrexian_minion_keeps_its_size_through_phasing() {
        for owner in SEATS {
            let mut state = main_of(owner);
            let processor = put(&mut state, owner, "Phyrexian Processor", Zone::Hand);
            cast_processor(&mut state, owner, processor, 5);
            let minion = make_minion(&mut state, owner, processor);
            phased_out_in_each_turn(&state, owner, minion, |game| {
                phases_in(game, owner, minion);
                assert_eq!(power_toughness(game, minion), (5, 5), "{owner:?}");
            });
        }
    }

    // ---- Contagion ----

    /// `owner`'s Phyrexian Dreadnought with two -2/-1 counters, in the main
    /// phase of the opponent who cast Contagion.
    fn dreadnought_with_counters(owner: PlayerId) -> (GameState, ObjectId) {
        let other = owner.opponent();
        let mut state = main_of(other);
        let dreadnought = put(
            &mut state,
            owner,
            "Phyrexian Dreadnought",
            Zone::Battlefield,
        );
        let contagion = put(&mut state, other, "Contagion", Zone::Hand);
        pool(&mut state, other, &[ManaColor::B, ManaColor::B], 3);
        let target = Target::Object(dreadnought);
        cast(&mut state, contagion, &[target, target]);
        settled(&mut state);
        assert_eq!(minus_two_minus_one_counters(&state, dreadnought), 2);
        assert_eq!(power_toughness(&state, dreadnought), (8, 10));
        (state, dreadnought)
    }

    /// Position 3. The counters stay on the Dreadnought.
    #[test]
    fn contagions_counters_stay_through_phasing() {
        for owner in SEATS {
            let (state, dreadnought) = dreadnought_with_counters(owner);
            phased_out_in_each_turn(&state, owner, dreadnought, |game| {
                assert_eq!(minus_two_minus_one_counters(game, dreadnought), 0);
                phases_in(game, owner, dreadnought);
                // Without the fix it is a 12/12 again.
                assert_eq!(
                    minus_two_minus_one_counters(game, dreadnought),
                    2,
                    "{owner:?}"
                );
                assert_eq!(power_toughness(game, dreadnought), (8, 10));
            });
        }
    }

    /// The issue's example: its owner phases the Dreadnought out to save it
    /// from a removal spell, which then has no legal target.
    #[test]
    fn contagions_counters_stay_when_phasing_out_dodges_a_removal_spell() {
        for owner in SEATS {
            let other = owner.opponent();
            let (start, dreadnought) = dreadnought_with_counters(owner);
            for turn in SEATS {
                let mut state = start.clone();
                if state.active_player != turn {
                    to_main_of(&mut state, turn);
                }
                let swords = put(&mut state, other, "Swords to Plowshares", Zone::Hand);
                priority_of(&mut state, other);
                pool(&mut state, other, &[ManaColor::W], 0);
                cast(&mut state, swords, &[Target::Object(dreadnought)]);
                phase_out_with_charm(&mut state, owner, dreadnought);
                pass_until(&mut state, |state| phased_out(state, dreadnought));
                assert_eq!(zone(&state, swords), Zone::Stack);
                live_and_reloaded(state, |game| {
                    settled(game);
                    assert_eq!(zone(game, swords), Zone::Graveyard);
                    assert_eq!(life(game, owner), 20, "nothing was exiled");
                    if turn == owner {
                        to_main_of(game, other);
                    }
                    phases_in(game, owner, dreadnought);
                    assert_eq!(minus_two_minus_one_counters(game, dreadnought), 2);
                    assert_eq!(power_toughness(game, dreadnought), (8, 10));
                });
            }
        }
    }

    /// A Dreadnought that then goes to its owner's hand and is cast again has
    /// no counters.
    #[test]
    fn contagions_counters_are_gone_once_the_creature_really_leaves() {
        for owner in SEATS {
            let (state, dreadnought) = dreadnought_with_counters(owner);
            phased_out_in_each_turn(&state, owner, dreadnought, |game| {
                phases_in(game, owner, dreadnought);
                bounce(game, owner, dreadnought);
                pool(game, owner, &[], 1);
                cast(game, dreadnought, &[]);
                // Its own trigger has yet to resolve here.
                pass_until(game, |state| zone(state, dreadnought) == Zone::Battlefield);
                assert_eq!(minus_two_minus_one_counters(game, dreadnought), 0);
                assert_eq!(power_toughness(game, dreadnought), (12, 12), "{owner:?}");
            });
        }
    }

    // ---- The same check on other cards ----

    /// Lurking Skirge's change has no duration, so it goes on (702.26f).
    #[test]
    fn a_lurking_skirge_that_became_a_creature_stays_one_through_phasing() {
        for owner in SEATS {
            let mut state = main_of(owner);
            let skirge = put(&mut state, owner, "Lurking Skirge", Zone::Battlefield);
            let elves = put(
                &mut state,
                owner.opponent(),
                "Llanowar Elves",
                Zone::Battlefield,
            );
            let bolt = put(&mut state, owner, "Lightning Bolt", Zone::Hand);
            pool(&mut state, owner, &[ManaColor::R], 0);
            cast(&mut state, bolt, &[Target::Object(elves)]);
            settled(&mut state);
            assert_eq!(power_toughness(&state, skirge), (3, 2));
            phased_out_in_each_turn(&state, owner, skirge, |game| {
                phases_in(game, owner, skirge);
                assert!(has_type(game, skirge, CardType::Creature), "{owner:?}");
                assert!(!has_type(game, skirge, CardType::Enchantment));
                assert_eq!(power_toughness(game, skirge), (3, 2));
            });
        }
    }

    /// One card for each of the two modules that keep echo, and the lands that
    /// pay for it.
    const ECHO: [(&str, &[ManaColor], u8, &str); 2] = [
        (
            "Multani's Acolyte",
            &[ManaColor::G, ManaColor::G],
            0,
            "Forest",
        ),
        ("Avalanche Riders", &[ManaColor::R], 3, "Mountain"),
    ];

    /// `owner` casts a creature with echo that they will be able to pay for.
    /// Avalanche Riders destroys a Swamp.
    fn cast_with_echo(
        owner: PlayerId,
        (name, colored, colorless, land): (&str, &[ManaColor], u8, &str),
    ) -> (GameState, ObjectId) {
        let mut state = main_of(owner);
        let swamp = put(&mut state, owner.opponent(), "Swamp", Zone::Battlefield);
        for _ in 0..colored.len() + usize::from(colorless) {
            put(&mut state, owner, land, Zone::Battlefield);
        }
        let creature = put(&mut state, owner, name, Zone::Hand);
        pool(&mut state, owner, colored, colorless);
        cast(&mut state, creature, &[]);
        while let Some(decision) = settle(&mut state) {
            assert!(matches!(decision, Decision::ChooseTargets { .. }));
            choose_target(&mut state, Target::Object(swamp));
        }
        assert_eq!(zone(&state, creature), Zone::Battlefield);
        (state, creature)
    }

    /// The creature came under its controller's control since their last upkeep
    /// (702.30a), phased out or not: echo is owed at the next one, and once.
    #[test]
    fn echo_is_still_owed_once_after_phasing_in() {
        for card in ECHO {
            for owner in SEATS {
                let (state, creature) = cast_with_echo(owner, card);
                phased_out_in_each_turn(&state, owner, creature, |game| {
                    let mut asked = 0;
                    play_to_main(game, owner, |state, decision| match decision {
                        Decision::ChooseEffectOption { player, .. } => {
                            assert_eq!(*player, owner);
                            assert_eq!(state.step, Step::Upkeep);
                            asked += 1;
                            Some(PAY)
                        }
                        _ => None,
                    });
                    // Without the fix nobody asks for it.
                    assert_eq!(asked, 1, "{} {owner:?}", card.0);
                    assert_eq!(zone(game, creature), Zone::Battlefield);
                    to_main_of(game, owner.opponent());
                    phases_in(game, owner, creature);
                });
            }
        }
    }

    /// Stasis skips the untap step the creature would phase in during, so it
    /// is phased out for its controller's upkeep (702.26m). It came under their
    /// control before that upkeep, so when it is back they owe nothing
    /// (702.30a). This holds without the fix, and has to go on holding.
    #[test]
    fn echo_is_not_owed_after_an_upkeep_the_creature_was_phased_out_for() {
        for card in ECHO {
            for owner in SEATS {
                let other = owner.opponent();
                let (mut state, creature) = cast_with_echo(owner, card);
                let stasis = put(&mut state, other, "Stasis", Zone::Battlefield);
                // This pays for Stasis the first time.
                put(&mut state, other, "Island", Zone::Battlefield);
                phase_out(&mut state, other, creature);
                live_and_reloaded(state, |game| {
                    play_to_main(game, other, |_, decision| match decision {
                        Decision::ChooseEffectOption { player, source, .. } => {
                            assert_eq!((*player, *source), (other, stasis));
                            Some(PAY)
                        }
                        _ => None,
                    });
                    to_main_of(game, owner);
                    assert!(phased_out(game, creature), "the untap step was skipped");
                    // They decline, or can't pay.
                    play_to_main(game, other, |_, decision| match decision {
                        Decision::ChooseEffectOption { player, source, .. } => {
                            assert_eq!((*player, *source), (other, stasis));
                            Some(Action::ChooseEffectOption(1))
                        }
                        _ => None,
                    });
                    assert_ne!(zone(game, stasis), Zone::Battlefield);
                    phases_in(game, owner, creature);
                });
            }
        }
    }

    /// Under Dress Down the creature has no echo as its controller's upkeep
    /// begins, so nothing triggers. That upkeep was the one it was owed in:
    /// nobody is asked later either. The same goes for a creature that never
    /// phased out.
    #[test]
    fn echo_does_not_trigger_while_dress_down_removes_it() {
        for card in ECHO {
            for owner in SEATS {
                for phased in [true, false] {
                    let other = owner.opponent();
                    let (mut state, creature) = cast_with_echo(owner, card);
                    if phased {
                        phase_out(&mut state, other, creature);
                    }
                    // Dress Down is sacrificed at the beginning of an end step.
                    // Cast after that beginning, it stays for the next turn.
                    pass_until(&mut state, |state| {
                        state.active_player == other
                            && state.priority_player == other
                            && state.step == Step::End
                    });
                    let dress = put(&mut state, other, "Dress Down", Zone::Hand);
                    pool(&mut state, other, &[ManaColor::U], 1);
                    cast(&mut state, dress, &[]);
                    pass_until(&mut state, |state| zone(state, dress) == Zone::Battlefield);
                    assert_eq!(state.step, Step::End);
                    assert_eq!(phased_out(&state, creature), phased);
                    live_and_reloaded(state, |game| {
                        // Nobody may be asked for anything on the way.
                        phases_in(game, owner, creature);
                        assert_eq!(zone(game, dress), Zone::Battlefield, "{}", card.0);
                        to_main_of(game, other);
                        assert_eq!(zone(game, dress), Zone::Graveyard);
                        phases_in(game, owner, creature);
                    });
                }
            }
        }
    }

    /// `player` casts Dress Down in their main phase and phases it out at once,
    /// so it isn't there to be sacrificed at the beginning of the end step.
    fn dress_down_phased_out(state: &mut GameState, player: PlayerId) -> ObjectId {
        let dress = put(state, player, "Dress Down", Zone::Hand);
        pool(state, player, &[ManaColor::U], 1);
        cast(state, dress, &[]);
        settled(state);
        assert_eq!(zone(state, dress), Zone::Battlefield);
        phase_out(state, player, dress);
        dress
    }

    /// While Dress Down is phased out, creatures have their abilities. When it
    /// phases in, it takes them away again, until it is sacrificed (#1639).
    #[test]
    fn dress_down_works_again_after_phasing_in() {
        for owner in SEATS {
            let other = owner.opponent();
            let mut state = main_of(owner);
            let strixes =
                SEATS.map(|seat| put(&mut state, seat, "Baleful Strix", Zone::Battlefield));
            let fly = |state: &GameState| {
                strixes.map(|strix| engine::has_effective_keyword(state, strix, Keywords::FLYING))
            };
            assert_eq!(fly(&state), [true; 2]);
            let dress = dress_down_phased_out(&mut state, owner);
            live_and_reloaded(state, |game| {
                assert_eq!(fly(game), [true; 2], "{owner:?}");
                to_main_of(game, other);
                assert!(phased_out(game, dress));
                assert_eq!(fly(game), [true; 2], "{owner:?}");
                phases_in(game, owner, dress);
                // Without the fix they still fly.
                assert_eq!(fly(game), [false; 2], "{owner:?}");
                to_main_of(game, other);
                assert_eq!(zone(game, dress), Zone::Graveyard);
                assert_eq!(fly(game), [true; 2], "{owner:?}");
            });
        }
    }

    /// The creature and Dress Down phase out one after the other and phase in
    /// together. The creature has no echo in that upkeep, so nobody is asked,
    /// and it was the only upkeep in which echo could be owed (#1639).
    #[test]
    fn echo_does_not_trigger_when_dress_down_phases_in_with_the_creature() {
        for card in ECHO {
            for owner in SEATS {
                let other = owner.opponent();
                let (mut state, creature) = cast_with_echo(owner, card);
                phase_out(&mut state, owner, creature);
                let dress = dress_down_phased_out(&mut state, owner);
                live_and_reloaded(state, |game| {
                    to_main_of(game, other);
                    assert!(phased_out(game, creature) && phased_out(game, dress));
                    // Without the fix they are asked to pay.
                    phases_in(game, owner, creature);
                    assert_eq!(zone(game, dress), Zone::Battlefield, "{}", card.0);
                    to_main_of(game, other);
                    assert_eq!(zone(game, dress), Zone::Graveyard);
                    phases_in(game, owner, creature);
                });
            }
        }
    }

    /// Dress Down takes Blastoderm's shroud away, so it can be phased out.
    #[test]
    fn fade_counters_stay_through_phasing() {
        for owner in SEATS {
            let other = owner.opponent();
            let mut state = main_of(owner);
            let blastoderm = put(&mut state, owner, "Blastoderm", Zone::Hand);
            pool(&mut state, owner, &[ManaColor::G, ManaColor::G], 2);
            cast(&mut state, blastoderm, &[]);
            settled(&mut state);
            assert_eq!(p2b::statics::fade_counters(&state, blastoderm), 3);
            let dress = put(&mut state, owner, "Dress Down", Zone::Hand);
            pool(&mut state, owner, &[ManaColor::U], 1);
            cast(&mut state, dress, &[]);
            settled(&mut state);
            phase_out(&mut state, other, blastoderm);
            live_and_reloaded(state, |game| {
                to_main_of(game, other);
                assert!(phased_out(game, blastoderm));
                assert_ne!(zone(game, dress), Zone::Battlefield);
                // Without the fix it has no counter to remove, and is
                // sacrificed in this upkeep.
                phases_in(game, owner, blastoderm);
                assert_eq!(
                    p2b::statics::fade_counters(game, blastoderm),
                    2,
                    "{owner:?}"
                );
            });
        }
    }

    /// Dystopia's second upkeep adds a second age counter and asks for 2 life.
    #[test]
    fn age_counters_stay_through_phasing() {
        for owner in SEATS {
            let pay = |_: &GameState, decision: &Decision| match decision {
                Decision::ChooseEffectOption { player, .. } => {
                    assert_eq!(*player, owner);
                    Some(PAY)
                }
                _ => None,
            };
            let mut state = main_of(owner);
            let dystopia = put(&mut state, owner, "Dystopia", Zone::Battlefield);
            to_main_of(&mut state, owner.opponent());
            play_to_main(&mut state, owner, pay);
            assert_eq!(life(&state, owner), 19);
            phased_out_in_each_turn(&state, owner, dystopia, |game| {
                play_to_main(game, owner, pay);
                assert_eq!(zone(game, dystopia), Zone::Battlefield);
                // Without the fix this costs 1 life again.
                assert_eq!(life(game, owner), 17, "{owner:?}");
            });
        }
    }

    /// The creature types Engineered Plague and Shared Triumph chose as they
    /// entered. Without the fix the choice is asked for again.
    #[test]
    fn a_chosen_creature_type_stays_through_phasing() {
        for owner in SEATS {
            for (name, color, colorless, size) in [
                ("Engineered Plague", ManaColor::B, 2, (4, 4)),
                ("Shared Triumph", ManaColor::W, 1, (6, 6)),
            ] {
                let mut state = main_of(owner);
                let angler = put(&mut state, owner, "Gurmag Angler", Zone::Battlefield);
                let enchantment = put(&mut state, owner, name, Zone::Hand);
                let options = if name == "Shared Triumph" {
                    p2d::statics::triumph_type_options(&state, owner)
                } else {
                    p3b::statics::plague_type_options().to_vec()
                };
                let zombie = options
                    .iter()
                    .position(|subtype| subtype.same_subtype_as(Subtype::Zombie))
                    .expect("a Zombie option");
                pool(&mut state, owner, &[color], colorless);
                cast(&mut state, enchantment, &[]);
                assert!(matches!(
                    settle(&mut state),
                    Some(Decision::ChooseEffectOption { player, source, .. })
                        if (player, source) == (owner, enchantment)
                ));
                act(
                    &mut state,
                    Action::ChooseEffectOption(u16::try_from(zombie).unwrap()),
                );
                settled(&mut state);
                assert_eq!(power_toughness(&state, angler), size, "{name}");
                phased_out_in_each_turn(&state, owner, enchantment, |game| {
                    assert_eq!(power_toughness(game, angler), (5, 5), "{name}");
                    phases_in(game, owner, enchantment);
                    assert_eq!(power_toughness(game, angler), size, "{name} {owner:?}");
                });
            }
        }
    }

    /// A depletion land still has its counters, and still taps for mana.
    #[test]
    fn depletion_counters_stay_through_phasing() {
        for owner in SEATS {
            let mut state = main_of(owner);
            let land = put(&mut state, owner, "Hickory Woodlot", Zone::Hand);
            next(&mut state);
            act(&mut state, Action::PlayLand(land));
            settled(&mut state);
            assert_eq!(e8b::depletion_counters(&state, land), 2);
            phased_out_in_each_turn(&state, owner, land, |game| {
                phases_in(game, owner, land);
                // Without the fix it has none and can't be tapped.
                assert_eq!(e8b::depletion_counters(game, land), 2, "{owner:?}");
                act(game, Action::ActivateManaAbility(land));
                assert_eq!(e8b::depletion_counters(game, land), 1);
                assert_eq!(zone(game, land), Zone::Battlefield);
            });
        }
    }

    // ---- The Ring ----

    /// `player` casts Samwise the Stouthearted, who has flash, and the Ring
    /// tempts them. They choose `bearer`. Returns what they could choose. The
    /// new Samwise stays if the legend rule asks.
    fn tempted(state: &mut GameState, player: PlayerId, bearer: ObjectId) -> Vec<Target> {
        let samwise = put(state, player, "Samwise the Stouthearted", Zone::Hand);
        priority_of(state, player);
        pool(state, player, &[ManaColor::W], 1);
        cast(state, samwise, &[]);
        let mut offered = Vec::new();
        while let Some(decision) = settle(state) {
            let action = match decision {
                Decision::ChooseLegendPermanent { .. } => Action::ChooseLegendPermanent(samwise),
                Decision::ChooseTargets {
                    can_finish: true, ..
                } => Action::FinishEffectSelection,
                Decision::ChooseEffectTargets {
                    player: chooser,
                    legal_targets,
                    ..
                } => {
                    assert_eq!(chooser, player);
                    offered = legal_targets;
                    Action::ChooseEffectTarget(Target::Object(bearer))
                }
                other => panic!("unexpected choice: {other:?}"),
            };
            act(state, action);
        }
        assert!(offered.contains(&Target::Object(bearer)), "{offered:?}");
        assert_bearer(state, player, Some(bearer));
        offered
    }

    /// `player`'s Ring-bearer is `bearer`, which is legendary for it.
    fn assert_bearer(state: &GameState, player: PlayerId, bearer: Option<ObjectId>) {
        assert_eq!(e8b::ring_bearer(state, player), bearer, "{player:?}");
        if let Some(bearer) = bearer {
            assert!(is_legendary(state, bearer));
        }
    }

    fn is_legendary(state: &GameState, object: ObjectId) -> bool {
        engine::effective_supertypes(state, object).contains(&Supertype::Legendary)
    }

    /// `player` gains control of the creature `target` for good, with Dominate.
    fn steal(state: &mut GameState, player: PlayerId, target: ObjectId) {
        let dominate = put(state, player, "Dominate", Zone::Hand);
        let mana_value = u8::try_from(engine::object_mana_value(state, target)).unwrap();
        priority_of(state, player);
        pool(state, player, &[ManaColor::U, ManaColor::U], 1 + mana_value);
        cast(state, dominate, &[Target::Object(target)]);
        // The smallest X, if other mana could pay for more.
        while let Some(decision) = settle(state) {
            assert!(matches!(decision, Decision::ChooseEffectOption { .. }));
            act(state, Action::ChooseEffectOption(0));
        }
        assert_eq!(state.objects.get(target).controller, player);
    }

    /// Goes on to `player`'s next main phase. In that upkeep they are asked
    /// once for the echo of `creature`, and choose `option`.
    fn asked_for_echo_once(
        state: &mut GameState,
        player: PlayerId,
        creature: ObjectId,
        option: u16,
    ) {
        let mut asked = 0;
        play_to_main(state, player, |state, decision| match decision {
            Decision::ChooseEffectOption {
                player: asks,
                source,
                ..
            } => {
                assert_eq!((*asks, *source), (player, creature));
                assert_eq!((state.active_player, state.step), (player, Step::Upkeep));
                asked += 1;
                Some(Action::ChooseEffectOption(option))
            }
            _ => None,
        });
        assert_eq!(asked, 1, "{player:?}");
    }

    /// Echo is owed again by a player who gains control of the creature (#1607),
    /// also by its first controller who paid before and takes it back
    /// (702.30a). A creature taken before its first echo asks once, not twice.
    #[test]
    fn echo_is_owed_again_after_a_change_of_control() {
        let hermit: (&str, &[ManaColor], u8, &str) = (
            "Deranged Hermit",
            &[ManaColor::G, ManaColor::G],
            3,
            "Forest",
        );
        for card in [ECHO[0], ECHO[1], hermit] {
            for owner in SEATS {
                let other = owner.opponent();
                let (mut state, creature) = cast_with_echo(owner, card);
                for _ in 0..card.1.len() + usize::from(card.2) {
                    put(&mut state, other, card.3, Zone::Battlefield);
                }
                let mut unpaid = state.clone();
                steal(&mut unpaid, other, creature);
                live_and_reloaded(unpaid, |game| {
                    asked_for_echo_once(game, other, creature, 0);
                    to_main_of(game, owner);
                    to_main_of(game, other);
                });

                to_main_of(&mut state, other);
                asked_for_echo_once(&mut state, owner, creature, 0);
                steal(&mut state, other, creature);
                live_and_reloaded(state.clone(), |game| {
                    // Without the fix only Avalanche Riders asks.
                    asked_for_echo_once(game, other, creature, 0);
                    assert_eq!(zone(game, creature), Zone::Battlefield);
                    to_main_of(game, owner);
                    to_main_of(game, other);
                });
                live_and_reloaded(state.clone(), |game| {
                    asked_for_echo_once(game, other, creature, 1);
                    assert_eq!(zone(game, creature), Zone::Graveyard, "{}", card.0);
                });
                steal(&mut state, owner, creature);
                live_and_reloaded(state, |game| {
                    to_main_of(game, other);
                    asked_for_echo_once(game, owner, creature, 1);
                    assert_eq!(zone(game, creature), Zone::Graveyard, "{}", card.0);
                });
            }
        }
    }

    /// `owner` casts Dress Down and then a creature with echo, which enters
    /// without its abilities. With `phased` Dress Down had phased out and in
    /// before that. Returns the creature and Dress Down.
    fn echo_enters_under_dress_down(
        owner: PlayerId,
        (name, colored, colorless, land): (&str, &[ManaColor], u8, &str),
        phased: bool,
    ) -> (GameState, ObjectId, ObjectId) {
        let mut state = main_of(owner);
        // Creatures entering cause no triggers, with or without Dress Down.
        put(&mut state, owner, "Torpor Orb", Zone::Battlefield);
        let dress = if phased {
            let dress = dress_down_phased_out(&mut state, owner);
            to_main_of(&mut state, owner.opponent());
            phases_in(&mut state, owner, dress);
            dress
        } else {
            let dress = put(&mut state, owner, "Dress Down", Zone::Hand);
            pool(&mut state, owner, &[ManaColor::U], 1);
            cast(&mut state, dress, &[]);
            settled(&mut state);
            dress
        };
        for _ in 0..colored.len() + usize::from(colorless) {
            put(&mut state, owner, land, Zone::Battlefield);
        }
        let creature = put(&mut state, owner, name, Zone::Hand);
        pool(&mut state, owner, colored, colorless);
        cast(&mut state, creature, &[]);
        settled(&mut state);
        for permanent in [dress, creature] {
            assert_eq!(zone(&state, permanent), Zone::Battlefield);
        }
        (state, creature, dress)
    }

    /// Every creature of the first module that keeps echo, and one of the other.
    const ALL_ECHO: [(&str, &[ManaColor], u8, &str); 4] = [
        ECHO[0],
        ECHO[1],
        (
            "Deranged Hermit",
            &[ManaColor::G, ManaColor::G],
            3,
            "Forest",
        ),
        ("Yavimaya Granger", &[ManaColor::G], 2, "Forest"),
    ];

    /// Dress Down is gone before the creature's controller's next upkeep. The
    /// creature has echo then, and came under their control since their last
    /// upkeep, so echo is owed once (702.30a).
    #[test]
    fn echo_is_owed_by_a_creature_that_entered_under_dress_down() {
        for card in ALL_ECHO {
            for owner in SEATS {
                for phased in [false, true] {
                    let other = owner.opponent();
                    let (state, creature, dress) =
                        echo_enters_under_dress_down(owner, card, phased);
                    for (option, expected) in [(0, Zone::Battlefield), (1, Zone::Graveyard)] {
                        live_and_reloaded(state.clone(), |game| {
                            to_main_of(game, other);
                            assert_eq!(zone(game, dress), Zone::Graveyard);
                            // Without the fix only Avalanche Riders asks.
                            asked_for_echo_once(game, owner, creature, option);
                            assert_eq!(zone(game, creature), expected, "{} {phased}", card.0);
                            to_main_of(game, other);
                            to_main_of(game, owner);
                        });
                    }
                }
            }
        }
    }

    /// The same creature, but Dress Down phases out again and is back for that
    /// upkeep. The creature has no echo then, and by the next upkeep it no
    /// longer came under their control since the last one: nobody is asked.
    #[test]
    fn echo_is_not_owed_while_dress_down_lasts_through_the_upkeep() {
        for card in ALL_ECHO {
            for owner in SEATS {
                for phased in [false, true] {
                    let other = owner.opponent();
                    let (mut state, creature, dress) =
                        echo_enters_under_dress_down(owner, card, phased);
                    phase_out(&mut state, owner, dress);
                    live_and_reloaded(state, |game| {
                        to_main_of(game, other);
                        phases_in(game, owner, dress);
                        to_main_of(game, other);
                        assert_eq!(zone(game, dress), Zone::Graveyard);
                        to_main_of(game, owner);
                        assert_eq!(zone(game, creature), Zone::Battlefield, "{}", card.0);
                    });
                }
            }
        }
    }

    /// Unlike echo, fading is settled as the permanent enters: Blastoderm
    /// enters without fade counters under Dress Down (614.12), so its first
    /// upkeep with fading takes it away.
    #[test]
    fn blastoderm_enters_without_fade_counters_under_dress_down() {
        for owner in SEATS {
            let blastoderm: (&str, &[ManaColor], u8, &str) =
                ("Blastoderm", &[ManaColor::G, ManaColor::G], 2, "Forest");
            let (state, creature, _) = echo_enters_under_dress_down(owner, blastoderm, false);
            assert_eq!(p2b::statics::fade_counters(&state, creature), 0);
            live_and_reloaded(state, |game| {
                to_main_of(game, owner.opponent());
                assert_eq!(zone(game, creature), Zone::Battlefield);
                to_main_of(game, owner);
                assert_eq!(zone(game, creature), Zone::Graveyard, "{owner:?}");
            });
        }
    }

    /// `owner`'s main phase, with Llanowar Elves as their Ring-bearer.
    fn elves_bear_the_ring(owner: PlayerId) -> (GameState, ObjectId) {
        let mut state = main_of(owner);
        let elves = put(&mut state, owner, "Llanowar Elves", Zone::Battlefield);
        tempted(&mut state, owner, elves);
        (state, elves)
    }

    /// A Ring-bearer stays one until its player chooses another creature or
    /// another player gains control of it (701.54a). Phasing out does neither
    /// (702.26d).
    #[test]
    fn a_ring_bearer_is_still_one_after_phasing_in() {
        for owner in SEATS {
            let (state, elves) = elves_bear_the_ring(owner);
            phased_out_in_each_turn(&state, owner, elves, |game| {
                assert_bearer(game, owner, None);
                phases_in(game, owner, elves);
                assert_bearer(game, owner, Some(elves));
            });
        }
    }

    /// While the Ring-bearer is phased out it can't be chosen, and the creature
    /// that is chosen takes its place for good.
    #[test]
    fn a_ring_bearer_chosen_while_the_old_one_is_phased_out_replaces_it() {
        for owner in SEATS {
            let (mut state, elves) = elves_bear_the_ring(owner);
            let mongrel = put(&mut state, owner, "Wild Mongrel", Zone::Battlefield);
            phased_out_in_each_turn(&state, owner, elves, |game| {
                let offered = tempted(game, owner, mongrel);
                assert!(!offered.contains(&Target::Object(elves)), "{offered:?}");
                phases_in(game, owner, elves);
                assert_bearer(game, owner, Some(mongrel));
                assert!(!is_legendary(game, elves));
            });
        }
    }

    /// Once another player has gained control of it, it is no Ring-bearer, also
    /// after its first controller has it back.
    #[test]
    fn a_ring_bearer_that_changes_controller_after_phasing_in_stops_being_one() {
        for owner in SEATS {
            let other = owner.opponent();
            let (state, elves) = elves_bear_the_ring(owner);
            phased_out_in_each_turn(&state, owner, elves, |game| {
                phases_in(game, owner, elves);
                assert_bearer(game, owner, Some(elves));
                for thief in [other, owner] {
                    steal(game, thief, elves);
                    for player in SEATS {
                        assert_bearer(game, player, None);
                    }
                    assert!(!is_legendary(game, elves));
                }
            });
        }
    }

    /// `player` puts Legacy's Allure, with one treasure counter, on the
    /// battlefield and sacrifices it to gain control of `target`.
    fn activate_allure(state: &mut GameState, player: PlayerId, target: ObjectId) {
        let allure = put(state, player, "Legacy's Allure", Zone::Battlefield);
        let link = ObjectLinkV4 {
            object: allure,
            zone_change_count: 0,
        };
        state
            .eternal_v1
            .get_or_insert_with(Default::default)
            .p1b
            .treasure_counters
            .push((link, 1));
        priority_of(state, player);
        act(state, Action::ActivateAbility(allure, 0));
        choose_target(state, Target::Object(target));
    }

    /// Both players use Legacy's Allure on the Ring-bearer, one in response to
    /// the other. Nothing but its controller changes in between, twice, and it
    /// is back with its first controller. It is no Ring-bearer any more, phased
    /// out before or not.
    #[test]
    fn a_ring_bearer_stolen_and_taken_back_at_once_stops_being_one() {
        for owner in SEATS {
            let other = owner.opponent();
            let (state, elves) = elves_bear_the_ring(owner);
            let there_and_back = |game: &mut GameState| {
                activate_allure(game, owner, elves);
                activate_allure(game, other, elves);
                pass_until(game, |state| state.stack.len() == 1);
                assert_eq!(game.objects.get(elves).controller, other);
                for player in SEATS {
                    assert_bearer(game, player, None);
                }
                settled(game);
                assert_eq!(game.objects.get(elves).controller, owner);
                for player in SEATS {
                    // Without the fix the first controller's is back.
                    assert_bearer(game, player, None);
                }
                assert!(!is_legendary(game, elves));
            };
            live_and_reloaded(state.clone(), there_and_back);
            phased_out_in_each_turn(&state, owner, elves, |game| {
                phases_in(game, owner, elves);
                assert_bearer(game, owner, Some(elves));
                there_and_back(game);
            });
        }
    }
}
