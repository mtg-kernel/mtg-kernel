//! Vintage sideboard wave S1j: native rules tests for Archon of Absolution,
//! which completes Mono-White Initiative.
#![cfg(feature = "eternal-fixtures")]

use mtg_kernel::card_def::{
    card_id_by_name, CardCapability, CardDef, CardType, Keywords, Subtype, CARD_DEFS,
};
use mtg_kernel::engine::{self, Action, Decision};
use mtg_kernel::event::{self, CommittedEvent, ProposedEvent};
use mtg_kernel::ids::{ObjectId, PlayerId};
use mtg_kernel::mana::ManaColor;
use mtg_kernel::policy_surface_v5::{PolicyActionV5, PolicyDecisionV5, PolicySurfaceV5};
use mtg_kernel::rl::policy_legal_action_candidates_v5;
use mtg_kernel::state::{GameObject, GameState, GoadStateV4, ObjectStateV4, Step, Target, Zone};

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

/// Checks a declaration of `attackers` committed from `before`: exactly
/// those creatures attack, then each of `lands` is tapped once for {G} with
/// Wild Growth's {G} after `forest`'s, and `left` green mana remains.
fn check_attack(
    before: &GameState,
    paid: &GameState,
    attackers: &[ObjectId],
    lands: &[ObjectId],
    forest: ObjectId,
    left: u8,
) {
    let player = before.active_player;
    assert!(paid.engine.halted.is_none());
    assert!(paid.engine.combat.attackers_declared);
    assert_eq!(paid.engine.combat.attackers, attackers);
    let green = || CommittedEvent::ManaAdded {
        player,
        colors: vec![ManaColor::G],
    };
    let mut expected: Vec<CommittedEvent> = attackers
        .iter()
        .map(|&object| CommittedEvent::Tap { object })
        .collect();
    for &object in lands {
        expected.extend([CommittedEvent::Tap { object }, green()]);
        if object == forest {
            expected.push(green());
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
            attackers.contains(&object) || lands.contains(&object),
            "attackers {attackers:?}, at {object:?}"
        );
    }
    let mut pool = [0; 6];
    pool[ManaColor::G.pool_index()] = left;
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
