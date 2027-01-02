//! Vintage sideboard wave S1f: native rules tests for Mycosynth Lattice,
//! which completes Raker Shops and Sphere Shops, and Overencumbered, which
//! completes Lurrus Breach, with the Junk token it creates.
#![cfg(feature = "eternal-fixtures")]

use mtg_kernel::card_def::{
    card_id_by_name, mana_color_mask, CardCapability, CardDef, CardType, Subtype, CARD_DEFS,
};
use mtg_kernel::engine::{self, Action, Decision};
use mtg_kernel::eternal_sideboard_s1f_v1::read_state;
use mtg_kernel::event::{self, CommittedEvent, ProposedEvent};
use mtg_kernel::ids::{ObjectId, PlayerId};
use mtg_kernel::mana::ManaColor;
use mtg_kernel::state::{FaceDownV1, GameObject, GameState, ObjectStateV4, Step, Target, Zone};

#[path = "eternal_sideboard_s1f_v1/face_down.rs"]
mod face_down;
#[path = "eternal_sideboard_s1f_v1/painter_entry.rs"]
mod painter_entry;
#[path = "eternal_sideboard_s1f_v1/painter_order.rs"]
mod painter_order;

const P0: PlayerId = PlayerId::P0;
const P1: PlayerId = PlayerId::P1;

const LATTICE: &str = "Mycosynth Lattice";
const OVERENCUMBERED: &str = "Overencumbered";
const JUNK: &str = "Junk Token";
const TOKENS: [&str; 3] = ["Clue Token", "Food Token", JUNK];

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
        0x5331_4600_0001,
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

/// A permanent that entered from `player`'s hand, so it has a timestamp
/// and what entering gives it (a planeswalker's loyalty).
fn entered(state: &mut GameState, player: PlayerId, name: &str) -> ObjectId {
    let object = put(state, player, name, Zone::Hand);
    event::propose_and_commit(state, ProposedEvent::zone_change(object, Zone::Battlefield));
    settled(state);
    assert_eq!(zone(state, object), Zone::Battlefield);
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

fn has_type(state: &GameState, object: ObjectId, card_type: CardType) -> bool {
    engine::object_has_type(state, object, card_type)
}

fn color(state: &GameState, object: ObjectId) -> u8 {
    engine::object_color_mask(state, object)
}

/// The permanents named `name` that `player` controls.
fn named(state: &GameState, player: PlayerId, name: &str) -> Vec<ObjectId> {
    let card_def = id(name);
    state.players[player.index()]
        .battlefield
        .iter()
        .copied()
        .filter(|&object| state.objects.get(object).card_def == card_def)
        .collect()
}

/// The players the recorded Overencumbered Auras enchant.
fn enchanted(state: &GameState) -> Vec<PlayerId> {
    read_state(state).map_or_else(Vec::new, |s1f| {
        s1f.enchanted.iter().map(|&(_, player)| player).collect()
    })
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

/// Settles, answering every choice with `answer`.
fn settle_with(state: &mut GameState, mut answer: impl FnMut(&GameState, Decision) -> Action) {
    while let Some(decision) = settle(state) {
        let action = answer(state, decision);
        act(state, action);
    }
}

/// Settles, answering every option choice with `option`.
fn settle_picking(state: &mut GameState, option: u16) {
    settle_with(state, |_, decision| match decision {
        Decision::ChooseEffectOption { .. } => Action::ChooseEffectOption(option),
        other => first_answer(other),
    });
}

/// The first legal answer to a choice.
fn first_answer(decision: Decision) -> Action {
    match decision {
        Decision::ChooseTargets {
            can_finish: true,
            ref legal_targets,
            ..
        } if legal_targets.is_empty() => Action::FinishEffectSelection,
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
        Decision::Discard { count, choices, .. } => {
            Action::Discard(choices.into_iter().take(count as usize).collect())
        }
        other => panic!("unexpected choice: {other:?}"),
    }
}

/// The priority holder's castable spells, activatable abilities and land
/// drops.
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
            if let Decision::ChooseEffectTargets {
                can_finish: true, ..
            } = next(state)
            {
                act(state, Action::FinishEffectSelection);
            }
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

/// A serialized round trip of `state`.
fn restored(state: &GameState) -> GameState {
    serde_json::from_slice(&serde_json::to_vec(state).unwrap()).unwrap()
}

/// Plays on until `stop` holds before a decision, answering it with
/// `answer` when that gives an action and otherwise passing priority, not
/// attacking or blocking, keeping triggers in order and taking first
/// answers.
fn run_until(
    state: &mut GameState,
    stop: impl Fn(&GameState) -> bool,
    mut answer: impl FnMut(&GameState, &Decision) -> Option<Action>,
) {
    for _ in 0..3000 {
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
            other => first_answer(other),
        };
        act(state, action);
    }
    panic!("condition never held");
}

fn pass_until(state: &mut GameState, stop: impl Fn(&GameState) -> bool) {
    run_until(state, stop, |_, _| None);
}

/// P1 becomes the active player in its first main phase, holding priority.
fn opponents_main_phase(state: &mut GameState) {
    state.active_player = P1;
    state.priority_player = P1;
    state.step = Step::Main1;
}

/// `player` gains control of the permanent `object`, as a control-changing
/// effect does.
fn give_control(state: &mut GameState, object: ObjectId, player: PlayerId) {
    let previous = state.objects.get(object).controller;
    state.players[previous.index()]
        .battlefield
        .retain(|&id| id != object);
    state.players[player.index()].battlefield.push(object);
    state.objects.get_mut(object).controller = player;
}

// ---- Characteristics -----------------------------------------------------------

#[test]
fn s1f_cards_are_full_with_their_printed_characteristics() {
    for name in [LATTICE, OVERENCUMBERED, JUNK] {
        assert_eq!(def(name).capability, CardCapability::Full, "{name}");
    }
    let lattice = def(LATTICE);
    assert!(!lattice.is_token);
    assert_eq!(lattice.types, &[CardType::Artifact][..]);
    assert_eq!((lattice.mana_value, lattice.colors), (6, &[][..]));
    let aura = def(OVERENCUMBERED);
    assert!(!aura.is_token);
    assert_eq!(aura.types, &[CardType::Enchantment][..]);
    assert_eq!(aura.subtypes, &[Subtype::Aura][..]);
    assert_eq!((aura.mana_value, aura.colors), (2, &[ManaColor::W][..]));
    let junk = def(JUNK);
    assert!(junk.is_token);
    assert_eq!(junk.types, &[CardType::Artifact][..]);
    assert_eq!(junk.subtypes, &[Subtype::Junk][..]);
    assert_eq!(junk.activated_abilities.len(), 1);
    assert!(junk.activated_abilities[0].sorcery_speed_only);
    assert!(!Subtype::Junk.is_creature_type());
}

// ---- Mycosynth Lattice: types ---------------------------------------------------

#[test]
fn mycosynth_lattice_makes_every_permanent_an_artifact_in_addition() {
    let mut state = islands();
    let island = put(&mut state, P1, "Island", Zone::Battlefield);
    let elves = put(&mut state, P0, "Llanowar Elves", Zone::Battlefield);
    let goblin = token(&mut state, P1, "Goblin Token");
    let face_down = put(&mut state, P0, "Llanowar Elves", Zone::Battlefield);
    state.objects.get_mut(face_down).v4.face_down_v1 = Some(FaceDownV1 {
        disguised: true,
        lookers: 0,
        hidden_by: None,
        hidden_by_source: None,
    });
    let spell = put(&mut state, P0, "Llanowar Elves", Zone::Hand);
    let card = put(&mut state, P1, "Island", Zone::Graveyard);
    let permanents = [island, elves, goblin, face_down];
    for object in permanents {
        assert!(!has_type(&state, object, CardType::Artifact));
    }

    let lattice = entered(&mut state, P0, LATTICE);
    for object in permanents.into_iter().chain([lattice]) {
        assert!(
            has_type(&state, object, CardType::Artifact),
            "{}",
            state.objects.get(object).name
        );
    }
    assert!(has_type(&state, island, CardType::Land), "in addition");
    assert!(has_type(&state, elves, CardType::Creature));
    assert!(has_type(&state, face_down, CardType::Creature));
    // Cards that aren't on the battlefield and spells aren't permanents (its
    // 2004-12-01 ruling).
    assert!(!has_type(&state, spell, CardType::Artifact));
    assert!(!has_type(&state, card, CardType::Artifact));
    pool(&mut state, P0, &[ManaColor::G], 0);
    cast(&mut state, spell, &[]);
    assert_eq!(zone(&state, spell), Zone::Stack);
    assert!(!has_type(&state, spell, CardType::Artifact));
    settled(&mut state);
    assert!(has_type(&state, spell, CardType::Artifact));

    // The types last only while the Lattice is on the battlefield.
    event::propose_and_commit(
        &mut state,
        ProposedEvent::zone_change(lattice, Zone::Graveyard),
    );
    for object in permanents {
        assert!(!has_type(&state, object, CardType::Artifact));
    }
}

#[test]
fn a_later_type_or_color_setting_effect_overwrites_mycosynth_lattice() {
    // Oko's +1 after the Lattice: P1's Island is an artifact, so Oko may
    // target it, and becomes a green Elk creature and nothing else (613.7).
    let mut state = islands();
    entered(&mut state, P0, LATTICE);
    let island = put(&mut state, P1, "Island", Zone::Battlefield);
    let oko = put(&mut state, P0, "Oko, Thief of Crowns", Zone::Hand);
    // Colorless mana pays {G}{U} as though it were any color.
    pool(&mut state, P0, &[], 3);
    cast(&mut state, oko, &[]);
    settled(&mut state);
    activate(&mut state, oko, 1, &[Target::Object(island)]);
    settled(&mut state);
    assert!(has_type(&state, island, CardType::Creature));
    assert!(!has_type(&state, island, CardType::Artifact));
    assert!(!has_type(&state, island, CardType::Land));
    assert_eq!(color(&state, island), mana_color_mask(ManaColor::G));
    assert_eq!(color(&state, oko), 0);

    // The Lattice after an Elk: an artifact Elk, and colorless.
    let mut state = islands();
    let elves = put(&mut state, P1, "Llanowar Elves", Zone::Battlefield);
    let oko = put(&mut state, P0, "Oko, Thief of Crowns", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::G, ManaColor::U], 1);
    cast(&mut state, oko, &[]);
    settled(&mut state);
    activate(&mut state, oko, 1, &[Target::Object(elves)]);
    settled(&mut state);
    assert!(!has_type(&state, elves, CardType::Artifact));
    assert_ne!(color(&state, elves), 0);
    entered(&mut state, P0, LATTICE);
    assert!(has_type(&state, elves, CardType::Artifact));
    assert!(has_type(&state, elves, CardType::Creature));
    assert_eq!(color(&state, elves), 0);

    // Witness Protection after the Lattice: "is a green and white Citizen
    // creature" sets its host's types and colors again.
    let mut state = islands();
    entered(&mut state, P0, LATTICE);
    let elves = put(&mut state, P1, "Llanowar Elves", Zone::Battlefield);
    let protection = put(&mut state, P0, "Witness Protection", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::R], 0);
    cast(&mut state, protection, &[Target::Object(elves)]);
    settled(&mut state);
    assert_eq!(zone(&state, protection), Zone::Battlefield);
    assert!(has_type(&state, protection, CardType::Artifact));
    assert!(has_type(&state, elves, CardType::Creature));
    assert!(!has_type(&state, elves, CardType::Artifact));
    assert_eq!(
        color(&state, elves),
        mana_color_mask(ManaColor::G) | mana_color_mask(ManaColor::W)
    );

    // Wild Mongrel's color, chosen after the Lattice.
    let mut state = islands();
    entered(&mut state, P0, LATTICE);
    let mongrel = put(&mut state, P0, "Wild Mongrel", Zone::Battlefield);
    let bolt = put(&mut state, P0, "Lightning Bolt", Zone::Graveyard);
    assert_eq!(color(&state, mongrel), 0);
    put(&mut state, P0, "Island", Zone::Hand);
    activate(&mut state, mongrel, 0, &[]);
    // White, blue, black, red, green: red.
    settle_picking(&mut state, 3);
    assert_eq!(color(&state, mongrel), mana_color_mask(ManaColor::R));
    assert_eq!(color(&state, bolt), 0);
}

#[test]
fn karn_and_null_rod_lock_every_permanent_under_mycosynth_lattice() {
    // Karn, the Great Creator: "Activated abilities of artifacts your
    // opponents control can't be activated." Under a Lattice that covers an
    // opponent's lands and planeswalkers too.
    let mut state = islands();
    entered(&mut state, P0, "Karn, the Great Creator");
    let own_island = put(&mut state, P0, "Island", Zone::Battlefield);
    let their_island = put(&mut state, P1, "Island", Zone::Battlefield);
    let oko = entered(&mut state, P1, "Oko, Thief of Crowns");
    opponents_main_phase(&mut state);
    assert!(activatable(&mut state, oko, 0), "not an artifact yet");
    entered(&mut state, P0, LATTICE);
    assert!(!activatable(&mut state, oko, 0));
    assert!(engine::step(&mut state, Action::ActivateManaAbility(their_island)).is_err());
    state.active_player = P0;
    state.priority_player = P0;
    next(&mut state);
    act(&mut state, Action::ActivateManaAbility(own_island));
    assert_eq!(state.players[0].mana_pool[ManaColor::U.pool_index()], 1);

    // Null Rod: "Activated abilities of artifacts can't be activated."
    let mut state = islands();
    put(&mut state, P1, "Null Rod", Zone::Battlefield);
    put(&mut state, P0, "Mountain", Zone::Battlefield);
    let bolt = put(&mut state, P0, "Lightning Bolt", Zone::Hand);
    assert!(castable(&mut state, bolt));
    entered(&mut state, P1, LATTICE);
    assert!(!castable(&mut state, bolt), "the Mountain is an artifact");
}

#[test]
fn mycosynth_lattice_counts_every_permanent_for_affinity() {
    let mut state = islands();
    for _ in 0..6 {
        let island = put(&mut state, P0, "Island", Zone::Battlefield);
        state.objects.get_mut(island).tapped = true;
    }
    put(&mut state, P1, "Island", Zone::Battlefield);
    let enforcer = put(&mut state, P0, "Myr Enforcer", Zone::Hand);
    assert!(!castable(&mut state, enforcer));
    // Six Islands and the Lattice: affinity for artifacts takes all {7}.
    entered(&mut state, P0, LATTICE);
    assert!(castable(&mut state, enforcer));
}

#[test]
fn a_land_made_an_artifact_pays_a_bargain() {
    // Bargain: "You may sacrifice an artifact, enchantment, or token as you
    // cast this spell." An Island is one under an opponent's Lattice, and
    // once Liquimetal Coating (wave S1b) makes it one.
    for lattice in [true, false] {
        let mut state = islands();
        let beseech = put(&mut state, P0, "Beseech the Mirror", Zone::Hand);
        let island = put(&mut state, P0, "Island", Zone::Battlefield);
        let ritual = put(&mut state, P0, "Dark Ritual", Zone::Library);
        if lattice {
            entered(&mut state, P1, LATTICE);
            pool(&mut state, P0, &[], 4);
        } else {
            let coating = put(&mut state, P0, "Liquimetal Coating", Zone::Battlefield);
            activate(&mut state, coating, 0, &[Target::Object(island)]);
            settled(&mut state);
            pool(
                &mut state,
                P0,
                &[ManaColor::B, ManaColor::B, ManaColor::B],
                1,
            );
        }
        assert!(has_type(&state, island, CardType::Artifact));
        act(&mut state, Action::CastSpell(beseech));
        settle_with(&mut state, |_, decision| match decision {
            Decision::ChooseEffectOption { source, .. } if source == beseech => {
                Action::ChooseEffectOption(1)
            }
            Decision::ChooseCostTargets { candidates, .. } => {
                assert!(candidates.contains(&island), "{candidates:?}");
                Action::ChooseCostTarget(island)
            }
            Decision::ChooseEffectTargets { legal_targets, .. }
                if legal_targets.contains(&Target::Object(ritual)) =>
            {
                Action::ChooseEffectTarget(Target::Object(ritual))
            }
            other => first_answer(other),
        });
        assert_eq!(zone(&state, island), Zone::Graveyard, "lattice {lattice}");
        assert_eq!(zone(&state, beseech), Zone::Graveyard);
        assert_eq!(
            zone(&state, ritual),
            Zone::Graveyard,
            "cast free and resolved"
        );
    }
}

// ---- Changed permanents as optional costs (#1621) ---------------------------------

/// A creature card, a card that is no permanent card and a land.
const HIDDEN_CARDS: [&str; 3] = ["Mother of Runes", "Lightning Bolt", "Island"];

/// `player`'s first main phase.
fn main_phase_of(player: PlayerId) -> GameState {
    let mut state = islands();
    if player == P1 {
        opponents_main_phase(&mut state);
    }
    state
}

/// `player`'s first main phase with a face-down permanent that Abhorrent
/// Oculus manifested. It hides the card `name`.
fn manifested(player: PlayerId, name: &str) -> (GameState, ObjectId) {
    let mut state = main_phase_of(player);
    entered(&mut state, player, "Abhorrent Oculus");
    let hidden = put(&mut state, player, name, Zone::Library);
    for active in [player.opponent(), player] {
        run_until(
            &mut state,
            |s| s.active_player == active && s.step == Step::Main1,
            |_, decision| match decision {
                Decision::ChooseEffectTargets { legal_targets, .. }
                    if legal_targets.contains(&Target::Object(hidden)) =>
                {
                    Some(Action::ChooseEffectTarget(Target::Object(hidden)))
                }
                _ => None,
            },
        );
    }
    assert_eq!(zone(&state, hidden), Zone::Battlefield);
    assert!(state.objects.get(hidden).v4.face_down_v1.is_some());
    (state, hidden)
}

/// Casts `spell` and pays its optional cost with `paid`.
fn cast_paying(state: &mut GameState, spell: ObjectId, target: Option<Target>, paid: ObjectId) {
    assert!(castable(state, spell));
    act(state, Action::CastSpell(spell));
    for _ in 0..5 {
        let action = match next(state) {
            Decision::ChooseEffectOption { source, .. } if source == spell => {
                Action::ChooseEffectOption(1)
            }
            Decision::ChooseTargets { .. } => Action::ChooseTarget(target.unwrap()),
            Decision::ChooseCostTargets { candidates, .. } => {
                assert!(candidates.contains(&paid));
                Action::ChooseCostTarget(paid)
            }
            Decision::CastSpellOrPass { .. } => break,
            other => panic!("unexpected choice: {other:?}"),
        };
        act(state, action);
    }
    assert_eq!(zone(state, spell), Zone::Stack);
}

/// In `player`'s main phase the opponent casts Lightning Bolt, and `player`
/// answers with Make Disappear and sacrifices `paid` for casualty.
fn pays_a_casualty(mut state: GameState, player: PlayerId, paid: ObjectId, label: &str) {
    let bolt = put(&mut state, player.opponent(), "Lightning Bolt", Zone::Hand);
    act(&mut state, Action::Pass);
    pool(&mut state, player.opponent(), &[ManaColor::R], 0);
    cast(&mut state, bolt, &[Target::Player(player)]);
    act(&mut state, Action::Pass);
    let counter = put(&mut state, player, "Make Disappear", Zone::Hand);
    pool(&mut state, player, &[ManaColor::U], 1);
    let target = Target::Object(bolt);
    cast_paying(&mut state, counter, Some(target), paid);
    assert_eq!(zone(&state, paid), Zone::Graveyard, "{label}");
    for mut game in [state.clone(), restored(&state)] {
        assert!(matches!(
            settle(&mut game),
            Some(Decision::ChooseEffectTargets { .. })
        ));
        act(&mut game, Action::FinishEffectSelection);
        next(&mut game);
        let copy = game.stack.last().unwrap();
        assert!(copy.is_copy);
        assert_eq!(copy.targets, [target]);
        settle_with(&mut game, |_, decision| first_answer(decision));
        assert_eq!(zone(&game, bolt), Zone::Graveyard);
    }
}

/// `player`'s Mishra's Foundry as a 2/2 artifact creature until end of turn.
fn animated_foundry(state: &mut GameState, player: PlayerId) -> ObjectId {
    let foundry = put(state, player, "Mishra's Foundry", Zone::Battlefield);
    pool(state, player, &[], 2);
    activate(state, foundry, 0, &[]);
    settled(state);
    assert!(has_type(state, foundry, CardType::Creature));
    foundry
}

#[test]
fn issue1621_a_face_down_permanent_pays_a_casualty() {
    for player in [P0, P1] {
        for name in HIDDEN_CARDS {
            let (state, hidden) = manifested(player, name);
            pays_a_casualty(state, player, hidden, name);
        }
    }
}

#[test]
fn issue1621_a_crewed_vehicle_pays_a_casualty() {
    for player in [P0, P1] {
        let mut state = main_phase_of(player);
        let copter = put(&mut state, player, "Smuggler's Copter", Zone::Battlefield);
        put(&mut state, player, "Llanowar Elves", Zone::Battlefield);
        activate(&mut state, copter, 0, &[]);
        settle_with(&mut state, |_, decision| first_answer(decision));
        assert!(has_type(&state, copter, CardType::Creature));
        pays_a_casualty(state, player, copter, "Smuggler's Copter");
    }
}

#[test]
fn issue1621_a_land_that_copies_a_creature_land_pays_a_casualty() {
    for player in [P0, P1] {
        let mut state = main_phase_of(player);
        let arbor = put(
            &mut state,
            player.opponent(),
            "Dryad Arbor",
            Zone::Battlefield,
        );
        let stage = put(&mut state, player, "Thespian's Stage", Zone::Battlefield);
        pool(&mut state, player, &[], 2);
        activate(&mut state, stage, 0, &[Target::Object(arbor)]);
        settled(&mut state);
        assert!(has_type(&state, stage, CardType::Creature));
        pays_a_casualty(state, player, stage, "Thespian's Stage");
    }
}

#[test]
fn issue1621_an_animated_land_pays_a_bargain() {
    for player in [P0, P1] {
        let mut state = main_phase_of(player);
        let foundry = animated_foundry(&mut state, player);
        let beseech = put(&mut state, player, "Beseech the Mirror", Zone::Hand);
        let black = [ManaColor::B, ManaColor::B, ManaColor::B];
        pool(&mut state, player, &black, 1);
        cast_paying(&mut state, beseech, None, foundry);
        assert_eq!(zone(&state, foundry), Zone::Graveyard);
        for mut game in [state.clone(), restored(&state)] {
            settle_with(&mut game, |_, decision| first_answer(decision));
            assert_eq!(zone(&game, beseech), Zone::Graveyard);
        }
    }
}

#[test]
fn issue1621_a_face_down_permanent_pays_a_bargain_under_the_lattice() {
    for player in [P0, P1] {
        for name in HIDDEN_CARDS {
            let (mut state, hidden) = manifested(player, name);
            entered(&mut state, player, LATTICE);
            let beseech = put(&mut state, player, "Beseech the Mirror", Zone::Hand);
            pool(&mut state, player, &[], 4);
            cast_paying(&mut state, beseech, None, hidden);
            assert_eq!(zone(&state, hidden), Zone::Graveyard, "{name}");
            for mut game in [state.clone(), restored(&state)] {
                settle_with(&mut game, |_, decision| first_answer(decision));
                assert_eq!(zone(&game, beseech), Zone::Graveyard);
            }
        }
    }
}

#[cfg(feature = "popular-202612-fixtures")]
#[test]
fn issue1621_popular_a_face_down_creature_can_be_blighted() {
    for player in [P0, P1] {
        for name in HIDDEN_CARDS {
            let (mut state, hidden) = manifested(player, name);
            let target = put(&mut state, player, "Llanowar Elves", Zone::Battlefield);
            let hex = put(&mut state, player, "Requiting Hex", Zone::Hand);
            pool(&mut state, player, &[ManaColor::B], 0);
            cast_paying(&mut state, hex, Some(Target::Object(target)), hidden);
            let life = state.players[player.index()].life;
            for mut game in [state.clone(), restored(&state)] {
                let counters = game.objects.get(hidden).counters.minus1_minus1;
                assert_eq!(counters, 1, "{name}");
                settled(&mut game);
                assert_eq!(zone(&game, hidden), Zone::Battlefield);
                assert_eq!(zone(&game, target), Zone::Graveyard);
                assert_eq!(game.players[player.index()].life, life + 2);
            }
        }
    }
}

/// Whether the game stops before the stack is empty.
fn halts(mut state: GameState) -> bool {
    for _ in 0..50 {
        let action = match engine::advance_until_decision(&mut state) {
            Decision::Halted { .. } => return true,
            Decision::CastSpellOrPass { .. } if state.stack.is_empty() => return false,
            Decision::CastSpellOrPass { .. } => Action::Pass,
            other => first_answer(other),
        };
        if engine::step(&mut state, action).is_err() {
            return true;
        }
    }
    panic!("the stack never emptied");
}

/// The counter kills a 1/1 at once, before Requiting Hex resolves, and an
/// animated land survives it. Neither has to be a creature any more then.
#[cfg(feature = "popular-202612-fixtures")]
#[test]
fn issue1621_popular_a_blighted_creature_may_be_a_land_or_already_dead() {
    for player in [P0, P1] {
        for land in [true, false] {
            let mut state = main_phase_of(player);
            let blighted = if land {
                animated_foundry(&mut state, player)
            } else {
                put(&mut state, player, "Llanowar Elves", Zone::Battlefield)
            };
            let target = put(
                &mut state,
                player.opponent(),
                "Llanowar Elves",
                Zone::Battlefield,
            );
            let hex = put(&mut state, player, "Requiting Hex", Zone::Hand);
            pool(&mut state, player, &[ManaColor::B], 0);
            cast_paying(&mut state, hex, Some(Target::Object(target)), blighted);
            let left = if land {
                Zone::Battlefield
            } else {
                Zone::Graveyard
            };
            assert_eq!(zone(&state, blighted), left);
            let life = state.players[player.index()].life;
            for mut game in [state.clone(), restored(&state)] {
                settled(&mut game);
                assert_eq!(zone(&game, target), Zone::Graveyard);
                assert_eq!(game.players[player.index()].life, life + 2);
            }

            let halts_after = |change: &dyn Fn(&mut GameState)| {
                let mut saved = restored(&state);
                change(&mut saved);
                halts(saved)
            };
            assert_eq!(state.stack[0].v4.paid_cost_refs.len(), 1);
            assert!(!halts_after(&|_| {}));
            assert!(halts_after(&|s| {
                s.stack[0].v4.paid_cost_refs[0].controller = player.opponent()
            }));
            assert!(halts_after(&|s| {
                let paid = s.stack[0].v4.paid_cost_refs[0];
                s.stack[0].v4.paid_cost_refs.push(paid);
            }));
            assert!(halts_after(&|s| {
                s.stack[0].v4.paid_cost_refs[0].zone = Zone::Graveyard
            }));
            assert!(halts_after(&|s| {
                s.stack[0].v4.paid_cost_refs[0].visible_to_mask = 0b01
            }));
        }
    }
}

// ---- Mycosynth Lattice: colors --------------------------------------------------

// ---- Token copies beside an optional cost (#1646) ----------------------------------

/// `player`'s Reflection of Kiki-Jiki copies `original`. Returns the token.
fn copied_by_the_reflection(
    state: &mut GameState,
    player: PlayerId,
    original: ObjectId,
) -> ObjectId {
    let fable = put(
        state,
        player,
        "Fable of the Mirror-Breaker",
        Zone::Battlefield,
    );
    event::propose_and_commit(state, ProposedEvent::transform_in_place(fable, 1));
    settled(state);
    let before = state.players[player.index()].battlefield.clone();
    pool(state, player, &[], 1);
    activate(state, fable, 0, &[Target::Object(original)]);
    settled(state);
    let mut made = state.players[player.index()].battlefield.clone();
    made.retain(|object| !before.contains(object));
    assert_eq!(made.len(), 1);
    let token = state.objects.get(made[0]);
    assert!(token.v4.is_token);
    assert!(!CARD_DEFS[usize::from(token.card_def)].is_token);
    made[0]
}

/// `player` casts Beseech the Mirror and sacrifices `paid` for bargain. It
/// resolves, live and after a reload.
fn pays_a_bargain(mut state: GameState, player: PlayerId, paid: ObjectId) {
    let beseech = put(&mut state, player, "Beseech the Mirror", Zone::Hand);
    let black = [ManaColor::B, ManaColor::B, ManaColor::B];
    pool(&mut state, player, &black, 1);
    cast_paying(&mut state, beseech, None, paid);
    assert_ne!(zone(&state, paid), Zone::Battlefield);
    for mut game in [state.clone(), restored(&state)] {
        settle_with(&mut game, |_, decision| first_answer(decision));
        assert_eq!(zone(&game, beseech), Zone::Graveyard);
    }
}

/// `player` answers the opponent's Lightning Bolt with Make Disappear and
/// sacrifices `paid` for casualty, or nothing.
fn make_disappear_with(state: &GameState, player: PlayerId, paid: Option<ObjectId>) {
    let mut state = state.clone();
    let bolt = put(&mut state, player.opponent(), "Lightning Bolt", Zone::Hand);
    // Without the fix the game stops once this can be cast.
    let counter = put(&mut state, player, "Make Disappear", Zone::Hand);
    next(&mut state);
    act(&mut state, Action::Pass);
    pool(&mut state, player.opponent(), &[ManaColor::R], 0);
    cast(&mut state, bolt, &[Target::Player(player)]);
    act(&mut state, Action::Pass);
    pool(&mut state, player, &[ManaColor::U], 1);
    let target = Target::Object(bolt);
    if let Some(paid) = paid {
        cast_paying(&mut state, counter, Some(target), paid);
        assert_ne!(zone(&state, paid), Zone::Battlefield);
        assert_eq!(state.stack.len(), 3, "the casualty trigger");
    } else {
        assert!(castable(&mut state, counter));
        act(&mut state, Action::CastSpell(counter));
        for _ in 0..3 {
            let action = match next(&mut state) {
                Decision::ChooseEffectOption { .. } => Action::ChooseEffectOption(0),
                Decision::ChooseTargets { .. } => Action::ChooseTarget(target),
                Decision::CastSpellOrPass { .. } => break,
                other => panic!("unexpected choice: {other:?}"),
            };
            act(&mut state, action);
        }
        assert_eq!(state.stack.len(), 2, "no casualty trigger");
    }
    for mut game in [state.clone(), restored(&state)] {
        settle_with(&mut game, |_, decision| first_answer(decision));
        assert_eq!(zone(&game, counter), Zone::Graveyard);
    }
}

#[test]
fn issue1646_a_token_copy_stands_beside_and_pays_both_costs() {
    for player in [P0, P1] {
        let mut state = main_phase_of(player);
        let elves = put(&mut state, player, "Llanowar Elves", Zone::Battlefield);
        let copy = copied_by_the_reflection(&mut state, player, elves);
        let relic = put(&mut state, player, "Great Furnace", Zone::Battlefield);
        for state in [state.clone(), restored(&state)] {
            for paid in [None, Some(elves), Some(copy)] {
                make_disappear_with(&state, player, paid);
            }
            for paid in [relic, copy] {
                pays_a_bargain(state.clone(), player, paid);
            }
        }
    }
}

/// Sage of the Skies copies itself as it is cast. The copy resolves as a token
/// that was never created as one.
#[test]
fn issue1646_a_spell_copy_that_became_a_token_pays_a_bargain() {
    for player in [P0, P1] {
        let mut state = main_phase_of(player);
        let bolt = put(&mut state, player, "Lightning Bolt", Zone::Hand);
        pool(&mut state, player, &[ManaColor::R], 0);
        cast(&mut state, bolt, &[Target::Player(player.opponent())]);
        settled(&mut state);
        let sage = put(&mut state, player, "Sage of the Skies", Zone::Hand);
        pool(&mut state, player, &[ManaColor::W], 2);
        cast(&mut state, sage, &[]);
        settled(&mut state);
        let permanents = state.players[player.index()].battlefield.clone();
        let copies = permanents
            .into_iter()
            .filter(|&object| state.objects.get(object).v4.is_token)
            .collect::<Vec<_>>();
        let [copy] = copies[..] else {
            panic!("one token: {copies:?}");
        };
        assert_eq!(state.objects.get(copy).card_def, id("Sage of the Skies"));
        for state in [state.clone(), restored(&state)] {
            pays_a_bargain(state, player, copy);
        }
    }
}

#[cfg(feature = "popular-202612-fixtures")]
#[test]
fn issue1646_popular_a_token_copy_can_be_blighted() {
    for player in [P0, P1] {
        let mut state = main_phase_of(player);
        let elves = put(&mut state, player, "Llanowar Elves", Zone::Battlefield);
        let blighted = copied_by_the_reflection(&mut state, player, elves);
        let target = put(
            &mut state,
            player.opponent(),
            "Llanowar Elves",
            Zone::Battlefield,
        );
        let hex = put(&mut state, player, "Requiting Hex", Zone::Hand);
        pool(&mut state, player, &[ManaColor::B], 0);
        cast_paying(&mut state, hex, Some(Target::Object(target)), blighted);
        assert_ne!(zone(&state, blighted), Zone::Battlefield, "it was a 1/1");
        for mut game in [state.clone(), restored(&state)] {
            settled(&mut game);
            assert_eq!(zone(&game, target), Zone::Graveyard);
        }
    }
}

// ---- Payments that end up elsewhere, and paid spells that change hands (#1645) -----

/// `thief` casts Dominate and gains control of the opponent's `creature`,
/// which costs one mana.
fn dominated(state: &mut GameState, thief: PlayerId, creature: ObjectId) {
    let dominate = put(state, thief, "Dominate", Zone::Hand);
    pool(state, thief, &[ManaColor::U; 2], 2);
    cast(state, dominate, &[Target::Object(creature)]);
    settle_with(state, |_, decision| first_answer(decision));
    let live = state.objects.get(creature);
    assert_eq!((live.owner, live.controller), (thief.opponent(), thief));
}

/// `player` casts Beseech the Mirror and sacrifices `paid` for bargain.
fn bargained_beseech(state: &mut GameState, player: PlayerId, paid: ObjectId) -> ObjectId {
    let beseech = put(state, player, "Beseech the Mirror", Zone::Hand);
    pool(state, player, &[ManaColor::B; 3], 1);
    cast_paying(state, beseech, None, paid);
    assert_ne!(zone(state, paid), Zone::Battlefield);
    beseech
}

/// `player` answers their own Lightning Bolt with Make Disappear and sacrifices
/// `paid` for casualty.
fn casualty_spell(state: &mut GameState, player: PlayerId, paid: ObjectId) -> ObjectId {
    let bolt = put(state, player, "Lightning Bolt", Zone::Hand);
    pool(state, player, &[ManaColor::R], 0);
    cast(state, bolt, &[Target::Player(player.opponent())]);
    let counter = put(state, player, "Make Disappear", Zone::Hand);
    pool(state, player, &[ManaColor::U], 1);
    cast_paying(state, counter, Some(Target::Object(bolt)), paid);
    assert_eq!(state.stack.len(), 3, "the casualty trigger");
    counter
}

/// The player with priority passes, and the opponent gains control of
/// `spell` with Commandeer.
fn commandeered(state: &mut GameState, caster: PlayerId, spell: ObjectId) {
    let thief = caster.opponent();
    act(state, Action::Pass);
    let commandeer = put(state, thief, "Commandeer", Zone::Hand);
    pool(state, thief, &[ManaColor::U; 2], 5);
    cast(state, commandeer, &[Target::Object(spell)]);
    for _ in 0..10 {
        let action = match next(state) {
            Decision::CastSpellOrPass { .. } if zone(state, commandeer) == Zone::Graveyard => {
                let item = state.stack.iter().find(|item| item.source == spell);
                assert_eq!(item.unwrap().controller, thief);
                return;
            }
            Decision::CastSpellOrPass { .. } => Action::Pass,
            other => first_answer(other),
        };
        act(state, action);
    }
    panic!("Commandeer didn't resolve");
}

/// Everything on the stack resolves, live and after a reload.
fn resolves(state: &GameState, spell: ObjectId) {
    for mut game in [state.clone(), restored(state)] {
        settle_with(&mut game, |_, decision| first_answer(decision));
        assert_eq!(zone(&game, spell), Zone::Graveyard);
    }
}

#[test]
fn issue1645_a_stolen_creature_pays_a_casualty() {
    for player in [P0, P1] {
        let mut state = main_phase_of(player);
        let elves = put(
            &mut state,
            player.opponent(),
            "Llanowar Elves",
            Zone::Battlefield,
        );
        dominated(&mut state, player, elves);
        pays_a_casualty(state, player, elves, "stolen Llanowar Elves");
    }
}

/// Dack Fayden's -2 steals an artifact card or an artifact token.
#[test]
fn issue1645_a_stolen_artifact_pays_a_bargain() {
    for player in [P0, P1] {
        for name in ["Sol Ring", "Servo Token"] {
            let mut state = main_phase_of(player);
            let stolen = put(&mut state, player.opponent(), name, Zone::Battlefield);
            let dack = put(&mut state, player, "Dack Fayden", Zone::Hand);
            pool(&mut state, player, &[ManaColor::U, ManaColor::R], 1);
            cast(&mut state, dack, &[]);
            settled(&mut state);
            activate(&mut state, dack, 1, &[Target::Object(stolen)]);
            settled(&mut state);
            assert_eq!(state.objects.get(stolen).controller, player);
            let beseech = bargained_beseech(&mut state, player, stolen);
            resolves(&state, beseech);
        }
    }
}

/// The payment must be what the caster sacrificed, whoever owns it.
#[test]
fn issue1645_a_sacrifice_by_the_other_player_is_still_no_payment() {
    for player in [P0, P1] {
        for stolen in [false, true] {
            let mut state = main_phase_of(player);
            let owner = if stolen { player.opponent() } else { player };
            let furnace = put(&mut state, owner, "Great Furnace", Zone::Battlefield);
            if stolen {
                give_control(&mut state, furnace, player);
            }
            bargained_beseech(&mut state, player, furnace);
            assert!(!halts(restored(&state)));

            // A card that left the battlefield is back with its owner, so no
            // receipt names another player as its controller.
            let mut other = restored(&state);
            let paid = &mut other.stack[0].v4.paid_cost_refs[0];
            assert_eq!((paid.owner, paid.controller), (owner, owner));
            paid.controller = owner.opponent();
            assert!(halts(other));

            // The other player made the sacrifice. Only the stolen permanent
            // needs that record.
            let mut other = restored(&state);
            let mut by = sacrificed_by(&mut other, furnace);
            assert_eq!(by.len(), 1);
            assert_eq!(*by[0], player);
            *by[0] = player.opponent();
            assert_eq!(halts(other), stolen);
        }
    }
}

/// Who sacrificed `object`, for each time in the history.
fn sacrificed_by(state: &mut GameState, object: ObjectId) -> Vec<&mut PlayerId> {
    let events = state.engine.event_history.iter_mut();
    events
        .filter_map(|event| match event {
            CommittedEvent::Sacrificed {
                object: paid,
                controller_before,
                ..
            } if *paid == object => Some(controller_before),
            _ => None,
        })
        .collect()
}

/// Where `object` went from the battlefield and who controlled it, for each
/// time in the history.
fn departures(state: &mut GameState, object: ObjectId) -> Vec<(&mut Zone, &mut PlayerId)> {
    let events = state.engine.event_history.iter_mut();
    events
        .filter_map(|event| match event {
            CommittedEvent::ZoneChange {
                object: moved,
                from: Zone::Battlefield,
                to,
                controller_before,
            } if *moved == object => Some((to, controller_before)),
            _ => None,
        })
        .collect()
}

/// The same card is stolen and sacrificed twice. Only the second sacrifice
/// belongs to the second payment.
#[test]
fn issue1645_an_earlier_sacrifice_is_no_payment() {
    for player in [P0, P1] {
        let mut state = main_phase_of(player);
        let owner = player.opponent();
        let furnace = put(&mut state, owner, "Great Furnace", Zone::Battlefield);
        give_control(&mut state, furnace, player);
        bargained_beseech(&mut state, player, furnace);
        settle_with(&mut state, |_, decision| first_answer(decision));
        event::propose_and_commit(
            &mut state,
            ProposedEvent::zone_change(furnace, Zone::Battlefield),
        );
        settled(&mut state);
        assert_eq!(state.objects.get(furnace).controller, owner);
        give_control(&mut state, furnace, player);
        let beseech = bargained_beseech(&mut state, player, furnace);
        resolves(&state, beseech);

        let mut other = restored(&state);
        let mut by = sacrificed_by(&mut other, furnace);
        assert_eq!(by.len(), 2);
        assert_eq!(*by[1], player);
        *by[1] = owner;
        assert!(halts(other));
    }
}

/// Two stolen cards of the same name pay for two spells. The sacrifice of the
/// first is no proof for the second.
#[test]
fn issue1645_a_sacrifice_of_the_same_name_is_no_payment() {
    for player in [P0, P1] {
        let mut state = main_phase_of(player);
        let [first, second] = [(); 2].map(|()| {
            let owner = player.opponent();
            put(&mut state, owner, "Great Furnace", Zone::Battlefield)
        });
        for furnace in [first, second] {
            give_control(&mut state, furnace, player);
        }
        bargained_beseech(&mut state, player, first);
        settle_with(&mut state, |_, decision| first_answer(decision));
        let beseech = bargained_beseech(&mut state, player, second);
        resolves(&state, beseech);

        let mut other = restored(&state);
        let events = other.engine.event_history.iter_mut();
        let last = events
            .filter_map(|event| match event {
                CommittedEvent::Sacrificed { object, .. } => Some(object),
                _ => None,
            })
            .next_back()
            .unwrap();
        assert_eq!(*last, second);
        *last = first;
        assert!(halts(other));
    }
}

/// The owner of the stolen card casts it again, with escape from Underworld
/// Breach, while the paid spell waits. A game saved at the choice of the cards
/// to exile plays on: the card is on the stack by then, but its cast isn't in the
/// history yet.
#[test]
fn issue1645_a_stolen_payment_may_be_cast_again() {
    for player in [P0, P1] {
        for copied in [false, true] {
            let mut state = main_phase_of(player);
            let owner = player.opponent();
            entered(&mut state, owner, "Underworld Breach");
            let mage = put(&mut state, owner, "Snapcaster Mage", Zone::Battlefield);
            for _ in 0..4 {
                put(&mut state, owner, "Island", Zone::Graveyard);
            }
            give_control(&mut state, mage, player);
            let counter = casualty_spell(&mut state, player, mage);
            if copied {
                act(&mut state, Action::Pass);
                act(&mut state, Action::Pass);
                assert!(matches!(
                    next(&mut state),
                    Decision::ChooseEffectTargets { .. }
                ));
                act(&mut state, Action::FinishEffectSelection);
                next(&mut state);
            }
            assert_eq!(state.stack.last().unwrap().is_copy, copied);
            act(&mut state, Action::Pass);
            pool(&mut state, owner, &[ManaColor::U], 1);
            cast(&mut state, mage, &[]);
            for _ in 0..3 {
                let Decision::ChooseCostTargets { candidates, .. } = next(&mut state) else {
                    panic!("escape asks which cards to exile");
                };
                assert_eq!(zone(&state, mage), Zone::Stack);
                resolves(&state, counter);

                // The move to the stack counts once, and the payer still counts.
                let mut other = restored(&state);
                *sacrificed_by(&mut other, mage)[0] = owner;
                assert!(halts(other));
                for generation in [-1, 1] {
                    let mut other = restored(&state);
                    let rows = other.stack.iter_mut();
                    let paid = rows
                        .filter(|item| item.source == counter)
                        .flat_map(|item| &mut item.v4.paid_cost_refs);
                    for paid in paid {
                        paid.zone_change_count = paid
                            .zone_change_count
                            .checked_add_signed(generation)
                            .unwrap();
                    }
                    assert!(halts(other));
                }
                act(&mut state, Action::ChooseCostTarget(candidates[0]));
            }
            assert!(matches!(next(&mut state), Decision::CastSpellOrPass { .. }));
            assert_eq!(state.stack.last().unwrap().source, mage);
            resolves(&state, counter);
        }
    }
}

/// The sacrificed card is cast again, and the game takes that cast back: with
/// one red mana, Snapcaster Mage's flashback offers Dead // Gone but can't
/// finish the cast. The card moves to the stack and back without a move in the
/// history. The payment still counts, also if Make Disappear was countered and
/// only its waiting casualty trigger knows it.
#[test]
fn issue1645_a_payment_may_be_cast_again_and_taken_back() {
    for owner in [P0, P1] {
        for (stolen, countered) in [(true, true), (true, false), (false, true), (false, false)] {
            let label = format!("{owner:?}, stolen: {stolen}, countered: {countered}");
            let (mut state, split) = manifested(owner, "Dead // Gone");
            let player = if stolen { owner.opponent() } else { owner };
            if stolen {
                give_control(&mut state, split, player);
                act(&mut state, Action::Pass);
            }
            let counter = casualty_spell(&mut state, player, split);
            assert_eq!(zone(&state, split), Zone::Graveyard, "{label}");
            if stolen {
                act(&mut state, Action::Pass);
            }
            if countered {
                let answer = put(&mut state, owner, "Counterspell", Zone::Hand);
                pool(&mut state, owner, &[ManaColor::U; 2], 0);
                cast(&mut state, answer, &[Target::Object(counter)]);
                pass_until(&mut state, |s| zone(s, counter) == Zone::Graveyard);
            }
            let waiting = state.stack.len();
            assert_eq!(waiting, if countered { 2 } else { 3 }, "{label}");

            let mage = put(&mut state, owner, "Snapcaster Mage", Zone::Hand);
            pool(&mut state, owner, &[ManaColor::U], 1);
            cast(&mut state, mage, &[]);
            run_until(
                &mut state,
                |s| {
                    zone(s, mage) == Zone::Battlefield
                        && s.stack.len() == waiting
                        && s.engine.pending_triggers.is_empty()
                },
                |_, decision| match decision {
                    Decision::ChooseTargets { .. } => {
                        Some(Action::ChooseTarget(Target::Object(split)))
                    }
                    _ => None,
                },
            );

            let generation = state.objects.get(split).zone_change_count;
            pool(&mut state, owner, &[ManaColor::R], 0);
            cast(&mut state, split, &[]);
            assert!(matches!(next(&mut state), Decision::CastSpellOrPass { .. }));
            assert_eq!(zone(&state, split), Zone::Graveyard, "{label}");
            let back = state.objects.get(split).zone_change_count;
            assert_eq!(back, generation + 2, "{label}: taken back");
            assert_eq!(state.stack.len(), waiting, "{label}");
            assert_eq!(taken_back(&state, split).len(), 1, "{label}");
            resolves(&state, counter);

            // Only a stolen payment needs the record of the two moves.
            let mut other = restored(&state);
            let at = taken_back(&other, split)[0];
            let mut history = other
                .engine
                .event_history
                .iter()
                .cloned()
                .collect::<Vec<_>>();
            history.remove(at);
            other.engine.event_history = history.into();
            assert_eq!(halts(other), stolen, "{label}: without the record");
        }
    }
}

/// The places in the history where the game took back a cast of `card`.
fn taken_back(state: &GameState, card: ObjectId) -> Vec<usize> {
    let events = state.engine.event_history.iter().enumerate();
    events
        .filter(|(_, event)| {
            matches!(event, CommittedEvent::PaidCostCardCastAbortedV1 { restored }
                if restored.object == card)
        })
        .map(|(at, _)| at)
        .collect()
}

/// Rest in Peace exiles the stolen permanent. It was sacrificed all the same.
#[test]
fn issue1645_a_stolen_payment_may_be_exiled() {
    for player in [P0, P1] {
        let mut state = main_phase_of(player);
        entered(&mut state, player, "Rest in Peace");
        let owner = player.opponent();
        let furnace = put(&mut state, owner, "Great Furnace", Zone::Battlefield);
        give_control(&mut state, furnace, player);
        let beseech = bargained_beseech(&mut state, player, furnace);
        assert_eq!(zone(&state, furnace), Zone::Exile);
        for mut game in [state.clone(), restored(&state)] {
            settle_with(&mut game, |_, decision| first_answer(decision));
            assert_eq!(zone(&game, beseech), Zone::Exile);
        }
    }
}

/// Blightsteel Colossus is shuffled into its owner's library instead. It was
/// sacrificed all the same, and nobody knows where it is now.
#[test]
fn issue1654_a_payment_may_be_shuffled_into_a_library() {
    for player in [P0, P1] {
        for owner in [P0, P1] {
            for casualty in [false, true] {
                let mut state = main_phase_of(player);
                let colossus = put(&mut state, owner, "Blightsteel Colossus", Zone::Battlefield);
                if owner != player {
                    give_control(&mut state, colossus, player);
                }
                let spell = if casualty {
                    casualty_spell(&mut state, player, colossus)
                } else {
                    bargained_beseech(&mut state, player, colossus)
                };
                assert!(state.players[owner.index()].library.contains(&colossus));
                let item = state.stack.iter().find(|item| item.source == spell);
                let paid = item.unwrap().v4.paid_cost_refs[0];
                assert!(!paid.visible_to(P0) && !paid.visible_to(P1));
                resolves(&state, spell);
            }
        }
    }
}

/// A Phyrexian Metamorph that copies Blightsteel Colossus is shuffled away as
/// well. The receipt names the Metamorph.
#[test]
fn issue1654_a_copy_of_the_colossus_is_shuffled_into_a_library_too() {
    for player in [P0, P1] {
        for casualty in [false, true] {
            let mut state = main_phase_of(player);
            let colossus = put(
                &mut state,
                player.opponent(),
                "Blightsteel Colossus",
                Zone::Battlefield,
            );
            let metamorph = put(&mut state, player, "Phyrexian Metamorph", Zone::Hand);
            pool(&mut state, player, &[ManaColor::U], 3);
            cast(&mut state, metamorph, &[]);
            assert!(matches!(
                settle(&mut state),
                Some(Decision::ChooseEffectTargets { .. })
            ));
            act(
                &mut state,
                Action::ChooseEffectTarget(Target::Object(colossus)),
            );
            settled(&mut state);
            let copy = state.objects.get(metamorph);
            assert_eq!(copy.card_def, id("Blightsteel Colossus"));

            let spell = if casualty {
                casualty_spell(&mut state, player, metamorph)
            } else {
                bargained_beseech(&mut state, player, metamorph)
            };
            assert_eq!(zone(&state, metamorph), Zone::Library);
            let item = state.stack.iter().find(|item| item.source == spell);
            let paid = item.unwrap().v4.paid_cost_refs[0];
            assert_eq!(paid.card_def, id("Phyrexian Metamorph"));
            assert!(!paid.visible_to(P0) && !paid.visible_to(P1));
            resolves(&state, spell);

            // Only the note of what this permanent copied as it left proves it.
            let saved = restored(&state);
            let (sacrifice, moved) = departure_rows(&saved, metamorph);
            let note = (sacrifice..moved).find(|&at| {
                matches!(
                    saved.engine.event_history.get(at),
                    Some(CommittedEvent::LeftBattlefieldCopyV1 { source, .. })
                        if source.source == metamorph
                )
            });
            let note = note.expect("the note of the copy");
            for change in 0..4 {
                let mut saved = restored(&state);
                match saved.engine.event_history.get_mut(note) {
                    Some(CommittedEvent::LeftBattlefieldCopyV1 { source, face_index }) => {
                        assert_eq!(source.card_def, id("Blightsteel Colossus"));
                        match change {
                            0 => source.card_def = id("Sol Ring"),
                            1 => source.zone_change_count += 1,
                            2 => source.source = colossus,
                            _ => *face_index = 1,
                        }
                    }
                    other => panic!("unexpected row: {other:?}"),
                }
                assert!(halts(saved), "change {change}");
            }
        }
    }
}

/// The Colossus may leave the library again before the spell resolves.
#[test]
fn issue1654_the_shuffled_payment_may_move_on() {
    for player in [P0, P1] {
        for owner in [P0, P1] {
            for next_zone in [Zone::Hand, Zone::Exile] {
                let mut state = main_phase_of(player);
                let colossus = put(&mut state, owner, "Blightsteel Colossus", Zone::Battlefield);
                if owner != player {
                    give_control(&mut state, colossus, player);
                }
                let beseech = bargained_beseech(&mut state, player, colossus);
                event::propose_and_commit(
                    &mut state,
                    ProposedEvent::zone_change(colossus, next_zone),
                );
                assert_eq!(zone(&state, colossus), next_zone);
                resolves(&state, beseech);
            }
        }
    }
}

/// Where the history has the sacrifice of `object`, and its move after that.
fn departure_rows(state: &GameState, object: ObjectId) -> (usize, usize) {
    let history = &state.engine.event_history;
    let sacrifice = history.iter().position(
        |event| matches!(event, CommittedEvent::Sacrificed { object: paid, .. } if *paid == object),
    );
    let moved = history.iter().position(|event| {
        matches!(
            event,
            CommittedEvent::ZoneChange { object: moved, from: Zone::Battlefield, .. }
                if *moved == object
        )
    });
    (sacrifice.unwrap(), moved.unwrap())
}

/// A permanent without its printed abilities is not shuffled away.
#[test]
fn issue1654_a_payment_without_its_abilities_is_not_in_a_library() {
    for player in [P0, P1] {
        for owner in [P0, P1] {
            let mut state = main_phase_of(player);
            let colossus = put(&mut state, owner, "Blightsteel Colossus", Zone::Battlefield);
            if owner != player {
                give_control(&mut state, colossus, player);
            }
            bargained_beseech(&mut state, player, colossus);
            assert!(!halts(restored(&state)));

            let mut saved = restored(&state);
            let (sacrifice, moved) = departure_rows(&saved, colossus);
            assert!(sacrifice < moved);
            let paid = saved.stack[0].v4.paid_cost_refs[0];
            let _ = saved.engine.event_history.insert(
                moved,
                CommittedEvent::PrintedAbilitiesRemovedBeforeZoneChange {
                    object: colossus,
                    zone_change_count: paid.zone_change_count - 1,
                },
            );
            assert!(halts(saved));
        }
    }
}

/// Without its abilities the Colossus goes to the graveyard like any other
/// payment.
#[test]
fn issue1654_a_colossus_under_dress_down_goes_to_the_graveyard() {
    for player in [P0, P1] {
        let mut state = main_phase_of(player);
        entered(&mut state, player, "Dress Down");
        let colossus = put(
            &mut state,
            player,
            "Blightsteel Colossus",
            Zone::Battlefield,
        );
        let beseech = bargained_beseech(&mut state, player, colossus);
        assert_eq!(zone(&state, colossus), Zone::Graveyard);
        let paid = state.stack[0].v4.paid_cost_refs[0];
        assert!(paid.visible_to(P0) && paid.visible_to(P1));
        resolves(&state, beseech);
    }
}

/// Only the Colossus that this player sacrificed for this spell may be in a
/// library, and nobody may know where.
#[test]
fn issue1654_every_other_payment_in_a_library_is_refused() {
    for player in [P0, P1] {
        let other_player = player.opponent();
        let mut state = main_phase_of(player);
        let colossus = put(
            &mut state,
            player,
            "Blightsteel Colossus",
            Zone::Battlefield,
        );
        bargained_beseech(&mut state, player, colossus);
        let edits: [&dyn Fn(&mut GameState); 7] = [
            &|s| s.stack[0].v4.paid_cost_refs[0].visible_to_mask = 0b01,
            &|s| s.stack[0].v4.paid_cost_refs[0].controller = other_player,
            &|s| s.stack[0].v4.paid_cost_refs[0].card_def = id("Sol Ring"),
            &|s| s.stack[0].v4.paid_cost_refs[0].zone_change_count -= 1,
            &|s| *sacrificed_by(s, colossus)[0] = other_player,
            &|s| *departures(s, colossus)[0].0 = Zone::Graveyard,
            &|s| *departures(s, colossus)[0].1 = other_player,
        ];
        for (index, edit) in edits.into_iter().enumerate() {
            let mut saved = restored(&state);
            edit(&mut saved);
            assert!(halts(saved), "edit {index}");
        }

        // Another artifact is no payment there, wherever its history says
        // it went.
        let mut state = main_phase_of(player);
        let furnace = put(&mut state, player, "Great Furnace", Zone::Battlefield);
        bargained_beseech(&mut state, player, furnace);
        assert!(!halts(restored(&state)));
        let mut saved = restored(&state);
        *departures(&mut saved, furnace)[0].0 = Zone::Library;
        let paid = &mut saved.stack[0].v4.paid_cost_refs[0];
        (paid.zone, paid.visible_to_mask) = (Zone::Library, 0);
        assert!(halts(saved));

        // The same if it is put there after the payment.
        let mut saved = restored(&state);
        event::propose_and_commit(
            &mut saved,
            ProposedEvent::zone_change(furnace, Zone::Library),
        );
        assert!(!halts(restored(&saved)));
        let paid = &mut saved.stack[0].v4.paid_cost_refs[0];
        (paid.zone, paid.visible_to_mask) = (Zone::Library, 0);
        paid.zone_change_count += 1;
        assert!(halts(saved));
    }
}

/// `thief` took the bargained `beseech`. They search their own library, and the
/// bargain lets them cast Dark Ritual from there for free, live and after a
/// reload.
fn thief_casts_for_free(state: &GameState, thief: PlayerId, beseech: ObjectId, ritual: ObjectId) {
    let ritual_target = Target::Object(ritual);
    for mut game in [state.clone(), restored(state)] {
        assert_eq!(zone(&game, ritual), Zone::Library);
        let mut offered = false;
        settle_with(&mut game, |game, decision| match decision {
            Decision::ChooseEffectTargets { legal_targets, .. }
                if legal_targets.contains(&ritual_target) =>
            {
                offered |= zone(game, ritual) == Zone::Hand;
                Action::ChooseEffectTarget(ritual_target)
            }
            other => first_answer(other),
        });
        assert!(offered, "the free cast");
        assert_eq!(zone(&game, ritual), Zone::Graveyard);
        assert_eq!(zone(&game, beseech), Zone::Graveyard);
        let pool = game.players[thief.index()].mana_pool;
        assert_eq!(pool[ManaColor::B.pool_index()], 3);
    }
}

#[test]
fn issue1655_a_bargained_spell_can_be_commandeered() {
    for player in [P0, P1] {
        for stolen in [false, true] {
            let mut state = main_phase_of(player);
            let thief = player.opponent();
            let ritual = put(&mut state, thief, "Dark Ritual", Zone::Library);
            let owner = if stolen { player.opponent() } else { player };
            let furnace = put(&mut state, owner, "Great Furnace", Zone::Battlefield);
            if stolen {
                give_control(&mut state, furnace, player);
            }
            let beseech = bargained_beseech(&mut state, player, furnace);
            commandeered(&mut state, player, beseech);
            thief_casts_for_free(&state, thief, beseech, ritual);

            // The new controller of the spell paid nothing, even if the
            // permanent was theirs.
            let mut other = restored(&state);
            other.stack[0].v4.paid_cost_refs[0].controller = owner.opponent();
            assert!(halts(other));
            if !stolen {
                let mut other = restored(&state);
                let paid = &mut other.stack[0].v4.paid_cost_refs[0];
                (paid.owner, paid.controller) = (player.opponent(), player.opponent());
                assert!(halts(other));
            }
            let mut other = restored(&state);
            *sacrificed_by(&mut other, furnace)[0] = player.opponent();
            assert_eq!(halts(other), stolen);
        }
    }
}

/// Commandeer takes the original while the copy that casualty made waits
/// above it. The copy keeps its own controller.
#[test]
fn issue1655_a_spell_with_casualty_can_be_commandeered() {
    for player in [P0, P1] {
        let mut state = main_phase_of(player);
        let elves = put(&mut state, player, "Llanowar Elves", Zone::Battlefield);
        let counter = casualty_spell(&mut state, player, elves);
        act(&mut state, Action::Pass);
        act(&mut state, Action::Pass);
        assert!(matches!(
            next(&mut state),
            Decision::ChooseEffectTargets { .. }
        ));
        act(&mut state, Action::FinishEffectSelection);
        next(&mut state);
        assert!(state.stack.last().unwrap().is_copy);
        commandeered(&mut state, player, counter);
        assert_eq!(state.stack.last().unwrap().controller, player);
        resolves(&state, counter);
    }
}

/// The caster also exiled the cards for an escape cost.
#[test]
fn issue1655_a_bargained_spell_that_escaped_can_be_commandeered() {
    for player in [P0, P1] {
        let mut state = main_phase_of(player);
        entered(&mut state, player, "Underworld Breach");
        let furnace = put(&mut state, player, "Great Furnace", Zone::Battlefield);
        let beseech = put(&mut state, player, "Beseech the Mirror", Zone::Graveyard);
        for _ in 0..3 {
            put(&mut state, player, "Island", Zone::Graveyard);
        }
        pool(&mut state, player, &[ManaColor::B; 3], 1);
        assert!(castable(&mut state, beseech));
        act(&mut state, Action::CastSpell(beseech));
        for _ in 0..8 {
            let action = match next(&mut state) {
                Decision::CastSpellOrPass { .. } => break,
                // Bargain, and the exiles before the sacrifice.
                Decision::ChooseEffectOption { .. } => Action::ChooseEffectOption(1),
                Decision::ChooseCostTargets { candidates, .. } => {
                    let furnace = candidates.iter().find(|&&card| card == furnace);
                    Action::ChooseCostTarget(*furnace.unwrap_or(&candidates[0]))
                }
                other => panic!("unexpected choice: {other:?}"),
            };
            act(&mut state, action);
        }
        assert_eq!(zone(&state, furnace), Zone::Graveyard);
        assert_eq!(state.stack[0].v4.paid_cost_refs.len(), 4);
        commandeered(&mut state, player, beseech);
        resolves(&state, beseech);
    }
}

#[cfg(feature = "popular-202612-fixtures")]
#[test]
fn issue1655_popular_a_spell_with_evidence_can_be_commandeered() {
    for player in [P0, P1] {
        let mut state = main_phase_of(player);
        let evidence = put(&mut state, player, "Gurmag Angler", Zone::Graveyard);
        put(&mut state, player, "Island", Zone::Graveyard);
        let spell = put(&mut state, player, "Deadly Cover-Up", Zone::Hand);
        pool(&mut state, player, &[ManaColor::B; 2], 3);
        cast(&mut state, spell, &[]);
        for _ in 0..5 {
            let evidence = Target::Object(evidence);
            let action = match next(&mut state) {
                Decision::CastSpellOrPass { .. } => break,
                Decision::ChooseEffectOption { .. } => Action::ChooseEffectOption(1),
                Decision::ChooseEffectTargets { legal_targets, .. }
                    if legal_targets.contains(&evidence) =>
                {
                    Action::ChooseEffectTarget(evidence)
                }
                Decision::ChooseEffectTargets { .. } => Action::FinishEffectSelection,
                other => panic!("unexpected choice: {other:?}"),
            };
            act(&mut state, action);
        }
        assert_eq!(zone(&state, evidence), Zone::Exile);
        commandeered(&mut state, player, spell);
        resolves(&state, spell);
    }
}

#[cfg(feature = "popular-202612-fixtures")]
#[test]
fn issue1655_popular_a_spell_with_blight_can_be_commandeered() {
    for player in [P0, P1] {
        let mut state = main_phase_of(player);
        let elves = put(&mut state, player, "Llanowar Elves", Zone::Battlefield);
        let target = put(
            &mut state,
            player.opponent(),
            "Llanowar Elves",
            Zone::Battlefield,
        );
        let hex = put(&mut state, player, "Requiting Hex", Zone::Hand);
        pool(&mut state, player, &[ManaColor::B], 0);
        cast_paying(&mut state, hex, Some(Target::Object(target)), elves);
        commandeered(&mut state, player, hex);
        resolves(&state, hex);
    }
}

#[test]
fn mycosynth_lattice_makes_every_object_colorless() {
    let mut state = islands();
    let bolt = put(&mut state, P0, "Lightning Bolt", Zone::Hand);
    let elves = put(&mut state, P1, "Llanowar Elves", Zone::Battlefield);
    let buried = put(&mut state, P1, "Counterspell", Zone::Graveyard);
    let top = put(&mut state, P0, "Force of Will", Zone::Library);
    for object in [bolt, elves, buried, top] {
        assert_ne!(color(&state, object), 0);
    }
    let lattice = entered(&mut state, P0, LATTICE);
    for object in [bolt, elves, buried, top, lattice] {
        assert_eq!(
            color(&state, object),
            0,
            "{}",
            state.objects.get(object).name
        );
    }
    // Blue mana pays {R}; the spell is colorless too.
    pool(&mut state, P0, &[ManaColor::U], 0);
    cast(&mut state, bolt, &[Target::Player(P1)]);
    assert_eq!(zone(&state, bolt), Zone::Stack);
    assert_eq!(color(&state, bolt), 0);
    settled(&mut state);
    assert_eq!(state.players[1].life, 17);
}

#[test]
fn painters_servant_adds_its_color_only_after_mycosynth_lattice() {
    let mut state = islands();
    // An earlier Painter's Servant: the Lattice's later setting wins.
    let earlier = put(&mut state, P1, "Painter's Servant", Zone::Hand);
    event::propose_and_commit(
        &mut state,
        ProposedEvent::zone_change(earlier, Zone::Battlefield),
    );
    // White, blue, black, red, green: green.
    settle_picking(&mut state, 4);
    assert_eq!(
        state.objects.get(earlier).v4.chosen_color,
        Some(ManaColor::G)
    );
    let bolt = put(&mut state, P0, "Lightning Bolt", Zone::Hand);
    assert_ne!(color(&state, bolt) & mana_color_mask(ManaColor::G), 0);
    entered(&mut state, P0, LATTICE);
    assert_eq!(color(&state, bolt), 0);

    // A later one adds its color to everything (613.7).
    let painter = put(&mut state, P0, "Painter's Servant", Zone::Hand);
    pool(&mut state, P0, &[], 2);
    cast(&mut state, painter, &[]);
    // White, blue, black, red, green: blue.
    settle_picking(&mut state, 1);
    let blue = mana_color_mask(ManaColor::U);
    assert_eq!(color(&state, bolt), blue);
    assert_eq!(color(&state, painter), blue);
    assert_eq!(color(&state, earlier), blue);
}

/// Whether P0, holding no mana with Force of Will and Brainstorm in hand,
/// may cast Force of Will against P1's Lightning Bolt.
fn force_of_will_castable(lattice: bool) -> bool {
    let mut state = islands();
    if lattice {
        entered(&mut state, P1, LATTICE);
    }
    let force = put(&mut state, P0, "Force of Will", Zone::Hand);
    put(&mut state, P0, "Brainstorm", Zone::Hand);
    let bolt = put(&mut state, P1, "Lightning Bolt", Zone::Hand);
    opponents_main_phase(&mut state);
    pool(&mut state, P1, &[ManaColor::R], 0);
    cast(&mut state, bolt, &[Target::Player(P0)]);
    match next(&mut state) {
        Decision::CastSpellOrPass { player: P1, .. } => act(&mut state, Action::Pass),
        other => panic!("expected P1's priority, got {other:?}"),
    }
    let castable = castable(&mut state, force);
    assert_eq!(state.priority_player, P0);
    castable
}

#[test]
fn mycosynth_lattice_leaves_no_blue_card_for_force_of_will() {
    assert!(force_of_will_castable(false), "exiling Brainstorm");
    assert!(!force_of_will_castable(true), "Brainstorm is colorless");
}

// ---- Mycosynth Lattice: spending mana -------------------------------------------

#[test]
fn mycosynth_lattice_lets_any_mana_pay_a_colored_symbol() {
    // An Island taps for {R}: spells and abilities alike.
    let mut state = islands();
    let bolt = put(&mut state, P0, "Lightning Bolt", Zone::Hand);
    let lavamancer = put(&mut state, P0, "Grim Lavamancer", Zone::Battlefield);
    for _ in 0..2 {
        put(&mut state, P0, "Island", Zone::Graveyard);
    }
    put(&mut state, P0, "Island", Zone::Battlefield);
    put(&mut state, P0, "Island", Zone::Battlefield);
    assert!(!castable(&mut state, bolt));
    assert!(!activatable(&mut state, lavamancer, 0));
    // Either player's Lattice.
    entered(&mut state, P1, LATTICE);
    assert!(castable(&mut state, bolt));
    assert!(activatable(&mut state, lavamancer, 0));
    cast(&mut state, bolt, &[Target::Player(P1)]);
    settled(&mut state);
    assert_eq!(state.players[1].life, 17);
    act(&mut state, Action::ActivateAbility(lavamancer, 0));
    settle_with(&mut state, |_, decision| match decision {
        Decision::ChooseTargets { .. } => Action::ChooseTarget(Target::Player(P1)),
        other => first_answer(other),
    });
    assert_eq!(state.players[1].life, 15);

    // Floating colorless mana pays {U}.
    let mut state = islands();
    let recall = put(&mut state, P0, "Ancestral Recall", Zone::Hand);
    pool(&mut state, P0, &[], 1);
    assert!(!castable(&mut state, recall));
    entered(&mut state, P0, LATTICE);
    assert!(castable(&mut state, recall));
}

#[test]
fn mycosynth_lattice_still_asks_colorless_mana_for_a_colorless_symbol() {
    // Thought-Knot Seer costs {3}{C}.
    let mut state = islands();
    entered(&mut state, P0, LATTICE);
    let seer = put(&mut state, P0, "Thought-Knot Seer", Zone::Hand);
    for _ in 0..4 {
        put(&mut state, P0, "Island", Zone::Battlefield);
    }
    assert!(!castable(&mut state, seer), "blue mana isn't colorless");
    let tomb = put(&mut state, P0, "Ancient Tomb", Zone::Battlefield);
    next(&mut state);
    act(&mut state, Action::ActivateManaAbility(tomb));
    assert_eq!(state.players[0].mana_pool[ManaColor::C.pool_index()], 2);
    assert!(castable(&mut state, seer));
}

#[test]
fn mycosynth_lattice_keeps_restrictions_and_delve_rules() {
    // Mishra's Workshop's mana still pays only for artifact spells, and a
    // spell isn't a permanent.
    let mut state = islands();
    entered(&mut state, P0, LATTICE);
    let bolt = put(&mut state, P0, "Lightning Bolt", Zone::Hand);
    let ring = put(&mut state, P0, "Sol Ring", Zone::Hand);
    let workshop = put(&mut state, P0, "Mishra's Workshop", Zone::Battlefield);
    next(&mut state);
    act(&mut state, Action::ActivateManaAbility(workshop));
    assert_eq!(state.players[0].restricted_mana_pool.0.len(), 3);
    let (castable_spells, _, _) = priority(&mut state);
    assert!(!castable_spells.contains(&bolt));
    assert!(castable_spells.contains(&ring));

    // Delve pays only generic mana: Treasure Cruise's {U} needs mana, any
    // color of it.
    let mut state = islands();
    entered(&mut state, P0, LATTICE);
    let cruise = put(&mut state, P0, "Treasure Cruise", Zone::Hand);
    for _ in 0..8 {
        put(&mut state, P0, "Island", Zone::Graveyard);
    }
    assert!(!castable(&mut state, cruise));
    put(&mut state, P0, "Mountain", Zone::Battlefield);
    assert!(castable(&mut state, cruise));
}

// ---- Overencumbered ---------------------------------------------------------------

/// P0 casts Overencumbered at P1, who controls Gurmag Angler and `lands`
/// untapped Islands. Returns the Aura and the Angler.
fn encumbered(lands: usize) -> (GameState, ObjectId, ObjectId) {
    let mut state = islands();
    let angler = put(&mut state, P1, "Gurmag Angler", Zone::Battlefield);
    for _ in 0..lands {
        put(&mut state, P1, "Island", Zone::Battlefield);
    }
    let aura = put(&mut state, P0, OVERENCUMBERED, Zone::Hand);
    pool(&mut state, P0, &[ManaColor::W], 1);
    assert!(castable(&mut state, aura));
    act(&mut state, Action::CastSpell(aura));
    match next(&mut state) {
        Decision::ChooseTargets { legal_targets, .. } => {
            assert_eq!(legal_targets, vec![Target::Player(P1)], "enchant opponent");
        }
        other => panic!("expected targets, got {other:?}"),
    }
    act(&mut state, Action::ChooseTarget(Target::Player(P1)));
    settled(&mut state);
    (state, aura, angler)
}

/// Plays on to P1's declaration of attackers, answering the combat
/// trigger's choice (pay, or creatures can't attack) with `answer`.
/// Returns the creatures P1 may attack with.
fn p1_attackers(state: &mut GameState, answer: Option<u16>) -> Vec<ObjectId> {
    let mut asked = false;
    run_until(
        state,
        |state| state.active_player == P1 && state.step == Step::DeclareAttackers,
        |_, decision| match decision {
            Decision::ChooseEffectOption {
                player,
                option_count,
                ..
            } => {
                assert_eq!((*player, *option_count), (P1, 2), "pay or don't");
                asked = true;
                Some(Action::ChooseEffectOption(
                    answer.expect("no payment is offered"),
                ))
            }
            _ => None,
        },
    );
    assert_eq!(asked, answer.is_some());
    match next(state) {
        Decision::DeclareAttackers { player, eligible } => {
            assert_eq!(player, P1);
            eligible
        }
        other => panic!("expected attackers, got {other:?}"),
    }
}

#[test]
fn overencumbered_enchants_an_opponent_who_creates_a_clue_a_food_and_a_junk() {
    let (state, aura, _) = encumbered(0);
    assert_eq!(zone(&state, aura), Zone::Battlefield);
    assert_eq!(state.objects.get(aura).controller, P0);
    assert_eq!(enchanted(&state), vec![P1]);
    for name in TOKENS {
        let tokens = named(&state, P1, name);
        assert_eq!(tokens.len(), 1, "{name}");
        assert!(state.objects.get(tokens[0]).v4.is_token);
        assert!(has_type(&state, tokens[0], CardType::Artifact));
        assert!(named(&state, P0, name).is_empty(), "{name}");
    }
    let junk = named(&state, P1, JUNK)[0];
    assert!(engine::has_effective_subtype(&state, junk, Subtype::Junk));
    let copy = restored(&state);
    assert_eq!(state.state_hash(), copy.state_hash());
    assert_eq!(enchanted(&copy), vec![P1]);
}

#[test]
fn overencumbered_asks_its_player_to_pay_for_each_artifact_or_not_attack() {
    // Paid: {3} for the Clue, the Food and the Junk.
    let (mut state, _, angler) = encumbered(3);
    assert_eq!(p1_attackers(&mut state, Some(0)), vec![angler]);
    let islands_tapped = named(&state, P1, "Island")
        .into_iter()
        .filter(|&island| state.objects.get(island).tapped)
        .count();
    assert_eq!(islands_tapped, 3);

    // Declined: creatures can't attack this combat.
    let (mut state, aura, angler) = encumbered(3);
    let attacker = put(&mut state, P0, "Llanowar Elves", Zone::Battlefield);
    assert!(p1_attackers(&mut state, Some(1)).is_empty());
    assert!(named(&state, P1, "Island")
        .into_iter()
        .all(|island| !state.objects.get(island).tapped));
    let mut copy = restored(&state);
    assert_eq!(state.state_hash(), copy.state_hash());
    for continued in [&mut state, &mut copy] {
        assert!(matches!(
            next(continued),
            Decision::DeclareAttackers { eligible, .. } if eligible.is_empty()
        ));
        act(continued, Action::DeclareAttackers(Vec::new()));
        // The ban ends with the turn, and the trigger is only for the
        // enchanted player's turn.
        pass_until(continued, |state| {
            state.active_player == P0 && state.step == Step::DeclareAttackers
        });
        assert!(matches!(
            next(continued),
            Decision::DeclareAttackers { eligible, .. } if eligible == vec![attacker]
        ));
        assert!(read_state(continued).is_some_and(|s1f| s1f.attack_bans.is_empty()));
        assert_eq!(zone(continued, aura), Zone::Battlefield);
        assert_eq!(zone(continued, angler), Zone::Battlefield);
    }

    // Two Islands can't pay {3}: no choice, and no attack.
    let (mut state, _, _) = encumbered(2);
    assert!(p1_attackers(&mut state, None).is_empty());

    // No artifacts: {0} is paid.
    let (mut state, _, angler) = encumbered(0);
    for name in TOKENS {
        let token = named(&state, P1, name)[0];
        event::propose_and_commit(
            &mut state,
            ProposedEvent::zone_change(token, Zone::Graveyard),
        );
    }
    assert_eq!(p1_attackers(&mut state, None), vec![angler]);
}

#[test]
fn overencumbered_pays_255_with_adventurer_and_keeps_the_cubs_green() {
    let (mut state, aura, angler) = encumbered(0);
    opponents_main_phase(&mut state);
    let adventurer = put(
        &mut state,
        P1,
        "Undermountain Adventurer",
        Zone::Battlefield,
    );
    let cub = put(&mut state, P1, "Badgermole Cub", Zone::Battlefield);
    // The Aura already gave P1 three artifacts. Tapped Junk adds no actions.
    for _ in TOKENS.len()..255 {
        let junk = token(&mut state, P1, JUNK);
        state.objects.get_mut(junk).tapped = true;
    }
    pass_until(&mut state, |state| {
        state.step == Step::BeginCombat && !state.stack.is_empty()
    });
    let trigger = state.stack.last().unwrap();
    assert_eq!((trigger.source, trigger.controller), (aura, P0));
    assert!(state.players[P1.index()]
        .dungeon
        .completed_dungeons
        .is_empty());
    assert!(!state.objects.get(adventurer).tapped);

    // Float after the step change. Adding the Adventurer's GG and the Cub's G
    // to 253 before deducting the cost would overflow the green pool.
    pool(&mut state, P1, &[ManaColor::G; 253], 0);
    assert_eq!(
        settle(&mut state),
        Some(Decision::ChooseEffectOption {
            player: P1,
            source: aura,
            option_count: 2,
        })
    );
    let start = state.engine.event_history.len();
    act(&mut state, Action::ChooseEffectOption(0));
    settled(&mut state);
    assert_eq!(state.step, Step::BeginCombat);
    assert_eq!(state.players[P1.index()].mana_pool, [0, 0, 0, 0, 1, 0]);
    assert!(state.objects.get(adventurer).tapped);
    assert!(!state.objects.get(cub).tapped);
    let payment = state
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
    assert_eq!(
        payment,
        [
            CommittedEvent::Tap { object: adventurer },
            CommittedEvent::ManaAdded {
                player: P1,
                colors: vec![ManaColor::G; 2]
            },
            CommittedEvent::ManaAdded {
                player: P1,
                colors: vec![ManaColor::G]
            },
        ]
    );
    let eligible = p1_attackers(&mut state, None);
    assert!(eligible.contains(&angler) && eligible.contains(&cub));
    assert!(!eligible.contains(&adventurer));
}

#[test]
fn overencumbered_goes_to_the_graveyard_once_it_enchants_its_controller() {
    let (mut state, aura, _) = encumbered(0);
    give_control(&mut state, aura, P1);
    mtg_kernel::trigger::sba_fixed_point(&mut state);
    assert_eq!(zone(&state, aura), Zone::Graveyard, "704.5m");
    // The record is dropped as the next turn begins.
    pass_until(&mut state, |state| state.active_player == P1);
    assert!(enchanted(&state).is_empty());
}

#[test]
fn overencumbered_put_onto_the_battlefield_enchants_its_controllers_opponent() {
    // Show and Tell offers it (303.4f): P1 puts it onto the battlefield.
    let mut state = islands();
    let show = put(&mut state, P0, "Show and Tell", Zone::Hand);
    let aura = put(&mut state, P1, OVERENCUMBERED, Zone::Hand);
    pool(&mut state, P0, &[ManaColor::U], 2);
    cast(&mut state, show, &[]);
    settle_with(&mut state, |_, decision| match decision {
        Decision::ChooseEffectTargets {
            player: P1,
            legal_targets,
            selected_count: 0,
            ..
        } => {
            assert_eq!(legal_targets, vec![Target::Object(aura)]);
            Action::ChooseEffectTarget(Target::Object(aura))
        }
        other => first_answer(other),
    });
    assert_eq!(zone(&state, aura), Zone::Battlefield);
    assert_eq!(state.objects.get(aura).controller, P1);
    assert_eq!(enchanted(&state), vec![P0]);
    for name in TOKENS {
        assert_eq!(named(&state, P0, name).len(), 1, "{name}");
    }

    // Replenish returns it with the other enchantments.
    let mut state = islands();
    let replenish = put(&mut state, P0, "Replenish", Zone::Hand);
    let aura = put(&mut state, P0, OVERENCUMBERED, Zone::Graveyard);
    pool(&mut state, P0, &[ManaColor::W], 3);
    cast(&mut state, replenish, &[]);
    settle_with(&mut state, |_, decision| first_answer(decision));
    assert_eq!(zone(&state, aura), Zone::Battlefield);
    assert_eq!(enchanted(&state), vec![P1]);
    for name in TOKENS {
        assert_eq!(named(&state, P1, name).len(), 1, "{name}");
    }
}

// ---- Junk token -------------------------------------------------------------------

#[test]
fn the_junk_token_exiles_the_top_card_to_play_this_turn_as_a_sorcery() {
    let mut state = islands();
    let junk = token(&mut state, P0, JUNK);
    let bolt = put(&mut state, P0, "Lightning Bolt", Zone::Library);
    assert_eq!(state.players[0].library[0], bolt);
    // Not while a spell is on the stack.
    let other = put(&mut state, P0, "Lightning Bolt", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::R], 0);
    cast(&mut state, other, &[Target::Player(P1)]);
    assert!(!activatable(&mut state, junk, 0));
    settled(&mut state);
    activate(&mut state, junk, 0, &[]);
    settled(&mut state);
    assert!(named(&state, P0, JUNK).is_empty(), "sacrificed");
    assert_eq!(zone(&state, bolt), Zone::Exile);
    assert!(!castable(&mut state, bolt), "its cost still applies");
    pool(&mut state, P0, &[ManaColor::R], 0);
    cast(&mut state, bolt, &[Target::Player(P1)]);
    settled(&mut state);
    assert_eq!(state.players[1].life, 14);

    // A land is played with the turn's land drop.
    let mut state = islands();
    let junk = token(&mut state, P0, JUNK);
    let top = state.players[0].library[0];
    activate(&mut state, junk, 0, &[]);
    settled(&mut state);
    assert_eq!(zone(&state, top), Zone::Exile);
    assert!(priority(&mut state).2.contains(&top));
    act(&mut state, Action::PlayLand(top));
    assert_eq!(zone(&state, top), Zone::Battlefield);

    // Not on an opponent's turn, and the permission ends with the turn.
    let mut state = islands();
    let junk = token(&mut state, P0, JUNK);
    let bolt = put(&mut state, P0, "Lightning Bolt", Zone::Library);
    activate(&mut state, junk, 0, &[]);
    settled(&mut state);
    assert_eq!(zone(&state, bolt), Zone::Exile);
    let second = token(&mut state, P0, JUNK);
    pass_until(&mut state, |state| {
        state.active_player == P1 && state.step == Step::Main1 && state.priority_player == P0
    });
    pool(&mut state, P0, &[ManaColor::R], 0);
    let (castable_spells, abilities, _) = priority(&mut state);
    assert!(!castable_spells.contains(&bolt));
    assert!(!abilities.contains(&(second, 0)));
    assert_eq!(zone(&state, bolt), Zone::Exile);
}
