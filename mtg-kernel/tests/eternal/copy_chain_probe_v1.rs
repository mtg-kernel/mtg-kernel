//! Throwaway comparison for #1615, red on purpose. It plays every position below, saves and
//! loads it, and prints one row for each. The same file runs on `main`, on #1589 and on #1615.
//!
//! - ENTRY: the permanent that entered as a copy, or the token.
//! - NEWER: the copy effects on it since then, and which of them have ended.
//! - A row that ends with "# shows CARD instead" is a game in which the permanent
//!   shows the wrong card before anything copies it.
//! - VIA: who copies it first. A returned Phyrexian Metamorph copies that one, or the
//!   permanent itself.
//!
//! Absorbing Man as the permanent has the same newer copies. What he copied: a Baleful Strix
//! ("other"), a prototyped Boulderbranch Golem, or the opponent's Absorbing Man as a Baleful
//! Strix. When the Metamorph copies him, his own copy is there, has "-ended", or was replaced
//! by another one in his next turn ("-again"). With "-late" the newer copies came after his
//! had ended.
#![cfg(feature = "eternal-fixtures")]
#![allow(clippy::all)]

use mtg_kernel::card_def::{card_id_by_name, CardType, Supertype, CARD_DEFS};
use mtg_kernel::engine::{self, Action, Decision, OptionalCostChoice};
use mtg_kernel::event::{self, ProposedEvent};
use mtg_kernel::ids::{ObjectId, PlayerId};
use mtg_kernel::mana::ManaColor;
use mtg_kernel::state::{GameObject, GameState, ObjectStateV4, Step, Target, Zone};
use serde_json::Value;
use std::cell::Cell;
use std::panic::{catch_unwind, AssertUnwindSafe};

#[path = "copy_cell_probe_v1.rs"]
mod cells;
#[path = "copy_token_probe_v1.rs"]
mod tokens;

const P0: PlayerId = PlayerId::P0;
const P1: PlayerId = PlayerId::P1;

const STRIX: &str = "Baleful Strix";
const ENFORCER: &str = "Myr Enforcer";
const ELVES: &str = "Llanowar Elves";
const TYRANT: &str = "Vaultborn Tyrant";
const METAMORPH: &str = "Phyrexian Metamorph";
const IMAGE: &str = "Phantasmal Image";
const STAGE: &str = "Thespian's Stage";
const WOODLAND: &str = "Shifting Woodland";
const CURIE: &str = "Curie, Emergent Intelligence";
const MAN: &str = "Absorbing Man";
const GOLEM: &str = "Boulderbranch Golem";

thread_local! {
    static AT: Cell<&'static str> = const { Cell::new("") };
    /// The card that the permanent shows, if it should show another one.
    static WRONG: Cell<Option<&'static str>> = const { Cell::new(None) };
}

fn at(stage: &'static str) {
    AT.with(|cell| cell.set(stage));
}

// ---- Playing -----------------------------------------------------------------

fn id(name: &str) -> u16 {
    card_id_by_name(name).unwrap_or_else(|| panic!("no card {name}"))
}

fn main_phase_of(actor: PlayerId) -> GameState {
    let ids = vec![id("Plains"); 60];
    let mut state = GameState::new_from_libraries(
        &ids,
        &ids,
        |id| CARD_DEFS[id as usize].object_name.into(),
        0x4355_4245_0000 + 0x1615,
    );
    state.active_player = actor;
    state.priority_player = actor;
    state.step = Step::Main1;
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

fn card(state: &GameState, object: ObjectId) -> u16 {
    state.objects.get(object).card_def
}

fn has_type(state: &GameState, object: ObjectId, card_type: CardType) -> bool {
    engine::object_has_type(state, object, card_type)
}

fn next(state: &mut GameState) -> Decision {
    let decision = engine::advance_until_decision(state);
    if let Decision::Halted { .. } = decision {
        panic!("STOP {decision:?}");
    }
    decision
}

fn act(state: &mut GameState, action: Action) {
    let _ = engine::advance_until_decision(state);
    engine::step(state, action.clone()).unwrap_or_else(|error| panic!("STEP {action:?}: {error}"));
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

fn first_answer(decision: Decision) -> Action {
    match decision {
        Decision::ChooseTargets {
            legal_targets,
            can_finish: true,
            ..
        } if legal_targets.is_empty() => Action::FinishEffectSelection,
        Decision::ChooseAttackTarget { candidates, .. } => {
            Action::ChooseAttackTarget(candidates[0])
        }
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
        Decision::ChooseLegendPermanent { candidates, .. } => {
            Action::ChooseLegendPermanent(*candidates.last().unwrap())
        }
        Decision::Discard { count, choices, .. } => {
            Action::Discard(choices.into_iter().take(count as usize).collect())
        }
        other => panic!("unexpected choice: {other:?}"),
    }
}

fn settle_with(state: &mut GameState, mut answer: impl FnMut(Decision) -> Action) {
    while let Some(decision) = settle(state) {
        let action = answer(decision);
        act(state, action);
    }
}

fn settle_first(state: &mut GameState) {
    settle_with(state, first_answer);
}

/// Settles, choosing `object` whenever a selection, a target or the legend rule offers it.
fn settle_choosing(state: &mut GameState, object: ObjectId) {
    settle_with(state, |decision| match decision {
        Decision::ChooseTargets { legal_targets, .. }
            if legal_targets.contains(&Target::Object(object)) =>
        {
            Action::ChooseTarget(Target::Object(object))
        }
        Decision::ChooseEffectTargets { legal_targets, .. }
            if legal_targets.contains(&Target::Object(object)) =>
        {
            Action::ChooseEffectTarget(Target::Object(object))
        }
        Decision::ChooseCostTargets { candidates, .. } if candidates.contains(&object) => {
            Action::ChooseCostTarget(object)
        }
        Decision::ChooseLegendPermanent { candidates, .. } if candidates.contains(&object) => {
            Action::ChooseLegendPermanent(object)
        }
        other => first_answer(other),
    });
}

fn choose_target(state: &mut GameState, object: ObjectId) {
    let target = Target::Object(object);
    match next(state) {
        Decision::ChooseTargets { legal_targets, .. } if legal_targets.contains(&target) => {
            act(state, Action::ChooseTarget(target))
        }
        Decision::ChooseEffectTargets { legal_targets, .. } if legal_targets.contains(&target) => {
            act(state, Action::ChooseEffectTarget(target))
        }
        other => panic!("no legal target: {other:?}"),
    }
}

fn cast(state: &mut GameState, spell: ObjectId, targets: &[ObjectId]) {
    match next(state) {
        Decision::CastSpellOrPass {
            castable_spells, ..
        } if castable_spells.contains(&spell) => {}
        _ => panic!("not castable: {}", state.objects.get(spell).name),
    }
    act(state, Action::CastSpell(spell));
    for target in targets {
        choose_target(state, *target);
    }
}

fn activate(state: &mut GameState, source: ObjectId, index: u8, targets: &[ObjectId]) {
    match next(state) {
        Decision::CastSpellOrPass {
            activatable_abilities,
            ..
        } if activatable_abilities.contains(&(source, index)) => {}
        _ => panic!("not activatable: {}", state.objects.get(source).name),
    }
    act(state, Action::ActivateAbility(source, index));
    for target in targets {
        choose_target(state, *target);
    }
}

fn pass_until(state: &mut GameState, stop: impl Fn(&GameState) -> bool) {
    for _ in 0..2000 {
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
            other => first_answer(other),
        };
        act(state, action);
    }
    panic!("condition never held");
}

fn to_next_main(state: &mut GameState, player: PlayerId) {
    pass_until(state, |s| s.active_player != player);
    pass_until(state, |s| {
        s.active_player == player
            && s.step == Step::Main1
            && s.stack.is_empty()
            && s.engine.pending_triggers.is_empty()
    });
}

fn to_main_of(state: &mut GameState, player: PlayerId) {
    pass_until(state, |s| {
        s.active_player == player
            && s.step == Step::Main1
            && s.stack.is_empty()
            && s.engine.pending_triggers.is_empty()
    });
}

/// `actor`'s next main phase. Stifle counters Absorbing Man's trigger if there is one.
fn to_next_main_stifled(state: &mut GameState, actor: PlayerId) {
    pass_until(state, |s| s.active_player != actor);
    pass_until(state, |s| s.active_player == actor && s.step == Step::Main1);
    for _ in 0..20 {
        let action = match next(state) {
            Decision::OrderTriggers { pending, .. } => {
                Action::OrderTriggers((0..pending.len()).collect())
            }
            Decision::CastSpellOrPass { .. } => {
                let Some(top) = state.stack.last() else {
                    return;
                };
                let ability = Target::StackItem(top.v4.stack_item_id);
                let stifle = put(state, actor, "Stifle", Zone::Hand);
                pool(state, actor, &[ManaColor::U], 0);
                cast(state, stifle, &[]);
                act(state, Action::ChooseTarget(ability));
                settle_first(state);
                return;
            }
            other => first_answer(other),
        };
        act(state, action);
    }
    panic!("no end of triggers");
}

fn leaves(state: &mut GameState, object: ObjectId) {
    if zone(state, object) == Zone::Battlefield {
        event::propose_and_commit(state, ProposedEvent::zone_change(object, Zone::Graveyard));
    }
    settle_first(state);
}

fn reload(state: &GameState) -> GameState {
    let save = serde_json::to_vec(state).unwrap();
    serde_json::from_slice(&save).unwrap_or_else(|error| panic!("STOP on load: {error}"))
}

/// The game goes on, and so does its saved and loaded copy.
fn goes_on(state: &mut GameState) {
    next(state);
    next(&mut reload(state));
}

/// The newest token on the battlefield that shows `card_def`.
fn newest_token(state: &GameState, card_def: u16) -> ObjectId {
    let mut found = None;
    for (object, live) in state.objects.iter() {
        if live.zone == Zone::Battlefield && live.v4.is_token && live.card_def == card_def {
            found = Some(object);
        }
    }
    found.expect("no token")
}

// ---- The cards ---------------------------------------------------------------

/// Runs `targeting`, which targets `host`. Dress Down is there meanwhile if `fragile`, so a
/// Phantasmal Image isn't sacrificed.
fn targeting(
    state: &mut GameState,
    actor: PlayerId,
    fragile: bool,
    targeting: impl FnOnce(&mut GameState),
) {
    if !fragile {
        return targeting(state);
    }
    let dress = put(state, actor, "Dress Down", Zone::Hand);
    pool(state, actor, &[ManaColor::U], 1);
    cast(state, dress, &[]);
    settle_first(state);
    targeting(state);
    leaves(state, dress);
}

fn coat(state: &mut GameState, actor: PlayerId, object: ObjectId) {
    let coating = put(state, actor, "Liquimetal Coating", Zone::Battlefield);
    activate(state, coating, 0, &[object]);
    settle_first(state);
    assert!(has_type(state, object, CardType::Artifact), "not coated");
}

/// Casts a new Saheeli and keeps her. `host` becomes a copy of `model`.
fn saheeli_copies(
    state: &mut GameState,
    actor: PlayerId,
    fragile: bool,
    host: ObjectId,
    model: ObjectId,
) {
    let saheeli = put(state, actor, "Saheeli, Sublime Artificer", Zone::Hand);
    pool(state, actor, &[ManaColor::U, ManaColor::R], 1);
    cast(state, saheeli, &[]);
    settle_choosing(state, saheeli);
    targeting(state, actor, fragile, |state| {
        if !has_type(state, host, CardType::Artifact) {
            coat(state, actor, host);
        }
        activate(state, saheeli, 0, &[host, model]);
        settle_choosing(state, host);
    });
    assert_eq!(card(state, host), card(state, model), "Saheeli's copy");
}

/// An Assimilation Aegis exiles the opponent's `name` and is attached to `host`.
fn aegis_copies(
    state: &mut GameState,
    actor: PlayerId,
    fragile: bool,
    host: ObjectId,
    name: &str,
) -> ObjectId {
    let exiled = put(state, actor.opponent(), name, Zone::Battlefield);
    let aegis = put(state, actor, "Assimilation Aegis", Zone::Hand);
    pool(state, actor, &[ManaColor::U, ManaColor::W], 1);
    cast(state, aegis, &[]);
    settle_choosing(state, exiled);
    assert_eq!(zone(state, exiled), Zone::Exile);
    targeting(state, actor, fragile, |state| {
        pool(state, actor, &[ManaColor::W; 2], 0);
        activate(state, aegis, 0, &[host]);
        settle_first(state);
    });
    assert_eq!(card(state, host), id(name), "the Aegis copy");
    aegis
}

/// Casts `name`, which enters as a copy of `model`.
fn enters_as(
    state: &mut GameState,
    actor: PlayerId,
    name: &str,
    colors: &[ManaColor],
    colorless: u8,
    model: ObjectId,
) -> ObjectId {
    // The legend rule can take the model.
    let copied_card = card(state, model);
    let spell = put(state, actor, name, Zone::Hand);
    pool(state, actor, colors, colorless);
    cast(state, spell, &[]);
    while let Some(decision) = settle(state) {
        let action = match decision {
            Decision::ChooseEffectOption {
                source,
                option_count,
                ..
            } if source == spell => {
                let copied = |option: u16| {
                    let mut probe = state.clone();
                    let _ = engine::step(&mut probe, Action::ChooseEffectOption(option));
                    let _ = engine::advance_until_decision(&mut probe);
                    entry_donor(&probe, spell) == Some(u64::from(model.0))
                };
                // An {X} spell also asks for X here. Then no copy has been made yet.
                let option = (1..option_count).find(|&option| copied(option));
                Action::ChooseEffectOption(option.unwrap_or(option_count - 1))
            }
            Decision::ChooseEffectTargets { legal_targets, .. }
                if legal_targets.contains(&Target::Object(model)) =>
            {
                Action::ChooseEffectTarget(Target::Object(model))
            }
            other => first_answer(other),
        };
        act(state, action);
    }
    assert_eq!(zone(state, spell), Zone::Battlefield, "{name} is gone");
    assert_eq!(card(state, spell), copied_card, "{name}'s copy");
    spell
}

/// The permanent that `spell` entered as a copy of.
fn entry_donor(state: &GameState, spell: ObjectId) -> Option<u64> {
    let save = serde_json::to_value(state).unwrap();
    let history = save["engine"]["event_history"].as_array().unwrap();
    history.iter().rev().find_map(|event: &Value| {
        let receipt = &event["CopyEntryProvenanceV1"]["journal"]["EntryCopyApplied"];
        (receipt["host"]["object"].as_u64() == Some(u64::from(spell.0)))
            .then(|| receipt["donor"]["object"].as_u64())
            .flatten()
    })
}

/// `other`, who isn't the active player, returns the Metamorph at once. It goes away at the
/// next end step.
fn metamorph_returns_at_once(state: &mut GameState, other: PlayerId, model: ObjectId) {
    let copied_card = card(state, model);
    let metamorph = put(state, other, METAMORPH, Zone::Graveyard);
    let grave = put(state, other, "Shallow Grave", Zone::Hand);
    next(state);
    act(state, Action::Pass);
    pool(state, other, &[ManaColor::B], 1);
    cast(state, grave, &[]);
    settle_choosing(state, model);
    assert_eq!(zone(state, metamorph), Zone::Battlefield, "Metamorph");
    assert_eq!(card(state, metamorph), copied_card, "its copy");
}

fn metamorph_returns_as(state: &mut GameState, actor: PlayerId, model: ObjectId) -> ObjectId {
    let copied_card = card(state, model);
    let metamorph = put(state, actor, METAMORPH, Zone::Graveyard);
    let reanimate = put(state, actor, "Reanimate", Zone::Hand);
    pool(state, actor, &[ManaColor::B], 0);
    cast(state, reanimate, &[metamorph]);
    settle_choosing(state, model);
    assert_eq!(zone(state, metamorph), Zone::Battlefield, "Metamorph");
    assert_eq!(card(state, metamorph), copied_card, "its copy");
    metamorph
}

/// Springheart Nantuko goes onto `host`, a land enters, and its controller pays for the token.
fn springheart_token(
    state: &mut GameState,
    actor: PlayerId,
    fragile: bool,
    host: ObjectId,
) -> ObjectId {
    let copied_card = card(state, host);
    targeting(state, actor, fragile, |state| {
        let nantuko = put(state, actor, "Springheart Nantuko", Zone::Hand);
        pool(state, actor, &[ManaColor::G], 1);
        cast(state, nantuko, &[]);
        if let Decision::ChooseSpellMode { legal_modes, .. } = next(state) {
            assert!(legal_modes.contains(&1), "no bestow");
            act(state, Action::ChooseSpellMode(1));
        }
        choose_target(state, host);
        settle_first(state);
    });
    pool(state, actor, &[ManaColor::G], 1);
    let forest = put(state, actor, "Forest", Zone::Hand);
    event::propose_and_commit(state, ProposedEvent::zone_change(forest, Zone::Battlefield));
    settle_first(state);
    newest_token(state, copied_card)
}

/// A 3/3 land creature that Nissa made. Returns Nissa and the land.
fn animated_land(state: &mut GameState, actor: PlayerId, name: &str) -> (ObjectId, ObjectId) {
    let nissa = put(state, actor, "Nissa, Who Shakes the World", Zone::Hand);
    pool(state, actor, &[ManaColor::G, ManaColor::G], 3);
    cast(state, nissa, &[]);
    settle_first(state);
    let land = put(state, actor, name, Zone::Battlefield);
    activate(state, nissa, 0, &[land]);
    settle_first(state);
    assert!(has_type(state, land, CardType::Creature), "not animated");
    (nissa, land)
}

// ---- The positions -----------------------------------------------------------

/// The cards of the entry, of the Aegis (also of Woodland and Curie) and of Saheeli.
struct Cards {
    entry: &'static str,
    aegis: &'static str,
    saheeli: &'static str,
}

/// The newer copies. The last word names what has ended.
const NEWER: [&str; 32] = [
    "none",
    "stage",
    "woodland",
    "woodland/ended",
    "curie-by-aegis",
    "curie-itself",
    "aegis-other",
    "aegis-other/ended",
    "aegis-same",
    "aegis-same/ended",
    "saheeli",
    "saheeli/ended",
    "saheeli,aegis-other",
    "saheeli,aegis-other/saheeli",
    "saheeli,aegis-other/aegis",
    "saheeli,aegis-other/both",
    "saheeli,aegis-same",
    "saheeli,aegis-same/saheeli",
    "saheeli,aegis-same/aegis",
    "saheeli,aegis-same/both",
    "saheeli,aegis-hers",
    "saheeli,aegis-hers/saheeli",
    "saheeli,aegis-hers/aegis",
    "saheeli,aegis-hers/both",
    "aegis-other,saheeli",
    "aegis-other,saheeli/saheeli",
    "aegis-other,saheeli/aegis",
    "aegis-other,saheeli/both",
    "aegis-same,saheeli",
    "aegis-same,saheeli/saheeli",
    "aegis-same,saheeli/aegis",
    "aegis-same,saheeli/both",
];

const VIA: [&str; 6] = [
    "direct",
    "image",
    "springheart",
    "saheeli",
    "absorbing",
    "tyrant",
];

/// Which copy shows in the end: the entry's, the Aegis's or Saheeli's.
fn shown(newer: &str) -> char {
    match newer.split_once('/') {
        None => match newer.rsplit(',').next().unwrap() {
            "none" => 'e',
            "saheeli" => 's',
            _ => 'a',
        },
        Some((_, "ended" | "both")) => 'e',
        Some((_, "saheeli")) => 'a',
        Some((_, "aegis")) => 's',
        _ => unreachable!(),
    }
}

fn cards(entry: &str, newer: &str, via: &str) -> Cards {
    let mut cards = Cards {
        entry: STRIX,
        aegis: ENFORCER,
        saheeli: ELVES,
    };
    if via == "tyrant" {
        match shown(newer) {
            'e' => cards.entry = TYRANT,
            'a' => cards.aegis = TYRANT,
            _ => cards.saheeli = TYRANT,
        }
    }
    let tie_entry = newer.contains("aegis-same");
    if tie_entry && via == "tyrant" && shown(newer) == 'a' {
        cards.entry = TYRANT;
    }
    match entry {
        "tyrant-token" => cards.entry = TYRANT,
        "cast-metamorph-of-metamorph" => cards.entry = METAMORPH,
        "absorbing-none" => cards.entry = MAN,
        "echoing-deeps" => cards.entry = "Dryad Arbor",
        _ if entry.starts_with("absorbing-golem") => cards.entry = GOLEM,
        _ => {}
    }
    if tie_entry {
        cards.aegis = cards.entry;
    }
    if newer.contains("aegis-hers") {
        if via == "tyrant" && shown(newer) != 'e' {
            cards.saheeli = TYRANT;
        }
        cards.aegis = cards.saheeli;
    }
    cards
}

struct Position {
    state: GameState,
    host: ObjectId,
    aegises: Vec<ObjectId>,
    fragile: bool,
    absorbing: bool,
}

/// Absorbing Man copies `model` at the beginning of his controller's next main phase.
fn man_absorbs(state: &mut GameState, controller: PlayerId, man: ObjectId, model: ObjectId) {
    pass_until(state, |s| s.active_player != controller);
    pass_until(state, |s| {
        s.active_player == controller && s.step == Step::Upkeep
    });
    if !has_type(state, model, CardType::Artifact) && !has_type(state, model, CardType::Land) {
        coat(state, controller, model);
    }
    pass_until(state, |s| {
        s.active_player == controller && s.step == Step::Main1
    });
    settle_choosing(state, model);
    assert_eq!(card(state, man), card(state, model), "his copy");
}

fn is_legendary(state: &GameState, object: ObjectId) -> bool {
    engine::effective_supertypes(state, object).contains(&Supertype::Legendary)
}

/// A Boulderbranch Golem cast for its prototype cost.
fn prototyped_golem(state: &mut GameState, actor: PlayerId) -> ObjectId {
    let golem = put(state, actor, GOLEM, Zone::Hand);
    pool(state, actor, &[ManaColor::G], 3);
    cast(state, golem, &[]);
    if let Decision::ChooseCastMode { .. } = next(state) {
        act(state, Action::ChooseCastMode(engine::CastMode::Alternative));
    }
    settle_first(state);
    assert_eq!(zone(state, golem), Zone::Battlefield, "no Golem");
    assert_eq!(engine::object_mana_value(state, golem), 4, "not prototyped");
    golem
}

/// The game up to and with the returned Metamorph's entry.
fn position(actor: PlayerId, entry: &str, newer: &str, via: &str) -> Position {
    at("setup");
    let mut state = main_phase_of(actor);
    let state = &mut state;
    let opponent = actor.opponent();
    let fragile = entry == "image";
    let absorbing = entry.starts_with("absorbing");
    let late = entry.ends_with("-late");
    let own_ends = entry.ends_with("-ended") || entry.ends_with("-again");
    let mut cards = cards(entry, newer, via);
    let live_until_cleanup = match newer.split_once('/') {
        None => newer.contains("saheeli") || newer.contains("woodland"),
        Some((_, "aegis")) => true,
        _ => false,
    };
    assert!(
        via != "absorbing" || !live_until_cleanup && !absorbing,
        "a copy that ends before his trigger"
    );
    assert!(
        !own_ends || !live_until_cleanup,
        "a copy that ends before his own"
    );
    let copies_what_it_enters_as = !["spider-man", "tyrant-token", "cast-metamorph-of-metamorph"]
        .contains(&entry)
        && !(late || entry == "absorbing-none" || entry.contains("golem"))
        && entry != "echoing-deeps";

    // What the entry copies.
    let land = match newer.split('/').next().unwrap() {
        "stage" => Some(STAGE),
        "woodland" => Some(WOODLAND),
        _ => None,
    };
    let animated = land.map(|land| animated_land(state, actor, land));
    if newer == "curie-itself" {
        assert!(
            copies_what_it_enters_as || entry == "spider-man",
            "never enters as Curie"
        );
        assert!(entry != "springheart-token", "the legend rule");
        cards.entry = CURIE;
    }
    if entry == "cast-metamorph-of-metamorph" {
        // Cosmium Kiln: "Creatures you control get +1/+1."
        for player in [P0, P1] {
            let kiln = put(state, player, "Clay-Fired Bricks", Zone::Battlefield);
            state.objects.get_mut(kiln).v4.face_index = 1;
        }
    }
    let model = |state: &mut GameState, player: PlayerId| match animated {
        Some((_, land)) if copies_what_it_enters_as => land,
        _ => put(state, player, cards.entry, Zone::Battlefield),
    };
    let host = match entry {
        "cast-metamorph" | "cast-metamorph-of-metamorph" => {
            let model = model(state, opponent);
            enters_as(state, actor, METAMORPH, &[ManaColor::U], 3, model)
        }
        "returned-metamorph" => {
            let model = model(state, opponent);
            metamorph_returns_as(state, actor, model)
        }
        "image" => {
            let model = model(state, opponent);
            enters_as(state, actor, IMAGE, &[ManaColor::U], 1, model)
        }
        "mockingbird" => {
            let model = model(state, opponent);
            enters_as(state, actor, "Mockingbird", &[ManaColor::U], 7, model)
        }
        "spider-man" => {
            put(state, actor, cards.entry, Zone::Graveyard);
            let man = put(state, actor, "Superior Spider-Man", Zone::Hand);
            pool(state, actor, &[ManaColor::U, ManaColor::B], 2);
            cast(state, man, &[]);
            settle_with(state, |decision| match decision {
                Decision::ChooseEffectOption { source, .. } if source == man => {
                    Action::ChooseEffectOption(1)
                }
                other => first_answer(other),
            });
            assert_eq!(card(state, man), id(cards.entry), "Spider-Man's copy");
            man
        }
        "tyrant-token" => {
            let tyrant = put(state, actor, TYRANT, Zone::Battlefield);
            leaves(state, tyrant);
            newest_token(state, id(TYRANT))
        }
        "springheart-token" => {
            let model = model(state, actor);
            springheart_token(state, actor, false, model)
        }
        "absorbing-none" => put(state, actor, MAN, Zone::Battlefield),
        "echoing-deeps" => {
            put(state, opponent, cards.entry, Zone::Graveyard);
            let deeps = put(state, actor, "Echoing Deeps", Zone::Hand);
            next(state);
            act(state, Action::PlayLand(deeps));
            settle_with(state, |decision| match decision {
                Decision::ChooseEffectOption { source, .. } if source == deeps => {
                    Action::ChooseEffectOption(1)
                }
                other => first_answer(other),
            });
            assert_eq!(card(state, deeps), id(cards.entry), "the Deeps' copy");
            deeps
        }
        _ if absorbing => {
            let man = put(state, actor, MAN, Zone::Battlefield);
            let model = if entry.contains("golem") {
                prototyped_golem(state, actor)
            } else {
                model(state, opponent)
            };
            let model = if entry.contains("absorbing-absorbing") {
                let another = put(state, opponent, MAN, Zone::Battlefield);
                man_absorbs(state, opponent, another, model);
                another
            } else {
                model
            };
            man_absorbs(state, actor, man, model);
            if late {
                to_next_main_stifled(state, actor);
                assert_eq!(card(state, man), id(MAN), "his copy stays");
            }
            man
        }
        other => panic!("unknown entry {other}"),
    };

    at("newer copy");
    let mut aegises = Vec::new();
    let (kinds, ended) = newer.split_once('/').unwrap_or((newer, ""));
    for kind in kinds.split(',') {
        match kind {
            "none" => {}
            "stage" | "woodland" => {
                let (_, land) = animated.unwrap();
                if !copies_what_it_enters_as {
                    saheeli_copies(state, actor, fragile, host, land);
                }
                state.objects.get_mut(host).tapped = false;
                if kind == "stage" {
                    let arbor = put(state, opponent, "Dryad Arbor", Zone::Battlefield);
                    pool(state, actor, &[], 2);
                    activate(state, host, 0, &[arbor]);
                    settle_first(state);
                    assert_eq!(card(state, host), id("Dryad Arbor"), "Stage's copy");
                } else {
                    for name in ["Lightning Bolt", "Island", STRIX] {
                        put(state, actor, name, Zone::Graveyard);
                    }
                    let copied = put(state, actor, cards.aegis, Zone::Graveyard);
                    pool(state, actor, &[ManaColor::G, ManaColor::G], 2);
                    activate(state, host, 0, &[copied]);
                    settle_first(state);
                    assert_eq!(card(state, host), id(cards.aegis), "Woodland's copy");
                }
            }
            "curie-by-aegis" | "curie-itself" => {
                if kind == "curie-by-aegis" {
                    aegises.push(aegis_copies(state, actor, fragile, host, CURIE));
                }
                let exiled = put(state, actor, cards.aegis, Zone::Battlefield);
                if !has_type(state, exiled, CardType::Artifact) {
                    coat(state, actor, exiled);
                }
                state.objects.get_mut(host).summoning_sick = false;
                pool(state, actor, &[ManaColor::U], 1);
                activate(state, host, 0, &[]);
                settle_choosing(state, exiled);
                assert_eq!(card(state, host), id(cards.aegis), "Curie's copy");
            }
            "saheeli" => {
                let model = put(state, actor, cards.saheeli, Zone::Battlefield);
                saheeli_copies(state, actor, fragile, host, model);
            }
            _ => aegises.push(aegis_copies(state, actor, fragile, host, cards.aegis)),
        }
    }
    at("newer copy ends");
    if ended == "aegis" || ended == "both" || ended == "ended" {
        for &aegis in &aegises {
            leaves(state, aegis);
        }
    }
    if ended == "saheeli" || ended == "both" || ended == "ended" && aegises.is_empty() {
        if absorbing && !own_ends {
            // His own copy lasts until his controller's next turn.
            to_main_of(state, opponent);
        } else if !own_ends {
            to_next_main(state, actor);
        }
    }
    if entry.ends_with("-ended") {
        to_next_main_stifled(state, actor);
    } else if entry.ends_with("-again") {
        to_next_main(state, actor);
    }
    assert_eq!(zone(state, host), Zone::Battlefield, "the host is gone");
    if newer == "woodland/ended" && copies_what_it_enters_as && !absorbing {
        let (nissa, _) = animated.unwrap();
        targeting(state, actor, fragile, |state| {
            activate(state, nissa, 0, &[host]);
            settle_first(state);
        });
    }

    let expected = match (newer, shown(newer)) {
        ("stage", _) => "Dryad Arbor",
        (_, 'e') if late || entry.ends_with("-ended") => MAN,
        (_, 'e') if entry.ends_with("-again") => CARD_DEFS[card(state, host) as usize].name,
        ("woodland/ended", _) if copies_what_it_enters_as => WOODLAND,
        (_, 'e') => cards.entry,
        (_, 'a') => cards.aegis,
        _ => cards.saheeli,
    };
    if card(state, host) != id(expected) {
        let shows = CARD_DEFS[card(state, host) as usize].name;
        WRONG.with(|wrong| wrong.set(Some(shows)));
    }

    at("first copier");
    // For Absorbing Man it can be the opponent's turn by now.
    let (actor, opponent) = if absorbing {
        (state.active_player, state.active_player.opponent())
    } else {
        (actor, opponent)
    };
    let donor = match via {
        "direct" => host,
        "image" => enters_as(state, actor, IMAGE, &[ManaColor::U], 1, host),
        "springheart" => springheart_token(state, actor, fragile, host),
        "saheeli" => {
            let stone = put(state, actor, "Mind Stone", Zone::Battlefield);
            saheeli_copies(state, actor, fragile, stone, host);
            stone
        }
        "absorbing" => {
            let man = put(state, actor, "Absorbing Man", Zone::Battlefield);
            pass_until(state, |s| s.active_player != actor);
            pass_until(state, |s| {
                s.active_player == actor && s.step == Step::Upkeep
            });
            if !has_type(state, host, CardType::Artifact) && !has_type(state, host, CardType::Land)
            {
                targeting(state, actor, fragile, |state| coat(state, actor, host));
            }
            pass_until(state, |s| s.active_player == actor && s.step == Step::Main1);
            settle_choosing(state, host);
            assert_eq!(card(state, man), card(state, host), "Absorbing Man's copy");
            man
        }
        "tyrant" => {
            assert_eq!(card(state, host), id(TYRANT), "no Tyrant");
            assert!(!state.objects.get(host).v4.is_token, "a token leaves none");
            leaves(state, host);
            newest_token(state, id(TYRANT))
        }
        other => panic!("unknown copier {other}"),
    };
    assert_eq!(zone(state, donor), Zone::Battlefield, "the donor is gone");

    at("Metamorph");
    if !has_type(state, donor, CardType::Artifact) && !has_type(state, donor, CardType::Creature) {
        targeting(state, actor, fragile && donor == host, |state| {
            coat(state, actor, donor)
        });
    }
    if absorbing && is_legendary(state, donor) && state.objects.get(donor).controller == actor {
        // The legend rule would take one of the two, so the other player makes the copy.
        if live_until_cleanup || via == "saheeli" || state.objects.get(host).controller != actor {
            metamorph_returns_at_once(state, opponent, donor);
        } else {
            to_main_of(state, opponent);
            metamorph_returns_as(state, opponent, donor);
        }
        return Position {
            state: state.clone(),
            host,
            aegises,
            fragile,
            absorbing,
        };
    }
    // A copy of Absorbing Man is legendary and has his name, so the opponent makes it.
    let returner = if via == "absorbing" {
        to_next_main(state, opponent);
        opponent
    } else {
        actor
    };
    metamorph_returns_as(state, returner, donor);
    Position {
        state: state.clone(),
        host,
        aegises,
        fragile,
        absorbing,
    }
}

/// What happens afterwards, in five orders, and in two more for Absorbing Man.
fn afterwards(position: &Position, actor: PlayerId, order: usize) {
    let mut state = position.state.clone();
    let state = &mut state;
    at("entered");
    goes_on(state);
    let host_leaves = |state: &mut GameState| {
        leaves(state, position.host);
        at("host left");
        goes_on(state);
    };
    let aegis_leaves = |state: &mut GameState| {
        for &aegis in &position.aegises {
            leaves(state, aegis);
        }
        at("Aegis left");
        goes_on(state);
    };
    let next_turn = |state: &mut GameState| {
        to_next_main(state, actor);
        at("next turn");
        goes_on(state);
    };
    match order {
        0 => {
            host_leaves(state);
            next_turn(state);
        }
        1 => {
            aegis_leaves(state);
            next_turn(state);
            host_leaves(state);
        }
        2 => {
            next_turn(state);
            aegis_leaves(state);
            next_turn(state);
        }
        // His own copy ends and he makes no other.
        5 => {
            to_next_main_stifled(state, actor);
            at("his turn");
            goes_on(state);
            aegis_leaves(state);
        }
        6 => {
            aegis_leaves(state);
            to_next_main_stifled(state, actor);
            at("his turn");
            goes_on(state);
            host_leaves(state);
        }
        // Saheeli's copy goes onto the host after the Metamorph entered.
        _ => {
            if order == 3 {
                aegis_leaves(state);
            }
            next_turn(state);
            let model = put(state, actor, "Gurmag Angler", Zone::Battlefield);
            at("a later Saheeli");
            if zone(state, position.host) != Zone::Battlefield {
                return;
            }
            saheeli_copies(state, actor, position.fragile, position.host, model);
            goes_on(state);
            if order == 4 {
                aegis_leaves(state);
            }
            next_turn(state);
        }
    }
}

fn caught<T>(play: impl FnOnce() -> T) -> Result<T, String> {
    catch_unwind(AssertUnwindSafe(play)).map_err(|payload| {
        let text = payload
            .downcast_ref::<String>()
            .cloned()
            .or_else(|| payload.downcast_ref::<&str>().map(|text| text.to_string()))
            .unwrap_or_else(|| "panic".to_owned());
        let text: String = text.split_whitespace().collect::<Vec<_>>().join(" ");
        let text: String = text.chars().take(150).collect();
        let kind = if text.starts_with("STOP") { "" } else { "- " };
        format!("{kind}{text} @{}", AT.with(|cell| cell.get()))
    })
}

fn outcome(actor: PlayerId, entry: &str, newer: &str, via: &str) -> String {
    WRONG.with(|wrong| wrong.set(None));
    let outcome = played(actor, entry, newer, via);
    match WRONG.with(|wrong| wrong.get()) {
        None => outcome,
        Some(card) => format!("{outcome} # shows {card} instead"),
    }
}

fn played(actor: PlayerId, entry: &str, newer: &str, via: &str) -> String {
    let position = match caught(|| position(actor, entry, newer, via)) {
        Ok(position) => position,
        Err(text) => return text,
    };
    let orders = if position.absorbing { 7 } else { 5 };
    let bad: Vec<String> = (0..orders)
        .filter_map(|order| {
            caught(|| afterwards(&position, actor, order))
                .err()
                .map(|text| format!("[{order}] {text}"))
        })
        .collect();
    if bad.is_empty() {
        "goes on".to_owned()
    } else {
        bad.join(" ; ")
    }
}

fn compare(entry: &str) {
    std::panic::set_hook(Box::new(|_| {}));
    let mut rows = 0;
    for newer in NEWER {
        for via in VIA {
            let seats = [P0, P1].map(|actor| outcome(actor, entry, newer, via));
            if seats[0] == seats[1] {
                println!("ROW|{entry}|{newer}|{via}|both|{}", seats[0]);
            } else {
                println!("ROW|{entry}|{newer}|{via}|P0|{}", seats[0]);
                println!("ROW|{entry}|{newer}|{via}|P1|{}", seats[1]);
            }
            rows += 1;
        }
    }
    println!("ROWS|{entry}|{rows}");
    panic!("red on purpose, so that the log keeps the rows");
}

#[test]
fn copy_chain_probe_cast_metamorph() {
    compare("cast-metamorph");
}

#[test]
fn copy_chain_probe_cast_metamorph_of_metamorph() {
    compare("cast-metamorph-of-metamorph");
}

#[test]
fn copy_chain_probe_returned_metamorph() {
    compare("returned-metamorph");
}

#[test]
fn copy_chain_probe_image() {
    compare("image");
}

#[test]
fn copy_chain_probe_spider_man() {
    compare("spider-man");
}

#[test]
fn copy_chain_probe_tyrant_token() {
    compare("tyrant-token");
}

#[test]
fn copy_chain_probe_springheart_token() {
    compare("springheart-token");
}

#[cfg(feature = "popular-202612-fixtures")]
#[test]
fn copy_chain_probe_mockingbird() {
    compare("mockingbird");
}

#[test]
fn copy_chain_probe_absorbing_none() {
    compare("absorbing-none");
}

#[test]
fn copy_chain_probe_absorbing_other() {
    compare("absorbing-other");
}

#[test]
fn copy_chain_probe_absorbing_other_ended() {
    compare("absorbing-other-ended");
}

#[test]
fn copy_chain_probe_absorbing_other_again() {
    compare("absorbing-other-again");
}

#[test]
fn copy_chain_probe_absorbing_other_late() {
    compare("absorbing-other-late");
}

#[test]
fn copy_chain_probe_absorbing_golem() {
    compare("absorbing-golem");
}

#[test]
fn copy_chain_probe_absorbing_golem_ended() {
    compare("absorbing-golem-ended");
}

#[test]
fn copy_chain_probe_absorbing_golem_again() {
    compare("absorbing-golem-again");
}

#[test]
fn copy_chain_probe_absorbing_golem_late() {
    compare("absorbing-golem-late");
}

#[test]
fn copy_chain_probe_absorbing_absorbing() {
    compare("absorbing-absorbing");
}

#[test]
fn copy_chain_probe_absorbing_absorbing_ended() {
    compare("absorbing-absorbing-ended");
}

#[test]
fn copy_chain_probe_absorbing_absorbing_again() {
    compare("absorbing-absorbing-again");
}

#[test]
fn copy_chain_probe_absorbing_absorbing_late() {
    compare("absorbing-absorbing-late");
}

#[test]
fn copy_chain_probe_echoing_deeps() {
    compare("echoing-deeps");
}
