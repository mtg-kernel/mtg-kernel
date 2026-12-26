//! Vintage sideboard wave S1j: native rules tests for Archon of Absolution,
//! which completes Mono-White Initiative.
#![cfg(feature = "eternal-fixtures")]

use mtg_kernel::attack_target_v1::attacked_planeswalker;
use mtg_kernel::card_def::{
    card_id_by_name, CardCapability, CardDef, CardType, Keywords, Subtype, CARD_DEFS,
};
use mtg_kernel::engine::{self, Action, Decision};
use mtg_kernel::eternal_cube_c9c_v1::NissaAnimatedLandV1;
use mtg_kernel::event::{self, CommittedEvent, ProposedEvent};
use mtg_kernel::ids::{ObjectId, PlayerId};
use mtg_kernel::mana::ManaColor;
use mtg_kernel::policy_surface_v5::{PolicyActionV5, PolicyDecisionV5, PolicySurfaceV5};
use mtg_kernel::rl::policy_legal_action_candidates_v5;
use mtg_kernel::state::{
    GameObject, GameState, GoadStateV4, ObjectLinkV4, ObjectStateV4, Step, Target, Zone,
};

const P0: PlayerId = PlayerId::P0;
const P1: PlayerId = PlayerId::P1;

const ARCHON: &str = "Archon of Absolution";
const ANGLER: &str = "Gurmag Angler";
const ELVES: &str = "Llanowar Elves";
/// A vigilant creature with "{T}: Add {G}{G}".
const ADVENTURER: &str = "Undermountain Adventurer";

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
        0x5331_4a00_0001,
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

/// A permanent that entered from `player`'s hand, so it has a timestamp.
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
    crate::issue_v1::step(state, action.clone())
        .unwrap_or_else(|error| panic!("{action:?}: {error}"));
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
    panic!("the stack never settled");
}

fn settled(state: &mut GameState) {
    if let Some(other) = settle(state) {
        panic!("unexpected choice: {other:?}");
    }
}

fn restored(state: &GameState) -> GameState {
    serde_json::from_slice(&serde_json::to_vec(state).unwrap()).unwrap()
}

/// Passes priority until `player`'s declaration of attackers, declaring no
/// attackers or blockers on the way, and returns the creatures they may
/// attack with.
fn attackers_of(state: &mut GameState, player: PlayerId) -> Vec<ObjectId> {
    for _ in 0..400 {
        let decision = next(state);
        match decision {
            Decision::DeclareAttackers {
                player: declaring,
                eligible,
            } if declaring == player => return eligible,
            Decision::CastSpellOrPass { .. } => act(state, Action::Pass),
            Decision::DeclareAttackers { .. } => act(state, Action::DeclareAttackers(Vec::new())),
            Decision::DeclareBlockers { .. } => act(state, Action::DeclareBlockers(Vec::new())),
            Decision::OrderTriggers { pending, .. } => {
                act(state, Action::OrderTriggers((0..pending.len()).collect()))
            }
            other => panic!("unexpected choice: {other:?}"),
        }
    }
    panic!("{player:?} never declared attackers");
}

/// P0's first declaration of attackers. P0 has `forests` Forests and the
/// named creatures, which can attack, and P1 has `archons` Archons of
/// Absolution.
fn declaration(forests: usize, creatures: &[&str], archons: usize) -> (GameState, Vec<ObjectId>) {
    let mut state = islands();
    for _ in 0..forests {
        put(&mut state, P0, "Forest", Zone::Battlefield);
    }
    let creatures: Vec<ObjectId> = creatures
        .iter()
        .map(|name| put(&mut state, P0, name, Zone::Battlefield))
        .collect();
    for _ in 0..archons {
        put(&mut state, P1, ARCHON, Zone::Battlefield);
    }
    assert_eq!(attackers_of(&mut state, P0), creatures);
    (state, creatures)
}

/// `attackers` declared on a copy of `state`, or the engine's refusal.
fn declare(state: &GameState, attackers: &[ObjectId]) -> Result<GameState, String> {
    let mut declared = state.clone();
    crate::issue_v1::step(&mut declared, Action::DeclareAttackers(attackers.to_vec()))?;
    Ok(declared)
}

/// The permanents named `name` that `player` controls, tapped.
fn tapped(state: &GameState, player: PlayerId, name: &str) -> usize {
    state.players[player.index()]
        .battlefield
        .iter()
        .filter(|&&object| {
            let live = state.objects.get(object);
            live.tapped && CARD_DEFS[live.card_def as usize].name == name
        })
        .count()
}

// ---- Characteristics -----------------------------------------------------------------

#[test]
fn archon_of_absolution_is_full_with_its_printed_characteristics() {
    let archon = def(ARCHON);
    assert_eq!(archon.capability, CardCapability::Full);
    assert!(!archon.is_token);
    assert_eq!(archon.types, &[CardType::Creature][..]);
    assert_eq!((archon.mana_value, archon.colors), (4, &[ManaColor::W][..]));
    assert_eq!((archon.power, archon.toughness), (Some(3), Some(2)));
    assert_eq!(archon.subtypes, &[Subtype::Archon][..]);
    assert!(archon.keywords.has(Keywords::FLYING));
}

#[test]
fn archon_of_absolution_has_protection_from_white() {
    let mut state = islands();
    let archon = put(&mut state, P1, ARCHON, Zone::Battlefield);
    let inspector = put(&mut state, P1, "Thraben Inspector", Zone::Battlefield);
    // Swords to Plowshares is white: the Archon isn't a legal target.
    let swords = put(&mut state, P0, "Swords to Plowshares", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::W], 0);
    act(&mut state, Action::CastSpell(swords));
    match next(&mut state) {
        Decision::ChooseTargets { legal_targets, .. } => {
            assert!(legal_targets.contains(&Target::Object(inspector)));
            assert!(!legal_targets.contains(&Target::Object(archon)));
        }
        other => panic!("expected targets, got {other:?}"),
    }
    // Lightning Bolt is red: it can target the Archon.
    let mut state = islands();
    let archon = put(&mut state, P1, ARCHON, Zone::Battlefield);
    let bolt = put(&mut state, P0, "Lightning Bolt", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::R], 0);
    act(&mut state, Action::CastSpell(bolt));
    match next(&mut state) {
        Decision::ChooseTargets { legal_targets, .. } => {
            assert!(legal_targets.contains(&Target::Object(archon)));
        }
        other => panic!("expected targets, got {other:?}"),
    }
}

// ---- The cost to attack --------------------------------------------------------------

#[test]
fn each_attacker_costs_one_for_each_archon_its_defender_controls() {
    // {1} for each attacker: two Forests pay for two of three.
    let (state, angler) = declaration(2, &[ANGLER, ANGLER, ANGLER], 1);
    assert!(declare(&state, &angler).is_err());
    let paid = declare(&state, &angler[..2]).unwrap();
    assert_eq!(paid.engine.combat.attackers, angler[..2].to_vec());
    assert_eq!(tapped(&paid, P0, "Forest"), 2);
    let copy = restored(&paid);
    assert_eq!(paid.state_hash(), copy.state_hash());
    let paid = declare(&state, &angler[2..]).unwrap();
    assert_eq!(tapped(&paid, P0, "Forest"), 1);
    // Two Archons: {2} for each attacker.
    let (state, angler) = declaration(3, &[ANGLER, ANGLER], 2);
    assert!(declare(&state, &angler).is_err());
    let paid = declare(&state, &angler[..1]).unwrap();
    assert_eq!(tapped(&paid, P0, "Forest"), 2);
    // No attackers cost nothing.
    let none = declare(&state, &[]).unwrap();
    assert!(none.engine.combat.attackers.is_empty());
    assert_eq!(tapped(&none, P0, "Forest"), 0);
}

#[test]
fn attacking_taps_a_creature_before_the_cost_is_paid() {
    // An attacking Llanowar Elves is tapped by its attack, so it can't pay
    // its own {1}.
    let (state, elves) = declaration(0, &[ELVES], 1);
    assert!(declare(&state, &elves).is_err());
    // A Forest can, and the Elves stay tapped from attacking.
    let (state, elves) = declaration(1, &[ELVES], 1);
    let paid = declare(&state, &elves).unwrap();
    assert_eq!(tapped(&paid, P0, "Forest"), 1);
    assert!(paid.objects.get(elves[0]).tapped);
    // Elves that stay home pay for another attacker.
    let (state, creatures) = declaration(0, &[ELVES, ANGLER], 1);
    assert!(declare(&state, &creatures).is_err());
    let paid = declare(&state, &creatures[1..]).unwrap();
    assert!(paid.objects.get(creatures[0]).tapped, "the Elves paid");
    // A vigilant attacker isn't tapped by attacking, so it can pay.
    let (state, adventurer) = declaration(0, &[ADVENTURER], 1);
    let paid = declare(&state, &adventurer).unwrap();
    assert_eq!(paid.engine.combat.attackers, adventurer);
    assert!(paid.objects.get(adventurer[0]).tapped, "tapped for mana");
}

#[test]
fn only_an_archon_the_defender_controls_with_its_abilities_taxes_attacks() {
    // The active player's own Archon costs them nothing.
    let mut state = islands();
    let angler = put(&mut state, P0, ANGLER, Zone::Battlefield);
    let own = put(&mut state, P0, ARCHON, Zone::Battlefield);
    assert_eq!(attackers_of(&mut state, P0), vec![angler, own]);
    assert!(declare(&state, &[angler, own]).is_ok());

    // An Archon that left the battlefield costs nothing.
    let (mut state, angler) = declaration(0, &[ANGLER], 1);
    assert!(declare(&state, &angler).is_err());
    let archon = state.players[1].battlefield[0];
    event::propose_and_commit(
        &mut state,
        ProposedEvent::zone_change(archon, Zone::Graveyard),
    );
    assert!(declare(&state, &angler).is_ok());

    // Dress Down: creatures lose all abilities, the Archon's cost too.
    let mut state = islands();
    let angler = put(&mut state, P0, ANGLER, Zone::Battlefield);
    put(&mut state, P1, ARCHON, Zone::Battlefield);
    entered(&mut state, P0, "Dress Down");
    assert_eq!(attackers_of(&mut state, P0), vec![angler]);
    assert!(declare(&state, &[angler]).is_ok());
}

#[test]
fn a_phyrexian_metamorph_copying_an_archon_taxes_attacks_too() {
    let mut state = islands();
    let archon = put(&mut state, P0, ARCHON, Zone::Battlefield);
    // P1 casts the Metamorph on its own turn, copying P0's Archon.
    state.active_player = P1;
    state.priority_player = P1;
    let metamorph = put(&mut state, P1, "Phyrexian Metamorph", Zone::Hand);
    pool(&mut state, P1, &[ManaColor::U], 3);
    act(&mut state, Action::CastSpell(metamorph));
    match settle(&mut state) {
        Some(Decision::ChooseEffectTargets { legal_targets, .. })
            if legal_targets.contains(&Target::Object(archon)) => {}
        other => panic!("expected the copy choice, got {other:?}"),
    }
    act(
        &mut state,
        Action::ChooseEffectTarget(Target::Object(archon)),
    );
    settled(&mut state);
    assert_eq!(state.objects.get(metamorph).card_def, id(ARCHON));
    // P0's attack next turn costs {1}.
    put(&mut state, P0, "Forest", Zone::Battlefield);
    let attackers = attackers_of(&mut state, P0);
    assert_eq!(attackers, vec![archon]);
    let paid = declare(&state, &attackers).unwrap();
    assert_eq!(tapped(&paid, P0, "Forest"), 1);
}

#[test]
fn no_creature_is_required_to_attack_while_attacks_have_a_cost() {
    // A goaded creature must attack if able...
    let goaded = |state: &mut GameState, creature: ObjectId| {
        let expires_at_turn = state.turn + 2;
        state.objects.get_mut(creature).v4.goaded_by = vec![GoadStateV4 {
            player: P1,
            expires_at_turn,
        }];
    };
    let mut state = islands();
    let angler = put(&mut state, P0, ANGLER, Zone::Battlefield);
    goaded(&mut state, angler);
    assert_eq!(attackers_of(&mut state, P0), vec![angler]);
    assert!(declare(&state, &[]).is_err(), "goad requires the attack");
    // ...unless attacking has a cost: then it may stay home, and with no
    // mana to pay it does.
    let mut state = islands();
    let angler = put(&mut state, P0, ANGLER, Zone::Battlefield);
    put(&mut state, P1, ARCHON, Zone::Battlefield);
    goaded(&mut state, angler);
    assert_eq!(attackers_of(&mut state, P0), vec![angler]);
    assert!(declare(&state, &[angler]).is_err());
    assert!(declare(&state, &[]).is_ok());
    put(&mut state, P0, "Forest", Zone::Battlefield);
    assert!(declare(&state, &[]).is_ok());
    assert!(declare(&state, &[angler]).is_ok());
}

// ---- Consumers -------------------------------------------------------------------------

/// Every subset of `creatures`, by bit mask.
fn subsets(creatures: &[ObjectId]) -> impl Iterator<Item = Vec<ObjectId>> + '_ {
    (0..1usize << creatures.len()).map(move |mask| {
        creatures
            .iter()
            .enumerate()
            .filter(|(index, _)| mask & (1 << index) != 0)
            .map(|(_, &creature)| creature)
            .collect()
    })
}

/// Walks every path of the policy surface's attacker scan from `state`,
/// checking that each step offers exactly the answers that keep a
/// declaration the engine accepts, and that each path's last answer commits
/// the declaration it chose. Collects the declarations committed.
fn walk_scan(
    state: &GameState,
    surface: &PolicySurfaceV5,
    legal: &[Vec<ObjectId>],
    chosen: Vec<ObjectId>,
    candidates: &[ObjectId],
    committed: &mut Vec<Vec<ObjectId>>,
) {
    if state.engine.combat.attackers_declared {
        assert_eq!(state.engine.combat.attackers, chosen);
        committed.push(chosen);
        return;
    }
    let mut state = state.clone();
    let mut surface = surface.clone();
    let decision = surface.next_decision(&mut state).unwrap();
    let PolicyDecisionV5::AttackerInclusion { attacker, .. } = decision else {
        panic!("the scan ended without a declaration: {decision:?}");
    };
    let cursor = candidates
        .iter()
        .position(|&candidate| candidate == attacker)
        .unwrap();
    let offered: Vec<bool> = policy_legal_action_candidates_v5(&decision, &surface, &state)
        .unwrap()
        .into_iter()
        .map(|candidate| match candidate.policy_action {
            PolicyActionV5::ChooseAttackerInclusion { include, .. } => include,
            other => panic!("unexpected scan action {other:?}"),
        })
        .collect();
    let decided = &candidates[..cursor];
    let expected: Vec<bool> = [false, true]
        .into_iter()
        .filter(|&include| {
            legal.iter().any(|declaration| {
                decided
                    .iter()
                    .all(|creature| declaration.contains(creature) == chosen.contains(creature))
                    && declaration.contains(&attacker) == include
            })
        })
        .collect();
    assert_eq!(offered, expected, "chosen {chosen:?}, at {attacker:?}");
    for include in offered {
        let mut next_state = state.clone();
        let mut next_surface = surface.clone();
        next_surface
            .apply(
                &mut next_state,
                PolicyActionV5::ChooseAttackerInclusion {
                    actor: state.active_player,
                    attacker,
                    include,
                },
            )
            .unwrap();
        let mut next_chosen = chosen.clone();
        if include {
            next_chosen.push(attacker);
        }
        walk_scan(
            &next_state,
            &next_surface,
            legal,
            next_chosen,
            candidates,
            committed,
        );
    }
}

#[test]
fn the_attacker_scan_offers_exactly_the_answers_that_keep_a_payable_declaration() {
    // One Forest, the Elves and two Anglers against one Archon: the
    // payable declarations are the empty one, the Elves alone (the Forest
    // pays), either Angler alone, and both Anglers (the Forest and the
    // Elves, which stay home, pay). A declaration with the Elves and an
    // Angler costs {2} with only the Forest untapped.
    let (state, creatures) = declaration(1, &[ELVES, ANGLER, ANGLER], 1);
    let legal: Vec<Vec<ObjectId>> = subsets(&creatures)
        .filter(|declaration| declare(&state, declaration).is_ok())
        .collect();
    let [elves, first, second] = creatures[..] else {
        unreachable!()
    };
    let mut expected = vec![
        vec![],
        vec![elves],
        vec![first],
        vec![second],
        vec![first, second],
    ];
    expected.sort();
    let mut sorted = legal.clone();
    sorted.sort();
    assert_eq!(sorted, expected);
    let mut committed = Vec::new();
    walk_scan(
        &state,
        &PolicySurfaceV5::new(),
        &legal,
        Vec::new(),
        &creatures,
        &mut committed,
    );
    committed.sort();
    assert_eq!(committed, expected, "every payable declaration, once");
}

// ---- Issue 1521: an Aura's mana pays the cost to attack ------------------------------

const GROWTH: &str = "Wild Growth";

/// `player`'s first declaration of attackers, with `anglers` Gurmag Anglers
/// that can attack into one Archon of Absolution. The player's lands are a
/// Forest, which carries Wild Growth if `growth`, and then `bare` more
/// Forests. Returns the first Forest and the Anglers.
fn growth_attack(
    player: PlayerId,
    growth: bool,
    bare: usize,
    anglers: usize,
) -> (GameState, ObjectId, Vec<ObjectId>) {
    let mut state = islands();
    state.active_player = player;
    state.priority_player = player;
    let forest = put(&mut state, player, "Forest", Zone::Battlefield);
    if growth {
        // The Aura is cast, so its attachment is the engine's own.
        let aura = put(&mut state, player, GROWTH, Zone::Hand);
        pool(&mut state, player, &[ManaColor::G], 0);
        act(&mut state, Action::CastSpell(aura));
        match next(&mut state) {
            Decision::ChooseTargets { legal_targets, .. } => {
                assert!(legal_targets.contains(&Target::Object(forest)));
            }
            other => panic!("expected targets, got {other:?}"),
        }
        act(&mut state, Action::ChooseTarget(Target::Object(forest)));
        settled(&mut state);
        let link = state.objects.get(aura).v4.attached_to;
        assert_eq!(link.map(|link| link.object), Some(forest));
    }
    for _ in 0..bare {
        put(&mut state, player, "Forest", Zone::Battlefield);
    }
    let anglers: Vec<ObjectId> = (0..anglers)
        .map(|_| put(&mut state, player, ANGLER, Zone::Battlefield))
        .collect();
    put(&mut state, player.opponent(), ARCHON, Zone::Battlefield);
    assert_eq!(attackers_of(&mut state, player), anglers);
    assert_eq!(tapped(&state, player, "Forest"), 0);
    assert_eq!(state.players[player.index()].mana_pool, [0; 6]);
    (state, forest, anglers)
}

/// `state` as it is and as it reloads from a save.
fn live_and_reloaded(state: &GameState) -> [GameState; 2] {
    let copy = restored(state);
    assert_eq!(copy.state_hash(), state.state_hash());
    [state.clone(), copy]
}

/// Checks a declaration of `attackers` as `check_payment` does: each of
/// `lands` is tapped once for {G}, with Wild Growth's {G} after `forest`'s,
/// and `left` green mana remains.
fn check_attack(
    before: &GameState,
    paid: &GameState,
    attackers: &[ObjectId],
    lands: &[ObjectId],
    forest: ObjectId,
    left: usize,
) {
    let taps: Vec<_> = lands
        .iter()
        .map(|&land| {
            (
                land,
                vec![vec![ManaColor::G]; 1 + usize::from(land == forest)],
            )
        })
        .collect();
    check_payment(before, paid, attackers, &taps, &vec![ManaColor::G; left]);
}

/// Checks a declaration of `attackers` committed from `before`: exactly
/// those creatures attack, then each source in `taps` is tapped once and
/// adds those groups of mana, and exactly the mana `left` remains.
fn check_payment(
    before: &GameState,
    paid: &GameState,
    attackers: &[ObjectId],
    taps: &[(ObjectId, Vec<Vec<ManaColor>>)],
    left: &[ManaColor],
) {
    let player = before.active_player;
    assert!(paid.engine.halted.is_none());
    assert!(paid.engine.combat.attackers_declared);
    assert_eq!(paid.engine.combat.attackers, attackers);
    let mut expected: Vec<CommittedEvent> = attackers
        .iter()
        .map(|&object| CommittedEvent::Tap { object })
        .collect();
    for (object, made) in taps {
        expected.push(CommittedEvent::Tap { object: *object });
        for colors in made {
            let colors = colors.clone();
            expected.push(CommittedEvent::ManaAdded { player, colors });
        }
    }
    let start = before.engine.event_history.len();
    let events: Vec<CommittedEvent> = paid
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
        .collect();
    assert_eq!(events, expected, "attackers {attackers:?}");
    for &object in &paid.players[player.index()].battlefield {
        assert_eq!(
            paid.objects.get(object).tapped,
            attackers.contains(&object) || taps.iter().any(|(tapped, _)| *tapped == object),
            "attackers {attackers:?}, at {object:?}"
        );
    }
    let mut pool = [0; 6];
    for color in left {
        pool[color.pool_index()] += 1;
    }
    assert_eq!(paid.players[player.index()].mana_pool, pool);
    assert_eq!(restored(paid).state_hash(), paid.state_hash());
}

/// Declares `attackers` by answering the policy surface's attacker scan,
/// each answer taken from the menu that step offers.
fn declare_by_scan(state: &GameState, attackers: &[ObjectId]) -> GameState {
    let mut state = state.clone();
    let mut surface = PolicySurfaceV5::new();
    while !state.engine.combat.attackers_declared {
        let decision = surface.next_decision(&mut state).unwrap();
        let PolicyDecisionV5::AttackerInclusion {
            player, attacker, ..
        } = decision
        else {
            panic!("the scan ended without a declaration: {decision:?}");
        };
        assert_eq!(player, state.active_player);
        let answer = PolicyActionV5::ChooseAttackerInclusion {
            actor: player,
            attacker,
            include: attackers.contains(&attacker),
        };
        let offered = policy_legal_action_candidates_v5(&decision, &surface, &state)
            .unwrap()
            .into_iter()
            .any(|candidate| candidate.policy_action == answer);
        assert!(offered, "the menu leaves out {answer:?}");
        surface.apply(&mut state, answer).unwrap();
    }
    state
}

/// The engine accepts exactly the declarations in `legal`, each step of the
/// scan offers exactly the answers one of them keeps, and the scan commits
/// each of them once.
fn check_scan(state: &GameState, creatures: &[ObjectId], mut legal: Vec<Vec<ObjectId>>) {
    legal.sort();
    let mut accepted: Vec<Vec<ObjectId>> = subsets(creatures)
        .filter(|declaration| declare(state, declaration).is_ok())
        .collect();
    accepted.sort();
    assert_eq!(accepted, legal);
    let mut committed = Vec::new();
    walk_scan(
        state,
        &PolicySurfaceV5::new(),
        &legal,
        Vec::new(),
        creatures,
        &mut committed,
    );
    committed.sort();
    assert_eq!(committed, legal, "every payable declaration, once");
}

#[test]
fn issue1521_no_attacker_or_one_attacker_leaves_the_mana_it_does_not_owe() {
    for player in [P0, P1] {
        let (state, forest, anglers) = growth_attack(player, true, 0, 2);
        for state in live_and_reloaded(&state) {
            // No attacker costs nothing: the Forest stays untapped.
            for paid in [declare(&state, &[]).unwrap(), declare_by_scan(&state, &[])] {
                check_attack(&state, &paid, &[], &[], forest, 0);
            }
            // One attacker costs {1} of the two mana the Forest's tap makes.
            for &angler in &anglers {
                let alone = [angler];
                for paid in [
                    declare(&state, &alone).unwrap(),
                    declare_by_scan(&state, &alone),
                ] {
                    check_attack(&state, &paid, &alone, &[forest], forest, 1);
                }
            }
        }
    }
}

#[test]
fn issue1521_one_forest_with_wild_growth_pays_for_both_attackers() {
    for player in [P0, P1] {
        let (state, forest, anglers) = growth_attack(player, true, 0, 2);
        for state in live_and_reloaded(&state) {
            let paid = declare(&state, &anglers).unwrap();
            check_attack(&state, &paid, &anglers, &[forest], forest, 0);
        }
    }
}

#[test]
fn issue1521_the_attacker_scan_offers_all_four_attacks() {
    for player in [P0, P1] {
        let (state, forest, anglers) = growth_attack(player, true, 0, 2);
        let [first, second] = anglers[..] else {
            unreachable!()
        };
        for state in live_and_reloaded(&state) {
            let paid = declare_by_scan(&state, &anglers);
            check_attack(&state, &paid, &anglers, &[forest], forest, 0);
            let legal = vec![vec![], vec![first], vec![second], vec![first, second]];
            check_scan(&state, &anglers, legal);
        }
    }
}

#[test]
fn issue1521_wild_growth_adds_only_one_mana_to_the_payment() {
    // Three attackers cost {3}, and the one Forest's tap makes two mana.
    for player in [P0, P1] {
        let (state, _, anglers) = growth_attack(player, true, 0, 3);
        for state in live_and_reloaded(&state) {
            assert!(declare(&state, &anglers).is_err());
            let legal = subsets(&anglers)
                .filter(|declaration| declaration.len() <= 2)
                .collect();
            check_scan(&state, &anglers, legal);
        }
    }
}

#[test]
fn issue1521_a_bare_forest_still_refuses_the_pair() {
    for player in [P0, P1] {
        let (state, _, anglers) = growth_attack(player, false, 0, 2);
        let [first, second] = anglers[..] else {
            unreachable!()
        };
        for state in live_and_reloaded(&state) {
            assert!(declare(&state, &anglers).is_err());
            check_scan(&state, &anglers, vec![vec![], vec![first], vec![second]]);
        }
    }
}

#[test]
fn issue1521_two_forests_keep_the_payment_they_had() {
    // The ordinary plan already pays {2} with both Forests, so it stays,
    // and Wild Growth's mana is left over.
    for player in [P0, P1] {
        let (state, forest, anglers) = growth_attack(player, true, 1, 2);
        let lands: Vec<ObjectId> = state.players[player.index()]
            .battlefield
            .iter()
            .copied()
            .filter(|&object| state.objects.get(object).card_def == id("Forest"))
            .collect();
        assert_eq!((lands.len(), lands[0]), (2, forest));
        for state in live_and_reloaded(&state) {
            for paid in [
                declare(&state, &anglers).unwrap(),
                declare_by_scan(&state, &anglers),
            ] {
                check_attack(&state, &paid, &anglers, &lands, forest, 1);
            }
        }
    }
}

/// Attaches a new Aura of `player`'s to `land`, with `color` chosen for a
/// Utopia Sprawl.
fn attach(
    state: &mut GameState,
    player: PlayerId,
    name: &str,
    land: ObjectId,
    color: Option<ManaColor>,
) {
    let aura = put(state, player, name, Zone::Battlefield);
    let link = ObjectLinkV4 {
        object: land,
        zone_change_count: state.objects.get(land).zone_change_count,
    };
    let live = &mut state.objects.get_mut(aura).v4;
    live.attached_to = Some(link);
    live.chosen_color = color;
    state.objects.get_mut(land).attachments.push(aura);
}

/// `player`'s first declaration of attackers into `archons` Archons of
/// Absolution, with the permanents `build` makes and then `anglers` Gurmag
/// Anglers. Returns what `build` returned and every creature able to attack.
fn attack_with<T>(
    player: PlayerId,
    archons: usize,
    anglers: usize,
    build: impl FnOnce(&mut GameState) -> T,
) -> (GameState, T, Vec<ObjectId>) {
    let mut state = islands();
    state.active_player = player;
    state.priority_player = player;
    let built = build(&mut state);
    for _ in 0..anglers {
        put(&mut state, player, ANGLER, Zone::Battlefield);
    }
    for _ in 0..archons {
        put(&mut state, player.opponent(), ARCHON, Zone::Battlefield);
    }
    let creatures = attackers_of(&mut state, player);
    assert_eq!(state.players[player.index()].mana_pool, [0; 6]);
    (state, built, creatures)
}

/// The declarations of at most `most` of `creatures`.
fn up_to(creatures: &[ObjectId], most: usize) -> Vec<Vec<ObjectId>> {
    subsets(creatures)
        .filter(|declaration| declaration.len() <= most)
        .collect()
}

#[test]
fn issue1521_utopia_sprawl_pays_with_the_color_it_adds() {
    use ManaColor::{B, G, R};
    for player in [P0, P1] {
        for color in [G, B, R] {
            let (state, forest, anglers) = attack_with(player, 1, 2, |state| {
                let forest = put(state, player, "Forest", Zone::Battlefield);
                attach(state, player, "Utopia Sprawl", forest, Some(color));
                forest
            });
            let taps = [(forest, vec![vec![G], vec![color]])];
            for state in live_and_reloaded(&state) {
                let alone = &anglers[..1];
                let paid = declare(&state, alone).unwrap();
                check_payment(&state, &paid, alone, &taps, &[color]);
                let paid = declare(&state, &anglers).unwrap();
                check_payment(&state, &paid, &anglers, &taps, &[]);
                check_scan(&state, &anglers, up_to(&anglers, 2));
            }
        }
    }
}

#[test]
fn issue1521_two_bonuses_on_one_forest_are_each_counted_once() {
    use ManaColor::{B, G};
    for player in [P0, P1] {
        // Wild Growth and a black Utopia Sprawl: three mana from one tap.
        let (state, forest, anglers) = attack_with(player, 1, 4, |state| {
            let forest = put(state, player, "Forest", Zone::Battlefield);
            attach(state, player, "Utopia Sprawl", forest, Some(B));
            attach(state, player, GROWTH, forest, None);
            forest
        });
        let taps = [(forest, vec![vec![G], vec![G], vec![B]])];
        for state in live_and_reloaded(&state) {
            // Two attackers: the black mana pays before the second green.
            let paid = declare(&state, &anglers[..2]).unwrap();
            check_payment(&state, &paid, &anglers[..2], &taps, &[G]);
            let paid = declare_by_scan(&state, &anglers[1..]);
            check_payment(&state, &paid, &anglers[1..], &taps, &[]);
            assert!(declare(&state, &anglers).is_err());
            check_scan(&state, &anglers, up_to(&anglers, 3));
        }
    }
}

#[test]
fn issue1521_nissa_pays_with_and_without_an_aura_on_the_forest() {
    use ManaColor::G;
    for player in [P0, P1] {
        for growths in [0, 1] {
            let (state, forest, anglers) = attack_with(player, 1, 4, |state| {
                let name = "Nissa, Who Shakes the World";
                let nissa = put(state, player, name, Zone::Hand);
                pool(state, player, &[G, G], 3);
                act(state, Action::CastSpell(nissa));
                settled(state);
                assert_eq!(zone(state, nissa), Zone::Battlefield);
                let forest = put(state, player, "Forest", Zone::Battlefield);
                for _ in 0..growths {
                    attach(state, player, GROWTH, forest, None);
                }
                forest
            });
            let most = 2 + growths;
            let taps = [(forest, vec![vec![G]; most])];
            for state in live_and_reloaded(&state) {
                let paid = declare(&state, &anglers[..most]).unwrap();
                check_payment(&state, &paid, &anglers[..most], &taps, &[]);
                check_scan(&state, &anglers, up_to(&anglers, most));
            }
        }
    }
}

#[test]
fn issue1521_badgermole_cub_pays_only_while_the_mana_creature_stays_home() {
    use ManaColor::G;
    for player in [P0, P1] {
        let (state, elves, creatures) = attack_with(player, 1, 2, |state| {
            put(state, player, "Badgermole Cub", Zone::Battlefield);
            put(state, player, ELVES, Zone::Battlefield)
        });
        let [cub, second, first_angler, second_angler] = creatures[..] else {
            panic!("four creatures can attack: {creatures:?}");
        };
        assert_eq!(second, elves);
        let taps = [(elves, vec![vec![G], vec![G]])];
        for state in live_and_reloaded(&state) {
            // The Cub's own attack doesn't matter: its ability has no cost.
            for pair in [[first_angler, second_angler], [cub, first_angler]] {
                let paid = declare(&state, &pair).unwrap();
                check_payment(&state, &paid, &pair, &taps, &[]);
            }
            // Attacking taps the Elves, so there is no mana at all.
            assert!(declare(&state, &[elves]).is_err());
            let mut legal = up_to(&creatures, 2);
            legal.retain(|declaration| !declaration.contains(&elves));
            check_scan(&state, &creatures, legal);
        }
    }
}

/// `player`'s Tolarian Academy under `growths` Wild Growths, a Treasure and
/// a Mishra's Bauble. Returns the Academy and the Treasure.
fn academy_and_treasure(
    state: &mut GameState,
    player: PlayerId,
    growths: usize,
) -> (ObjectId, ObjectId) {
    let academy = put(state, player, "Tolarian Academy", Zone::Battlefield);
    for _ in 0..growths {
        attach(state, player, GROWTH, academy, None);
    }
    put(state, player, "Mishra's Bauble", Zone::Battlefield);
    let treasure = put(state, player, "Treasure Token", Zone::Battlefield);
    state.objects.get_mut(treasure).v4.is_token = true;
    (academy, treasure)
}

/// A payment sacrifices its Treasures before it taps a land, and Academy
/// makes one blue once the Treasure is gone. Paying {4} needs both of its
/// blue. The other order would be legal: this attack waits for #1516.
#[test]
fn issue1521_academy_makes_no_mana_for_a_treasure_that_left() {
    for player in [P0, P1] {
        let (state, _, anglers) =
            attack_with(player, 1, 4, |state| academy_and_treasure(state, player, 1));
        for state in live_and_reloaded(&state) {
            assert!(declare(&state, &anglers).is_err());
            check_scan(&state, &anglers, up_to(&anglers, 3));
        }
    }
}

/// With a second Wild Growth, Academy pays {4} alone, so the Treasure stays.
#[test]
fn issue1521_academy_pays_without_the_treasure_when_its_own_mana_is_enough() {
    use ManaColor::{G, U};
    for player in [P0, P1] {
        let (state, (academy, treasure), anglers) =
            attack_with(player, 1, 4, |state| academy_and_treasure(state, player, 2));
        let taps = [(academy, vec![vec![U, U], vec![G, G]])];
        for state in live_and_reloaded(&state) {
            for paid in [
                declare(&state, &anglers).unwrap(),
                declare_by_scan(&state, &anglers),
            ] {
                check_payment(&state, &paid, &anglers, &taps, &[]);
                assert_eq!(zone(&paid, treasure), Zone::Battlefield);
            }
            check_scan(&state, &anglers, up_to(&anglers, 4));
        }
    }
}

/// A land that counts nothing can share a payment with a Treasure.
#[test]
fn issue1521_wild_growth_and_a_treasure_pay_together() {
    use ManaColor::{G, W};
    for player in [P0, P1] {
        let (state, (forest, treasure), anglers) = attack_with(player, 1, 4, |state| {
            let forest = put(state, player, "Forest", Zone::Battlefield);
            attach(state, player, GROWTH, forest, None);
            let treasure = put(state, player, "Treasure Token", Zone::Battlefield);
            state.objects.get_mut(treasure).v4.is_token = true;
            (forest, treasure)
        });
        let taps = [(treasure, vec![vec![W]]), (forest, vec![vec![G], vec![G]])];
        for state in live_and_reloaded(&state) {
            let paid = declare(&state, &anglers[..3]).unwrap();
            check_payment(&state, &paid, &anglers[..3], &taps, &[]);
            assert!(!paid.players[player.index()].battlefield.contains(&treasure));
            check_scan(&state, &anglers, up_to(&anglers, 3));
        }
    }
}

/// Under Mycosynth Lattice, Academy counts Gemstone Mine, which leaves when
/// it is tapped with its last counter. Six attackers into two Archons cost
/// {12}: Academy makes ten blue, or nine after the Mine left, the Mine one
/// and Wild Growth one. Lands are tapped in battlefield order.
#[test]
fn issue1521_academy_makes_no_mana_for_a_land_that_left() {
    for player in [P0, P1] {
        for mine_first in [false, true] {
            let (state, (academy, mine), anglers) = attack_with(player, 2, 6, |state| {
                let mut academy = None;
                if !mine_first {
                    academy = Some(put(state, player, "Tolarian Academy", Zone::Battlefield));
                }
                // Two manual taps leave the Mine its last counter.
                let mine = put(state, player, "Gemstone Mine", Zone::Hand);
                act(state, Action::PlayLand(mine));
                for _ in 0..2 {
                    state.objects.get_mut(mine).tapped = false;
                    act(state, Action::ActivateManaAbilityChoice(mine, ManaColor::W));
                }
                state.objects.get_mut(mine).tapped = false;
                state.players[player.index()].mana_pool = [0; 6];
                let academy = academy
                    .unwrap_or_else(|| put(state, player, "Tolarian Academy", Zone::Battlefield));
                attach(state, player, GROWTH, academy, None);
                put(state, player, "Mycosynth Lattice", Zone::Battlefield);
                (academy, mine)
            });
            for state in live_and_reloaded(&state) {
                if mine_first {
                    assert!(declare(&state, &anglers).is_err());
                    continue;
                }
                let paid = declare(&state, &anglers).unwrap();
                assert_eq!(paid.engine.combat.attackers, anglers);
                assert!(paid.objects.get(academy).tapped);
                assert_eq!(zone(&paid, mine), Zone::Graveyard);
                assert_eq!(paid.players[player.index()].mana_pool, [0; 6]);
            }
        }
    }
}

/// Mox Opal needs the Treasure as its third artifact, so it makes no mana
/// once the Treasure is sacrificed. Tapping Opal first would pay {4}: this
/// attack waits for #1516.
#[test]
fn issue1521_mox_opal_makes_no_mana_for_a_treasure_that_left() {
    for player in [P0, P1] {
        let (state, _, anglers) = attack_with(player, 1, 4, |state| {
            let forest = put(state, player, "Forest", Zone::Battlefield);
            attach(state, player, GROWTH, forest, None);
            put(state, player, "Mox Opal", Zone::Battlefield);
            put(state, player, "Mishra's Bauble", Zone::Battlefield);
            let treasure = put(state, player, "Treasure Token", Zone::Battlefield);
            state.objects.get_mut(treasure).v4.is_token = true;
        });
        for state in live_and_reloaded(&state) {
            assert!(declare(&state, &anglers).is_err());
            check_scan(&state, &anglers, up_to(&anglers, 3));
        }
    }
}

// ---- Issue 1521: an attacker that leaves while its attack is paid for ----------------

fn link(state: &GameState, object: ObjectId) -> ObjectLinkV4 {
    ObjectLinkV4 {
        object,
        zone_change_count: state.objects.get(object).zone_change_count,
    }
}

/// `player` attacks into one Archon with `mines` Gemstone Mines, each on its
/// last counter and animated by Nissa, Who Shakes the World. They have
/// vigilance, so an attacking Mine can still pay, and paying sacrifices it.
/// The first Mine has Wild Growth if `growth`. Returns the Mines.
fn mine_attack(
    player: PlayerId,
    mines: usize,
    growth: bool,
    others: impl FnOnce(&mut GameState),
) -> (GameState, Vec<ObjectId>) {
    let (state, mines, _) = attack_with(player, 1, 0, |state| {
        let name = "Nissa, Who Shakes the World";
        let nissa = put(state, player, name, Zone::Hand);
        pool(state, player, &[ManaColor::G, ManaColor::G], 3);
        act(state, Action::CastSpell(nissa));
        settled(state);
        let mines: Vec<ObjectId> = (0..mines)
            .map(|_| {
                let mine = entered(state, player, "Gemstone Mine");
                let counted = link(state, mine);
                let mining = &mut state.eternal_v1.as_mut().unwrap().p1a.mining;
                let entry = mining.iter_mut().find(|(land, _)| *land == counted);
                let counters = &mut entry.expect("the Mine entered with counters").1;
                assert_eq!(*counters, 3);
                *counters = 1;
                mine
            })
            .collect();
        // Nissa's +1 animates the first Mine.
        act(state, Action::ActivateAbility(nissa, 0));
        let target = Target::Object(mines[0]);
        match next(state) {
            Decision::ChooseTargets { .. } => act(state, Action::ChooseTarget(target)),
            Decision::ChooseEffectTargets { .. } => {
                act(state, Action::ChooseEffectTarget(target));
            }
            other => panic!("expected targets, got {other:?}"),
        }
        settled(state);
        // The others get the same record, as if from earlier turns.
        for &mine in &mines[1..] {
            let land = link(state, mine);
            let animated = &mut state.eternal_v1.as_mut().unwrap().c9c.nissa_animated_lands;
            let first = animated[0];
            animated.push(NissaAnimatedLandV1 { land, ..first });
            state.objects.get_mut(mine).counters.plus1_plus1 = 3;
        }
        if growth {
            attach(state, player, GROWTH, mines[0], None);
        }
        others(state);
        mines
    });
    for &mine in &mines {
        assert!(engine::has_effective_keyword(
            &state,
            mine,
            Keywords::VIGILANCE
        ));
    }
    (state, mines)
}

/// Checks that a declaration paid from `before` tapped the Mines for
/// `made` mana in all, that they left, that `left` green mana remains, and
/// that every record of the attack names exactly `attacking`. The engine
/// writes `DeclaredAttacker` events only if something watches attacks, so a
/// board with a creature in `attacking` needs a card such as Glimmer Lens.
fn check_survivors(
    before: &GameState,
    paid: &GameState,
    mines: &[ObjectId],
    attacking: &[ObjectId],
    made: usize,
    left: u8,
) {
    let player = before.active_player;
    assert!(paid.engine.halted.is_none());
    assert!(paid.engine.combat.attackers_declared);
    for &mine in mines {
        assert_eq!(zone(paid, mine), Zone::Graveyard);
    }
    let start = before.engine.event_history.len();
    let mut total = 0;
    let mut declared = Vec::new();
    let mut whenever_you_attack = 0;
    for event in paid.engine.event_history.range_v2(start..).iter() {
        match event {
            CommittedEvent::ManaAdded { colors, .. } => total += colors.len(),
            CommittedEvent::DeclaredAttacker { source, .. } => declared.push(*source),
            CommittedEvent::ControllerAttacked { .. } => whenever_you_attack += 1,
            _ => {}
        }
    }
    assert_eq!(total, made);
    let mut pool = [0; 6];
    pool[ManaColor::G.pool_index()] = left;
    assert_eq!(paid.players[player.index()].mana_pool, pool);
    // 508.1k: only the creatures still there become attackers.
    assert_eq!(paid.engine.combat.attackers, attacking);
    assert_eq!(declared, attacking);
    let attacked = u32::try_from(attacking.len()).unwrap();
    assert_eq!(paid.creatures_attacked_this_turn_v1(), attacked);
    if attacking.is_empty() {
        assert_eq!(whenever_you_attack, 0);
    }
    assert_eq!(restored(paid).state_hash(), paid.state_hash());
}

#[test]
fn issue1521_a_mine_sacrificed_for_the_cost_does_not_attack() {
    for player in [P0, P1] {
        for growth in [true, false] {
            let mut pup = None;
            let (state, mines) = mine_attack(player, 1, growth, |state| {
                let host = put(state, player, "Jackal Pup", Zone::Battlefield);
                attach(state, player, "Glimmer Lens", host, None);
                pup = Some(host);
            });
            let pup = pup.unwrap();
            let attackers = [mines[0], pup];
            for state in live_and_reloaded(&state) {
                // The Mine leaves, but its {1} is part of the cost: without
                // Wild Growth the {2} can't be paid.
                if !growth {
                    assert!(declare(&state, &attackers).is_err());
                    continue;
                }
                let hand = state.players[player.index()].hand.len();
                for mut paid in [
                    declare(&state, &attackers).unwrap(),
                    declare_by_scan(&state, &attackers),
                ] {
                    check_survivors(&state, &paid, &mines, &[pup], 2, 0);
                    // Glimmer Lens needs a second attacker to draw.
                    settled(&mut paid);
                    assert_eq!(paid.players[player.index()].hand.len(), hand);
                }
            }
        }
    }
}

#[test]
fn issue1521_an_attack_whose_attackers_all_left_is_no_attack() {
    // One Mine pays its own {1}, and two Mines pay {2}. Wild Growth's mana
    // is then left over.
    for player in [P0, P1] {
        for (count, growth) in [(1, false), (1, true), (2, false)] {
            // "Whenever you attack" of a creature that stays home.
            let (state, mines) = mine_attack(player, count, growth, |state| {
                put(state, player, "Seasoned Dungeoneer", Zone::Battlefield);
            });
            for state in live_and_reloaded(&state) {
                for mut paid in [
                    declare(&state, &mines).unwrap(),
                    declare_by_scan(&state, &mines),
                ] {
                    let extra = usize::from(growth);
                    check_survivors(&state, &paid, &mines, &[], count + extra, u8::from(growth));
                    // The turn goes on without a combat.
                    let life = paid.players[player.opponent().index()].life;
                    for _ in 0..20 {
                        let decision = next(&mut paid);
                        if paid.step == Step::Main2 {
                            break;
                        }
                        assert!(
                            matches!(decision, Decision::CastSpellOrPass { .. }),
                            "{decision:?}"
                        );
                        act(&mut paid, Action::Pass);
                    }
                    assert_eq!(paid.step, Step::Main2);
                    assert_eq!(paid.players[player.opponent().index()].life, life);
                }
            }
        }
    }
}

/// The Mine leaves, and the two creatures that stay trigger as usual.
#[test]
fn issue1521_the_attackers_that_stay_still_trigger() {
    let treasures = |state: &GameState, player: PlayerId| {
        let seat = &state.players[player.index()];
        let treasure = id("Treasure Token");
        seat.battlefield
            .iter()
            .filter(|&&object| state.objects.get(object).card_def == treasure)
            .count()
    };
    for player in [P0, P1] {
        let mut stay = Vec::new();
        let (state, mines) = mine_attack(player, 1, true, |state| {
            put(state, player, "Island", Zone::Battlefield);
            // "Whenever equipped creature and at least one other creature
            // attack, draw a card."
            let host = put(state, player, "Jackal Pup", Zone::Battlefield);
            attach(state, player, "Glimmer Lens", host, None);
            // "Whenever this creature attacks, create a Treasure token."
            let name = "Fable Goblin Shaman Token";
            let shaman = put(state, player, name, Zone::Battlefield);
            state.objects.get_mut(shaman).v4.is_token = true;
            stay = vec![host, shaman];
        });
        let attackers = [mines[0], stay[0], stay[1]];
        for state in live_and_reloaded(&state) {
            let hand = state.players[player.index()].hand.len();
            assert_eq!(treasures(&state, player), 0);
            for mut paid in [
                declare(&state, &attackers).unwrap(),
                declare_by_scan(&state, &attackers),
            ] {
                check_survivors(&state, &paid, &mines, &stay, 3, 0);
                settled(&mut paid);
                assert_eq!(paid.players[player.index()].hand.len(), hand + 1);
                assert_eq!(treasures(&paid, player), 1);
                assert_eq!(paid.engine.combat.attackers, stay);
            }
        }
    }
}

/// With two counters left the Mine pays for its own attack and stays. It is
/// recorded once, also when it attacked in an earlier combat this turn.
#[test]
fn issue1521_a_vigilant_mine_that_pays_and_stays_attacks() {
    for player in [P0, P1] {
        for growth in [true, false] {
            let (mut state, mines) = mine_attack(player, 1, growth, |state| {
                state.eternal_v1.as_mut().unwrap().p1a.mining[0].1 = 2;
                put(state, player, "Glimmer Lens", Zone::Battlefield);
            });
            for attacked_before in [false, true] {
                if attacked_before {
                    let paid = declare(&state, &mines).unwrap();
                    state.creatures_attacked_turn_v1 = paid.creatures_attacked_turn_v1;
                    assert_eq!(state.creatures_attacked_this_turn_v1(), 1);
                }
                for state in live_and_reloaded(&state) {
                    for paid in [
                        declare(&state, &mines).unwrap(),
                        declare_by_scan(&state, &mines),
                    ] {
                        let extra = usize::from(growth);
                        check_survivors(&state, &paid, &[], &mines, 1 + extra, u8::from(growth));
                        assert_eq!(zone(&paid, mines[0]), Zone::Battlefield);
                        assert!(paid.objects.get(mines[0]).tapped);
                        let mining = &paid.eternal_v1.as_ref().unwrap().p1a.mining;
                        assert_eq!(mining[..], [(link(&paid, mines[0]), 1)]);
                    }
                }
            }
        }
    }
}

/// Of two attackers sent at a planeswalker, the one that leaves attacks
/// nothing and the other keeps its target.
#[test]
fn issue1521_an_attacker_that_left_attacks_no_planeswalker() {
    for player in [P0, P1] {
        let mut others = Vec::new();
        let (state, mines) = mine_attack(player, 1, true, |state| {
            let pup = put(state, player, "Jackal Pup", Zone::Battlefield);
            attach(state, player, "Glimmer Lens", pup, None);
            let walker = entered(state, player.opponent(), "Nissa, Who Shakes the World");
            others = vec![pup, walker];
        });
        let (mine, pup, walker) = (mines[0], others[0], others[1]);
        for state in live_and_reloaded(&state) {
            for (attackers, attacking, left) in
                [(vec![mine], vec![], 1), (vec![mine, pup], vec![pup], 0)]
            {
                let mut paid = declare(&state, &attackers).unwrap();
                for &expected in &attackers {
                    let Decision::ChooseAttackTarget { attacker, .. } = next(&mut paid) else {
                        panic!("each attacker chooses what it attacks");
                    };
                    assert_eq!(attacker, expected);
                    let target = Target::Object(walker);
                    crate::issue_v1::step(&mut paid, Action::ChooseAttackTarget(target)).unwrap();
                }
                check_survivors(&state, &paid, &mines, &attacking, 2, left);
                assert_eq!(attacked_planeswalker(&paid, mine), None);
                let targets = &paid.engine.combat.attack_targets_v1;
                assert_eq!(targets.is_some(), !attacking.is_empty());
                for &attacker in &attacking {
                    let attacked = attacked_planeswalker(&paid, attacker);
                    assert_eq!(attacked, Some(link(&paid, walker)));
                }
            }
        }
    }
}

/// An attacker that leaves keeps the attack it made earlier in the turn.
#[test]
fn issue1521_an_earlier_combat_stays_on_the_record() {
    for player in [P0, P1] {
        let mut pup = None;
        let (state, mines) = mine_attack(player, 1, true, |state| {
            pup = Some(put(state, player, "Jackal Pup", Zone::Battlefield));
        });
        let (mine, pup) = (mines[0], pup.unwrap());
        let [mine_link, pup_link] = [link(&state, mine), link(&state, pup)];
        // This turn's record, as the engine writes it for the Pup alone.
        let record = declare(&state, &[pup]).unwrap().creatures_attacked_turn_v1;
        let (turn, active, objects) = record.expect("the Pup attacked");
        assert_eq!(objects, [pup_link]);
        for (earlier, after_both) in [
            (vec![mine_link], vec![mine_link, pup_link]),
            (vec![pup_link], vec![pup_link]),
            (vec![mine_link, pup_link], vec![mine_link, pup_link]),
        ] {
            let mut state = state.clone();
            state.creatures_attacked_turn_v1 = Some((turn, active, earlier.clone()));
            for state in live_and_reloaded(&state) {
                for (attackers, attacking, recorded) in [
                    (vec![mine], vec![], &earlier),
                    (vec![mine, pup], vec![pup], &after_both),
                ] {
                    let paid = declare(&state, &attackers).unwrap();
                    assert_eq!(zone(&paid, mine), Zone::Graveyard);
                    assert_eq!(paid.engine.combat.attackers, attacking);
                    let expected = Some((turn, active, recorded.clone()));
                    assert_eq!(paid.creatures_attacked_turn_v1, expected);
                }
            }
        }
    }
}
