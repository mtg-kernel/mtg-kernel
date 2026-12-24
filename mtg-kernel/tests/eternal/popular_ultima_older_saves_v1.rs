//! Older saves after an Ultima that comes out differently now, because a
//! Vehicle has no land type (#1519) or because a land was animated once more
//! below Witness Protection (#1442). December cards only.
//!
//! An Ultima that ended a turn stays in the history in three steps, each with
//! the whole game before and after it: `Dispose` destroys and exiles,
//! `BeforeCleanup` puts creatures with toughness 0 into the graveyard, and
//! `Expire` ends what lasts until end of turn. When a loaded game is asked for
//! a decision, it plays these steps again and compares, first the events of a
//! step and then the game after it.
//!
//! `Board` has the 17 scenes. In nine of them the Ultima did something else in
//! rules 95. The other eight are their neighbors: they differ from them in one
//! point, and there the Ultima does the same as before.
//!
//! Engine rules 95 (commit `d60c9f82efddb884874f3f783e16a9d801055885`), built
//! with the December cards, wrote the 34 saves in `fixtures/older_saves_v1`,
//! one for each scene and caster. It loaded them again and went on with each,
//! asked first and answered directly. A hash below may only come from a file
//! which that version wrote, never from a save that one of these tests makes.
//!
//! The files aren't an export of a registered match. A program built the raw
//! game, put the first permanents, hands and graveyards into place and played
//! the rest. It put the mana for the payments in by hand, except for the {G} of
//! the tapped Arbor in `Board::Shield`. No save was edited.
//!
//! One test compares the older saves place by place with those that this
//! version makes. An intended change to card numbers, events, object numbers,
//! saved fields or the order of decisions can break that, although an old save
//! still plays on. Then look for the cause and keep the files and their hashes.
#![cfg(feature = "popular-202612-fixtures")]

use mtg_kernel::card_def::{card_id_by_name, CardType, Keywords, Subtype, CARD_DEFS};
use mtg_kernel::engine::{self, Action, Decision, UnsupportedMechanic};
use mtg_kernel::eternal_premodern_p2d_v1::statics::triumph_type_options;
use mtg_kernel::ids::{ObjectId, PlayerId};
use mtg_kernel::mana::ManaColor;
use mtg_kernel::state::{GameObject, GameState, ObjectStateV4, Step, Target, Zone};
use mtg_kernel::step_bound_v1::steps_since_decision_v1;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;
use std::io::Read;

// ---- The scenes and their older saves ---------------------------------------------

struct Scene {
    name: &'static str,
    board: Board,
    /// One for each caster, in the order of `CASTERS`.
    files: [OlderSave; 2],
}

struct OlderSave {
    /// Of the unpacked bytes.
    sha256: &'static str,
    packed: &'static [u8],
}

/// "The Vehicle" is a land with Swift Reconfiguration, which is no land then.
#[derive(Clone, Copy)]
enum Board {
    /// Dryad Arbor becomes a Vehicle, then Blood Moon resolves.
    Arbor {
        /// Tamiyo's Safekeeping on the Vehicle in response to Blood Moon. In
        /// rules 95 the moon took indestructible away again, so it died.
        safekeeping: bool,
    },
    /// Yavimaya, a Plains that Nissa made a creature, and Flourishing Bloom-Kin,
    /// which is as big as the number of Forests.
    BloomKin {
        /// The Plains becomes a Vehicle. In rules 95 it was still a Forest.
        vehicle: bool,
    },
    /// Halana and Alena hold Nettlecyst, which counts artifacts and
    /// enchantments. Witness Protection is on an animated Mishra's Foundry.
    Power {
        /// The Foundry's second activation resolves after the Aura attached. In
        /// rules 95 that didn't make it an artifact again.
        again: bool,
    },
    /// As `Arbor`, and Welding Jar shields the Vehicle before Blood Moon.
    Shield {
        /// As in `Arbor`. The Vehicle needed its shield in rules 95.
        safekeeping: bool,
        /// The Arbor was tapped for {G}, which pays a part of Blood Moon.
        tapped: bool,
    },
    /// The opponent's Yavimaya, Bloom-Kin, the Vehicle and another Dryad Arbor.
    /// Safekeeping on Bloom-Kin and on the Vehicle in response to Ultima. Then
    /// only the plain Arbor dies, and in rules 95 the Vehicle was still a
    /// Forest.
    Survivor {
        /// The caster has a Plains too, which is a Forest in both versions.
        plains: bool,
    },
    /// Mutavault is activated twice, the second time below Witness Protection.
    /// In rules 95 it had no creature types then but the Aura's Citizen.
    Mutavault { beside: Beside },
    /// Pinnacle Starcage holds an Arena of Glory, which comes back tapped unless
    /// its player has a Mountain. Vision Charm made Dryad Arbor a Mountain
    /// before it became a Vehicle. In rules 95 it stayed one.
    Return {
        /// The caster has a real Mountain too.
        mountain: bool,
    },
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Beside {
    /// Shared Triumph names Elf.
    Triumph,
    /// It notes each Lhurgoyf that leaves.
    Pyrogoyf,
    Nothing,
}

macro_rules! scene {
    ($name:literal, $board:expr, $first:literal, $second:literal) => {
        Scene {
            name: $name,
            board: $board,
            files: [
                OlderSave {
                    sha256: $first,
                    packed: include_bytes!(concat!(
                        "../fixtures/older_saves_v1/",
                        $name,
                        "-p0.json.gz"
                    )),
                },
                OlderSave {
                    sha256: $second,
                    packed: include_bytes!(concat!(
                        "../fixtures/older_saves_v1/",
                        $name,
                        "-p1.json.gz"
                    )),
                },
            ],
        }
    };
}

static SCENES: [Scene; 17] = [
    scene!(
        "ultima-arbor",
        Board::Arbor { safekeeping: false },
        "3f30de2f372478d0e72ed6f708373bcefb55c9266f7095d8e98c07a3785b874b",
        "8f700a6c8f4085a4ce94e2edb4a10bac1bbc32cc6a5eff961c6077aba21f6224"
    ),
    scene!(
        "ultima-safekeeping",
        Board::Arbor { safekeeping: true },
        "28eff956fb90f23d99db59b78be0ecf4dcd77d30c2afaa20bace1540aecf7321",
        "13aade52cc3286968dae11b8fc5a754d9bd4a49088cae7ed52d5fbb9fbcbf972"
    ),
    scene!(
        "ultima-bloom-kin",
        Board::BloomKin { vehicle: true },
        "dfe539ce602eee251bf84f17606291be9fe82cbd2097a414f71cbb74b060e52c",
        "d490a54e8e70043ae18a033c2ba4419642e2ed9c81e2fc78f9abc2b8a5f8b1ad"
    ),
    scene!(
        "ultima-goes-on",
        Board::BloomKin { vehicle: false },
        "ccdce462eb17fb9e52c7b0f1cb50a3f8dd19b340ce1903cccc915c4d1c4b16a6",
        "480f7e83d2d9768697321f8f06b7250d464ed7a8b562f215e8f0002b957e14c0"
    ),
    scene!(
        "ultima-power",
        Board::Power { again: true },
        "b0fd34358df6d52602c177c845d922b6c39f0bd0e890ace4dfbd84929c071bc4",
        "37d75b10941f6a06f33a3eb5a5b37fde1985b1a581849ed0906213f991db13f8"
    ),
    scene!(
        "ultima-power-goes-on",
        Board::Power { again: false },
        "9adae8049aa201e72534c91e43e850f6ff57615aa1107cfdc97b4f6525384b2b",
        "bb7a6689c646d571f7ca16eb91a4a791f111432ea0fe0274f04c73e442c647ba"
    ),
    scene!(
        "ultima-shield",
        Board::Shield {
            safekeeping: true,
            tapped: false,
        },
        "3854f2230400c5a33677c12208d7f9aabc28e7a29e8dc3c6e10420b946cbfb5c",
        "d65d6f098bee0cf9bf293aceda5a69a0fa01af21c17abf2fcb783084f57799bb"
    ),
    scene!(
        "ultima-shield-goes-on",
        Board::Shield {
            safekeeping: false,
            tapped: false,
        },
        "4fc7784b52bd899ae9ac3cb31846a2671ec3cef23169c7f62cd53ba6e1953f67",
        "7b2a0ce960f232fb819c2ef049988af40f01ff46483c2c07edd471d8b5401b25"
    ),
    scene!(
        "ultima-shield-tapped",
        Board::Shield {
            safekeeping: true,
            tapped: true,
        },
        "e85ea0eee2906cd5c2ceb8de6b0838b3f4f9e3bede98dfc06704dbda3db4b35a",
        "275542ae2bb97bcbea2f7a2268b18487fd96daae830d4ecf55c11c8e2e64eaef"
    ),
    scene!(
        "ultima-shield-tapped-goes-on",
        Board::Shield {
            safekeeping: false,
            tapped: true,
        },
        "8831c32678fa0e0ea7fc76df141be89cf5cceaf4f92172043d1607784a5c55f8",
        "de5c18a936d075bcf1605e13daf64d3032c73d82a10640edb0293f3a855ce672"
    ),
    scene!(
        "ultima-survivor",
        Board::Survivor { plains: false },
        "0db3bee27f3dece34f0e1a7e6efb0a1cd1fad880f8bcbfeb1e6c49878ffb201d",
        "d0986d3645f26adcccbb405c8d5b62ef677d7ecc94daef334f273973867050c6"
    ),
    scene!(
        "ultima-survivor-goes-on",
        Board::Survivor { plains: true },
        "823cc15daf19ddee1a2bb69f0be8fb74c9814132d42066c6c784ea23710717ae",
        "2c10f6ea1253eb1764ccbfd914ea92961754436cbce8f5c7b36a4075666fef2c"
    ),
    scene!(
        "ultima-triumph",
        Board::Mutavault {
            beside: Beside::Triumph,
        },
        "e6e06d5bb97201a41de216f4eea55bf831fe9ed63e5649daa6917a41a6ef8d5f",
        "16cf8dfb38083aa878e2cf81dd842afe1677c82ecc21d53ce5a96a0e6ad723d5"
    ),
    scene!(
        "ultima-lhurgoyf",
        Board::Mutavault {
            beside: Beside::Pyrogoyf,
        },
        "92dfa867e3286b08525568db7bb5eaeb51de90167653a2af51f495773ababad8",
        "b602421dfa67b92297069079ac2a88a74f3362b2d9aae0092be5c07442dfa139"
    ),
    scene!(
        "ultima-mutavault-goes-on",
        Board::Mutavault {
            beside: Beside::Nothing,
        },
        "ea5ef8c5c8f979b57803377a16eab6123a84cb7f5a53e71c40eed88d5b9aff4e",
        "b687459ca87e877aab996ce6a29ab0a562520fdeacdca72277486c7cffd6b478"
    ),
    scene!(
        "ultima-return",
        Board::Return { mountain: false },
        "87136bdc555db7d96ed5d98aa3c4df378be5167504c8b5309e972eea9de733e7",
        "dc66b3446623089a2143cfa79b501339c35227dc89eda4e15291271fbe8d0cd2"
    ),
    scene!(
        "ultima-return-goes-on",
        Board::Return { mountain: true },
        "4a8430b79e7514f10df3d555b100bceefe01815a2995f11108e2300d0840725a",
        "860c86cd297a067c7f558353d527b8673d78ef2e0a913a8a3a94fd56c68948f1"
    ),
];

impl Board {
    /// Whether the Ultima comes out differently than in rules 95. An older save
    /// of the scene then stops when it is asked for a decision.
    fn changed(self) -> bool {
        match self {
            Board::Arbor { safekeeping } | Board::Shield { safekeeping, .. } => safekeeping,
            Board::BloomKin { vehicle } => vehicle,
            Board::Power { again } => again,
            Board::Survivor { plains } => !plains,
            Board::Mutavault { beside } => beside != Beside::Nothing,
            Board::Return { mountain } => !mountain,
        }
    }
}

impl Scene {
    fn older(&self, caster: PlayerId) -> Vec<u8> {
        let mut bytes = Vec::new();
        flate2::read::GzDecoder::new(self.files[caster.index()].packed)
            .read_to_end(&mut bytes)
            .expect("the save unpacks");
        bytes
    }
}

/// Each scene that rules 95 played differently, or each other one, with both
/// casters and a name for the messages.
fn cases(changed: bool) -> impl Iterator<Item = (&'static Scene, PlayerId, String)> {
    SCENES
        .iter()
        .filter(move |scene| scene.board.changed() == changed)
        .flat_map(|scene| {
            CASTERS.map(|caster| (scene, caster, format!("{}, {caster:?}", scene.name)))
        })
}

/// The caster has the first turn and casts every spell.
const CASTERS: [PlayerId; 2] = [PlayerId::P0, PlayerId::P1];
const SEED: u64 = 0x1519;

/// One card in each library, so object 0 is a hidden card, as in a real game.
const LIBRARY: &str = "Island";

/// Set up directly.
const ARBOR: &str = "Dryad Arbor";
const YAVIMAYA: &str = "Yavimaya, Cradle of Growth";
const PLAINS: &str = "Plains";
const MOUNTAIN: &str = "Mountain";
const BLOOM_KIN: &str = "Flourishing Bloom-Kin";
const HALANA: &str = "Halana and Alena, Partners";
const NETTLECYST: &str = "Nettlecyst";
const FOUNDRY: &str = "Mishra's Foundry";
const MUTAVAULT: &str = "Mutavault";
const PYROGOYF: &str = "Pyrogoyf";
const JAR: &str = "Welding Jar";
const ARENA: &str = "Arena of Glory";
/// In the graveyard from the start.
const WITNESS: &str = "Witness Protection";
const ELVES: &str = "Llanowar Elves";

const CAGE: &str = "Pinnacle Starcage";

/// Cast from the hand, each with exactly this mana added to the pool.
struct Spell {
    name: &'static str,
    colored: &'static [ManaColor],
    colorless: u8,
    /// The printed mode, counted from zero.
    mode: Option<u8>,
}

const fn paid(name: &'static str, colored: &'static [ManaColor], colorless: u8) -> Spell {
    Spell {
        name,
        colored,
        colorless,
        mode: None,
    }
}

const SWIFT: Spell = paid("Swift Reconfiguration", &[ManaColor::W], 0);
const MOON: Spell = paid("Blood Moon", &[ManaColor::R], 2);
const SAFEKEEPING: Spell = paid("Tamiyo's Safekeeping", &[ManaColor::G], 0);
/// Her +1 makes a land a creature for good and leaves no trigger behind.
const NISSA: Spell = paid(
    "Nissa, Who Shakes the World",
    &[ManaColor::G, ManaColor::G],
    3,
);
const ULTIMA: Spell = paid("Ultima", &[ManaColor::W, ManaColor::W], 3);
/// His +1 lets his player cast sorceries at any time.
const TEFERI: Spell = paid("Teferi, Time Raveler", &[ManaColor::W, ManaColor::U], 1);
const REPLENISH: Spell = paid("Replenish", &[ManaColor::W], 3);
const TRIUMPH: Spell = paid("Shared Triumph", &[ManaColor::W], 1);
const STARCAGE: Spell = paid(CAGE, &[ManaColor::W, ManaColor::W], 1);
/// Its second mode changes a land type.
const CHARM: Spell = Spell {
    name: "Vision Charm",
    colored: &[ManaColor::U],
    colorless: 0,
    mode: Some(1),
};

/// Vision Charm's two questions: how many options, and the answer.
const FORESTS: (u16, u16) = (18, 4);
const BECOME_MOUNTAINS: (u16, u16) = (5, 3);

/// The refusals that a player's program gets to see.
const NOT_AT_ITS_DECISION: &str =
    "the world is not at the decision its driver issues: advance the driver first";
const NOTHING_ISSUED: &str = "no decision was issued for this answer: advance the driver first";
const NOT_OFFERED: &str = "answer is outside the decision the driver issued";

// ---- The present version plays a scene --------------------------------------------

fn id(name: &str) -> u16 {
    card_id_by_name(name).unwrap_or_else(|| panic!("no card {name}"))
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
        other => panic!("not a zone for the setup: {other:?}"),
    }
    object
}

fn next(state: &mut GameState) -> Decision {
    let decision = engine::advance_until_decision(state);
    assert!(!matches!(decision, Decision::Halted { .. }), "{decision:?}");
    decision
}

/// Answers the decision that the game gave last.
fn answer(state: &mut GameState, action: Action) {
    engine::step(state, action.clone()).unwrap_or_else(|error| panic!("{action:?}: {error}"));
}

/// Asks first, then answers.
fn act(state: &mut GameState, action: Action) {
    next(state);
    answer(state, action);
}

/// Passes until the stack is empty.
fn settle(state: &mut GameState) {
    for _ in 0..50 {
        match next(state) {
            Decision::CastSpellOrPass { .. }
                if state.stack.is_empty() && state.engine.pending_triggers.is_empty() =>
            {
                return;
            }
            Decision::CastSpellOrPass { .. } => answer(state, Action::Pass),
            other => panic!("unexpected choice: {other:?}"),
        }
    }
    panic!("the stack did not empty");
}

/// `player` can cast a spell or pass now.
fn has_priority(state: &mut GameState, player: PlayerId) {
    match next(state) {
        Decision::CastSpellOrPass { player: asked, .. } => assert_eq!(asked, player),
        other => panic!("expected priority for {player:?}, got {other:?}"),
    }
}

/// The caster passes, then the opponent. The top of the stack resolves next.
fn both_pass(state: &mut GameState, caster: PlayerId) {
    for player in [caster, caster.opponent()] {
        has_priority(state, player);
        answer(state, Action::Pass);
    }
}

/// Only the top of the stack resolves, and nothing is asked. The rest waits.
fn resolve_top(state: &mut GameState, caster: PlayerId) {
    let below = state.stack.len() - 1;
    both_pass(state, caster);
    has_priority(state, caster);
    assert_eq!(state.stack.len(), below, "the rest of the stack waits");
}

fn choose_target(state: &mut GameState, target: ObjectId) {
    let target = Target::Object(target);
    let (legal_targets, action) = match next(state) {
        Decision::ChooseTargets { legal_targets, .. } => {
            (legal_targets, Action::ChooseTarget(target))
        }
        // Nissa's +1 says "up to one target", and that is another question.
        Decision::ChooseEffectTargets { legal_targets, .. } => {
            (legal_targets, Action::ChooseEffectTarget(target))
        }
        other => panic!("expected {target:?} as a target, got {other:?}"),
    };
    assert!(legal_targets.contains(&target), "{target:?} is legal");
    answer(state, action);
}

/// `source` asks for one of `count` options and gets `chosen`.
fn choose_option(state: &mut GameState, source: ObjectId, (count, chosen): (u16, u16)) {
    match next(state) {
        Decision::ChooseEffectOption {
            source: asks,
            option_count,
            ..
        } => assert_eq!((asks, option_count), (source, count)),
        other => panic!("expected an option for {source:?}, got {other:?}"),
    }
    answer(state, Action::ChooseEffectOption(chosen));
}

/// What there is besides the mana of the spell. Only the scenes with a tapped
/// Arbor use it.
#[derive(Clone, Copy)]
struct Extra {
    /// {G} in the pool before the spell, and still there after it.
    before: u8,
    after: u8,
    /// The only tapped permanent of the caster.
    tapped: Option<ObjectId>,
}

const NO_EXTRA: Extra = Extra {
    before: 0,
    after: 0,
    tapped: None,
};

/// A pool with this much {G} and nothing else.
fn green(count: u8) -> [u8; 6] {
    let mut pool = [0; 6];
    pool[ManaColor::G.pool_index()] = count;
    pool
}

fn tapped_permanents(state: &GameState, player: PlayerId) -> Vec<ObjectId> {
    let permanents = state.players[player.index()].battlefield.iter().copied();
    permanents
        .filter(|&card| state.objects.get(card).tapped)
        .collect()
}

/// `caster` has priority, puts `spell` on the stack and keeps priority. The mana
/// in the pool pays for it, and nothing is tapped.
fn cast(
    state: &mut GameState,
    caster: PlayerId,
    spell: &Spell,
    target: Option<ObjectId>,
) -> ObjectId {
    cast_with(state, caster, spell, target, NO_EXTRA)
}

/// The same with `extra`. {G} that is gone afterwards paid for generic mana.
fn cast_with(
    state: &mut GameState,
    caster: PlayerId,
    spell: &Spell,
    target: Option<ObjectId>,
    extra: Extra,
) -> ObjectId {
    let card = put(state, caster, spell.name, Zone::Hand);
    let below = state.stack.len();
    let pool = &mut state.players[caster.index()].mana_pool;
    assert_eq!(*pool, green(extra.before), "floats before {}", spell.name);
    for color in spell.colored {
        pool[color.pool_index()] += 1;
    }
    pool[ManaColor::C.pool_index()] = spell.colorless - (extra.before - extra.after);
    match next(state) {
        Decision::CastSpellOrPass {
            player,
            castable_spells,
            ..
        } => {
            assert_eq!(player, caster, "who can cast {}", spell.name);
            assert!(castable_spells.contains(&card), "{}", spell.name);
        }
        other => panic!("{} can't be cast at {other:?}", spell.name),
    }
    answer(state, Action::CastSpell(card));
    if let Some(mode) = spell.mode {
        match next(state) {
            Decision::ChooseSpellMode { legal_modes, .. } => assert!(legal_modes.contains(&mode)),
            other => panic!("expected the modes of {}, got {other:?}", spell.name),
        }
        answer(state, Action::ChooseSpellMode(mode));
    }
    if let Some(target) = target {
        choose_target(state, target);
    }
    has_priority(state, caster);
    assert_eq!(zone(state, card), Zone::Stack, "{}", spell.name);
    assert_eq!(state.stack.len(), below + 1, "{}", spell.name);
    let pool = state.players[caster.index()].mana_pool;
    assert_eq!(pool, green(extra.after), "{} is paid", spell.name);
    let tapped: Vec<ObjectId> = extra.tapped.into_iter().collect();
    assert_eq!(tapped_permanents(state, caster), tapped, "{}", spell.name);
    card
}

fn cast_permanent(
    state: &mut GameState,
    caster: PlayerId,
    spell: &Spell,
    target: Option<ObjectId>,
) -> ObjectId {
    let card = cast(state, caster, spell, target);
    settle(state);
    assert_eq!(zone(state, card), Zone::Battlefield, "{}", spell.name);
    card
}

/// The first ability of `source` goes on the stack and waits there. Exactly
/// `colorless` mana is added and paid.
fn activate(
    state: &mut GameState,
    caster: PlayerId,
    source: ObjectId,
    colorless: u8,
    target: Option<ObjectId>,
) {
    let below = state.stack.len();
    let floats = state.players[caster.index()].mana_pool;
    let tapped = tapped_permanents(state, caster);
    state.players[caster.index()].mana_pool[ManaColor::C.pool_index()] += colorless;
    has_priority(state, caster);
    answer(state, Action::ActivateAbility(source, 0));
    if let Some(target) = target {
        choose_target(state, target);
    }
    // The ability is on the stack only after this.
    has_priority(state, caster);
    assert_eq!(state.stack.len(), below + 1, "the ability of {source:?}");
    assert_eq!(state.players[caster.index()].mana_pool, floats, "it's paid");
    assert_eq!(tapped_permanents(state, caster), tapped, "nothing tapped");
}

fn zone(state: &GameState, object: ObjectId) -> Zone {
    state.objects.get(object).zone
}

fn is(state: &GameState, object: ObjectId, card_type: CardType) -> bool {
    engine::object_has_type(state, object, card_type)
}

fn indestructible(state: &GameState, object: ObjectId) -> bool {
    engine::has_effective_keyword(state, object, Keywords::INDESTRUCTIBLE)
}

fn life(state: &GameState, player: PlayerId) -> i32 {
    state.players[player.index()].life
}

fn size(state: &GameState, creature: ObjectId) -> (i32, i32) {
    (
        engine::effective_power(state, creature),
        engine::effective_toughness(state, creature),
    )
}

/// Swift Reconfiguration on `land` made it a Vehicle and nothing else.
fn check_vehicle(state: &GameState, land: ObjectId) {
    for (card_type, expected) in [
        (CardType::Artifact, true),
        (CardType::Land, false),
        (CardType::Creature, false),
    ] {
        let found = is(state, land, card_type);
        assert_eq!(found, expected, "the Vehicle, {card_type:?}");
    }
}

/// Swift Reconfiguration makes the creature `land` a Vehicle. The stack is empty
/// before and after it.
fn make_vehicle(state: &mut GameState, caster: PlayerId, land: ObjectId, extra: Extra) {
    assert!(is(state, land, CardType::Creature));
    let swift = cast_with(state, caster, &SWIFT, Some(land), extra);
    settle(state);
    assert_eq!(zone(state, swift), Zone::Battlefield, "{}", SWIFT.name);
    check_vehicle(state, land);
}

/// Safekeeping resolves while the rest of the stack waits.
fn protect(state: &mut GameState, caster: PlayerId, target: ObjectId) {
    cast(state, caster, &SAFEKEEPING, Some(target));
    resolve_top(state, caster);
    assert!(indestructible(state, target), "{}", SAFEKEEPING.name);
}

fn set_up_arbor(state: &mut GameState, caster: PlayerId, safekeeping: bool) {
    let arbor = put(state, caster, ARBOR, Zone::Battlefield);
    make_vehicle(state, caster, arbor, NO_EXTRA);
    moon(state, caster, arbor, safekeeping, NO_EXTRA);
}

/// Blood Moon resolves, with Safekeeping on the Vehicle in response or not. The
/// Vehicle is no land, so the moon leaves it indestructible.
fn moon(state: &mut GameState, caster: PlayerId, arbor: ObjectId, safekeeping: bool, extra: Extra) {
    let after = Extra {
        before: 0,
        after: 0,
        ..extra
    };
    let moon = cast_with(state, caster, &MOON, None, Extra { after: 0, ..extra });
    if safekeeping {
        cast_with(state, caster, &SAFEKEEPING, Some(arbor), after);
    }
    settle(state);
    assert_eq!(zone(state, moon), Zone::Battlefield, "{}", MOON.name);
    let expected = if safekeeping { 22 } else { 20 };
    assert_eq!(life(state, caster), expected);
    assert_eq!(indestructible(state, arbor), safekeeping, "the Vehicle");
}

fn set_up_bloom_kin(state: &mut GameState, caster: PlayerId, vehicle: bool) {
    let yavimaya = put(state, caster, YAVIMAYA, Zone::Battlefield);
    let plains = put(state, caster, PLAINS, Zone::Battlefield);
    let bloom_kin = put(state, caster, BLOOM_KIN, Zone::Battlefield);
    let nissa = cast_permanent(state, caster, &NISSA, None);
    activate(state, caster, nissa, 0, Some(plains));
    settle(state);
    assert_eq!(size(state, plains), (3, 3), "{PLAINS} after the +1");
    assert!(is(state, plains, CardType::Creature));
    if vehicle {
        make_vehicle(state, caster, plains, NO_EXTRA);
    }
    for (land, expected) in [(yavimaya, true), (plains, !vehicle)] {
        let forest = engine::has_effective_subtype(state, land, Subtype::Forest);
        assert_eq!(forest, expected, "{land} is a Forest");
    }
    let forests = if vehicle { 1 } else { 2 };
    assert_eq!(size(state, bloom_kin), (forests, forests), "{BLOOM_KIN}");
}

/// After Teferi's +1 the caster can cast Replenish in response.
fn teferi(state: &mut GameState, caster: PlayerId) {
    let teferi = cast_permanent(state, caster, &TEFERI, None);
    activate(state, caster, teferi, 0, None);
    settle(state);
}

/// Replenish puts Witness Protection from the graveyard onto `host`, while the
/// rest of the stack waits.
fn witness(state: &mut GameState, caster: PlayerId, aura: ObjectId, host: ObjectId) {
    let below = state.stack.len();
    assert_eq!(zone(state, aura), Zone::Graveyard);
    let replenish = cast(state, caster, &REPLENISH, None);
    both_pass(state, caster);
    choose_target(state, host);
    has_priority(state, caster);
    assert_eq!(state.stack.len(), below, "the rest of the stack waits");
    assert_eq!(zone(state, replenish), Zone::Graveyard);
    assert_eq!(zone(state, aura), Zone::Battlefield);
    assert_eq!(state.objects.get(host).attachments, [aura], "{WITNESS}");
}

fn set_up_power(state: &mut GameState, caster: PlayerId, again: bool) {
    let halana = put(state, caster, HALANA, Zone::Battlefield);
    let nettlecyst = put(state, caster, NETTLECYST, Zone::Battlefield);
    let foundry = put(state, caster, FOUNDRY, Zone::Battlefield);
    let aura = put(state, caster, WITNESS, Zone::Graveyard);
    // Equip {2}.
    activate(state, caster, nettlecyst, 2, Some(halana));
    settle(state);
    assert_eq!(state.objects.get(halana).attachments, [nettlecyst]);
    teferi(state, caster);

    activate(state, caster, foundry, 2, None);
    settle(state);
    assert!(is(state, foundry, CardType::Creature) && is(state, foundry, CardType::Artifact));
    if again {
        activate(state, caster, foundry, 2, None);
    }
    witness(state, caster, aura, foundry);
    if again {
        resolve_top(state, caster);
    }
    assert!(state.stack.is_empty());
    assert!(is(state, foundry, CardType::Creature));
    // The later of the Aura and the last activation says what the Foundry is.
    assert_eq!(is(state, foundry, CardType::Artifact), again, "{FOUNDRY}");
    let expected = if again { (2, 2) } else { (1, 1) };
    assert_eq!(size(state, foundry), expected, "{FOUNDRY}");
    // 2/3, and Nettlecyst counts itself, Witness Protection and the Foundry if
    // that is an artifact.
    let expected = if again { (5, 6) } else { (4, 5) };
    assert_eq!(size(state, halana), expected, "{HALANA}");
}

fn shield_count(state: &GameState) -> usize {
    let eternal = state.eternal_v1.as_ref();
    eternal.map_or(0, |eternal| eternal.e7b.shields.len())
}

/// Returns the Arbor if it is tapped.
fn set_up_shield(
    state: &mut GameState,
    caster: PlayerId,
    safekeeping: bool,
    tapped: bool,
) -> Option<ObjectId> {
    let arbor = put(state, caster, ARBOR, Zone::Battlefield);
    let jar = put(state, caster, JAR, Zone::Battlefield);
    let mut extra = NO_EXTRA;
    if tapped {
        act(state, Action::ActivateManaAbility(arbor));
        has_priority(state, caster);
        assert_eq!(state.players[caster.index()].mana_pool, green(1));
        extra = Extra {
            before: 1,
            after: 1,
            tapped: Some(arbor),
        };
    }
    make_vehicle(state, caster, arbor, extra);
    activate(state, caster, jar, 0, Some(arbor));
    settle(state);
    assert_eq!(zone(state, jar), Zone::Graveyard);
    assert_eq!(shield_count(state), 1, "one shield");
    // The {G} of the Arbor pays for a part of the moon.
    moon(state, caster, arbor, safekeeping, extra);
    assert_eq!(shield_count(state), 1, "one shield");
    assert_eq!(state.objects.get(arbor).tapped, tapped);
    extra.tapped
}

/// The plain Arbor keeps Bloom-Kin alive until the Ultima. Returns Bloom-Kin and
/// the Vehicle.
fn set_up_survivor(state: &mut GameState, caster: PlayerId, plains: bool) -> [ObjectId; 2] {
    put(state, caster.opponent(), YAVIMAYA, Zone::Battlefield);
    let bloom_kin = put(state, caster, BLOOM_KIN, Zone::Battlefield);
    let vehicle = put(state, caster, ARBOR, Zone::Battlefield);
    put(state, caster, ARBOR, Zone::Battlefield);
    if plains {
        put(state, caster, PLAINS, Zone::Battlefield);
    }
    make_vehicle(state, caster, vehicle, NO_EXTRA);
    let forest = engine::has_effective_subtype(state, vehicle, Subtype::Forest);
    assert!(!forest, "the Vehicle is a Forest");
    let forests = if plains { 2 } else { 1 };
    assert_eq!(size(state, bloom_kin), (forests, forests), "{BLOOM_KIN}");
    [bloom_kin, vehicle]
}

fn set_up_mutavault(state: &mut GameState, caster: PlayerId, beside: Beside) {
    // Shared Triumph only offers types of cards that its player owns.
    put(state, caster, ELVES, Zone::Graveyard);
    let aura = put(state, caster, WITNESS, Zone::Graveyard);
    let mutavault = put(state, caster, MUTAVAULT, Zone::Battlefield);
    let pyrogoyf =
        (beside == Beside::Pyrogoyf).then(|| put(state, caster, PYROGOYF, Zone::Battlefield));
    if beside == Beside::Triumph {
        let triumph = cast(state, caster, &TRIUMPH, None);
        both_pass(state, caster);
        let options = triumph_type_options(state, caster);
        let elf = options.iter().position(|&option| option == Subtype::Elf);
        let elf = u16::try_from(elf.expect("Elf is offered")).unwrap();
        let count = u16::try_from(options.len()).unwrap();
        choose_option(state, triumph, (count, elf));
        settle(state);
        assert_eq!(zone(state, triumph), Zone::Battlefield);
    }
    teferi(state, caster);

    activate(state, caster, mutavault, 1, None);
    settle(state);
    assert!(is(state, mutavault, CardType::Creature));
    activate(state, caster, mutavault, 1, None);
    witness(state, caster, aura, mutavault);
    resolve_top(state, caster);
    assert!(state.stack.is_empty());
    assert!(is(state, mutavault, CardType::Creature));
    // The second activation resolved after the Aura attached, so Mutavault has
    // every creature type again (613.7).
    for subtype in [Subtype::Elf, Subtype::Lhurgoyf] {
        let found = engine::has_effective_subtype(state, mutavault, subtype);
        assert!(found, "{MUTAVAULT} is no {subtype:?}");
    }
    let expected = if beside == Beside::Triumph { 3 } else { 2 };
    assert_eq!(size(state, mutavault), (expected, expected), "{MUTAVAULT}");
    if let Some(pyrogoyf) = pyrogoyf {
        // A creature card and a sorcery card lie in the graveyards.
        assert_eq!(size(state, pyrogoyf), (2, 3), "{PYROGOYF}");
    }
}

/// The caster's permanents that count as Mountains.
fn mountains(state: &GameState, caster: PlayerId) -> Vec<ObjectId> {
    let permanents = state.players[caster.index()].battlefield.iter().copied();
    permanents
        .filter(|&card| engine::has_effective_subtype(state, card, Subtype::Mountain))
        .collect()
}

/// Returns the Arbor and the real Mountain.
fn set_up_return(
    state: &mut GameState,
    caster: PlayerId,
    mountain: bool,
) -> (ObjectId, Option<ObjectId>) {
    let arena = put(state, caster, ARENA, Zone::Battlefield);
    let mountain = mountain.then(|| put(state, caster, MOUNTAIN, Zone::Battlefield));
    let nissa = cast_permanent(state, caster, &NISSA, None);
    activate(state, caster, nissa, 0, Some(arena));
    settle(state);
    assert!(is(state, arena, CardType::Creature));
    assert_eq!(size(state, arena), (3, 3), "{ARENA} after the +1");
    // Its trigger exiles artifacts and creatures with mana value 2 or less.
    cast_permanent(state, caster, &STARCAGE, None);
    assert_eq!(zone(state, arena), Zone::Exile, "{ARENA}");

    let arbor = put(state, caster, ARBOR, Zone::Hand);
    act(state, Action::PlayLand(arbor));
    has_priority(state, caster);
    assert_eq!(zone(state, arbor), Zone::Battlefield);
    assert!(state.stack.is_empty());
    assert_eq!(mountains(state, caster), Vec::from_iter(mountain));
    (arbor, mountain)
}

/// In response to the Ultima the Arbor becomes a Mountain, then a Vehicle, then
/// indestructible.
fn respond_return(
    state: &mut GameState,
    caster: PlayerId,
    arbor: ObjectId,
    mountain: Option<ObjectId>,
) {
    let below = state.stack.len();
    let charm = cast(state, caster, &CHARM, None);
    both_pass(state, caster);
    choose_option(state, charm, FORESTS);
    choose_option(state, charm, BECOME_MOUNTAINS);
    has_priority(state, caster);
    assert_eq!(state.stack.len(), below, "the Ultima waits");
    let mut expected = Vec::from_iter(mountain);
    expected.push(arbor);
    assert_eq!(mountains(state, caster), expected, "after {}", CHARM.name);

    assert!(is(state, arbor, CardType::Creature));
    cast(state, caster, &SWIFT, Some(arbor));
    resolve_top(state, caster);
    check_vehicle(state, arbor);
    protect(state, caster, arbor);
    assert_eq!(life(state, caster), 22);
    // The Vehicle is no land, so it is no Mountain.
    assert_eq!(mountains(state, caster), Vec::from_iter(mountain));
}

/// The same play that made the older saves, up to the first menu after the turn
/// of the Ultima. The header says what is put in by hand.
fn play(board: Board, caster: PlayerId) -> GameState {
    let name = |id: u16| CARD_DEFS[id as usize].object_name.into();
    let library = [id(LIBRARY)];
    let mut game = GameState::new_from_libraries_with_starting_player_v1(
        &library, &library, name, SEED, caster,
    );
    game.step = Step::Main1;
    let state = &mut game;
    let mut tapped = None;
    let mut survivors = None;
    let mut returning = None;
    match board {
        Board::Arbor { safekeeping } => set_up_arbor(state, caster, safekeeping),
        Board::BloomKin { vehicle } => set_up_bloom_kin(state, caster, vehicle),
        Board::Power { again } => set_up_power(state, caster, again),
        Board::Shield {
            safekeeping,
            tapped: before,
        } => tapped = set_up_shield(state, caster, safekeeping, before),
        Board::Survivor { plains } => survivors = Some(set_up_survivor(state, caster, plains)),
        Board::Mutavault { beside } => set_up_mutavault(state, caster, beside),
        Board::Return { mountain } => returning = Some(set_up_return(state, caster, mountain)),
    }
    assert_eq!((state.active_player, state.step), (caster, Step::Main1));

    let extra = Extra { tapped, ..NO_EXTRA };
    let ultima = cast_with(state, caster, &ULTIMA, None, extra);
    if let Some(targets) = survivors {
        for target in targets {
            protect(state, caster, target);
        }
        assert_eq!(life(state, caster), 24);
    }
    if let Some((arbor, mountain)) = returning {
        respond_return(state, caster, arbor, mountain);
    }
    assert_eq!(state.stack.len(), 1, "only the Ultima is left");
    both_pass(state, caster);
    asks_for_the_menu(state, caster);
    assert_eq!(zone(state, ultima), Zone::Exile, "{}", ULTIMA.name);
    if let Some([bloom_kin, vehicle]) = survivors {
        check_vehicle(state, vehicle);
        if board.changed() {
            assert_eq!(zone(state, bloom_kin), Zone::Graveyard, "no Forest is left");
        } else {
            assert_eq!(zone(state, bloom_kin), Zone::Battlefield);
            assert_eq!(size(state, bloom_kin), (1, 1), "only the {PLAINS} is left");
        }
    }
    game
}

/// The saved menu: the opponent's upkeep, right after the turn of the Ultima.
fn asks_for_the_menu(game: &mut GameState, caster: PlayerId) {
    has_priority(game, caster.opponent());
    assert_eq!(game.active_player, caster.opponent(), "the next turn");
    assert_eq!(game.step, Step::Upkeep);
    assert!(game.stack.is_empty() && game.engine.pending_triggers.is_empty());
}

/// The saved menu was answered with a pass. The opponent draws, and the game
/// plays on to their first main phase.
fn plays_on(game: &mut GameState, caster: PlayerId) {
    let opponent = caster.opponent();
    for _ in 0..20 {
        match next(game) {
            Decision::CastSpellOrPass { player, .. } if game.step == Step::Main1 => {
                assert_eq!((player, game.active_player), (opponent, opponent));
                assert!(game.stack.is_empty());
                assert_eq!(game.players[opponent.index()].hand.len(), 1, "one draw");
                return;
            }
            Decision::CastSpellOrPass { .. } => answer(game, Action::Pass),
            other => panic!("unexpected choice: {other:?}"),
        }
    }
    panic!("no main phase");
}

/// What it costs to ask a loaded game for its menu, in steps of
/// `step_bound_v1`. No save has that count, so it is 0 after loading.
///
/// The menu doesn't offer the end of a selection. Before the game refuses it,
/// it asks for the menu again by itself, and the count keeps that work. The
/// menu stays on record then, so a second refusal adds nothing. A call of
/// `advance_until_decision` clears the count when it ends, so its own work
/// can't be read from here.
fn work_of_asking(saved: &[u8], label: &str) -> u64 {
    let mut game = load(saved);
    assert_eq!(steps_since_decision_v1(&game), 0, "{label}: loaded");
    let [asking, again] = [1, 2].map(|time| {
        let refused = engine::step(&mut game, Action::FinishEffectSelection);
        let work = steps_since_decision_v1(&game);
        assert_eq!(refused, Err(NOT_OFFERED.to_string()), "{label}: {time}");
        let same = save(&game) == saved;
        assert!(same, "{label}: refusal {time} changed the saved game");
        work
    });
    assert!(asking > 0, "{label}: asking is counted");
    assert_eq!(again, asking, "{label}: the second refusal adds nothing");
    asking
}

/// The running game and fresh loads of its save go on, asked first and answered
/// directly, and end in the same game. A direct answer costs exactly the asking
/// more.
fn goes_on(running: &GameState, saved: &[u8], caster: PlayerId, label: &str) {
    let same = save(&load(saved)) == saved;
    assert!(same, "{label}: loading changes it");
    let asking = work_of_asking(saved, label);
    let mut running = running.clone();
    let mut asked = load(saved);
    let [in_play, after_asking] = [&mut running, &mut asked].map(|game| {
        asks_for_the_menu(game, caster);
        answer(game, Action::Pass);
        steps_since_decision_v1(game)
    });
    // It plays the Ultima again.
    assert!(after_asking > 0, "{label}: an answer is counted");
    assert_eq!(in_play, after_asking, "{label}: the work of the answer");
    let mut direct = load(saved);
    let taken = engine::step(&mut direct, Action::Pass);
    let at_once = steps_since_decision_v1(&direct);
    assert_eq!(taken, Ok(()), "{label}");
    assert_eq!(at_once, asking + after_asking, "{label}");
    for game in [&mut running, &mut asked, &mut direct] {
        plays_on(game, caster);
    }
    assert!(asked == running, "{label}: asked first, another game");
    assert!(
        direct == running,
        "{label}: answered directly, another game"
    );
}

// ---- Reading a save ---------------------------------------------------------------

fn load(bytes: &[u8]) -> GameState {
    serde_json::from_slice(bytes).expect("the save loads")
}

fn save(state: &GameState) -> Vec<u8> {
    serde_json::to_vec(state).unwrap()
}

fn json_of(bytes: &[u8]) -> Value {
    serde_json::from_slice(bytes).unwrap()
}

fn history(game: &Value) -> &[Value] {
    let history = &game["engine"]["event_history"];
    history.as_array().expect("the history is a list")
}

/// The name of an operation. It is the only key, or the whole value.
fn kind(value: &Value) -> &str {
    if let Some(name) = value.as_str() {
        return name;
    }
    let keys = value.as_object().and_then(|value| value.keys().next());
    keys.expect("a value with its kind")
}

fn number(value: &Value) -> usize {
    usize::try_from(value.as_u64().expect("a number")).unwrap()
}

/// One of the two games inside a record. Its history is left out there.
fn game_in(world: &Value) -> Value {
    let bytes: Vec<u8> = serde_json::from_value(world["bytes"].clone()).expect("the bytes");
    json_of(&bytes)
}

/// The rest of `world`: how many rows of history the game has, and the step
/// around it. The engine compares these too.
fn beside_the_game(world: &Value) -> Value {
    let mut rest = world.clone();
    let bytes = rest.as_object_mut().and_then(|rest| rest.remove("bytes"));
    assert!(bytes.is_some(), "a game without its bytes");
    rest
}

/// A step of an Ultima.
struct Recorded<'a> {
    /// The row where its events begin, and the row with its record. The first
    /// is the number of rows that the game had before the step.
    first: usize,
    row: usize,
    record: &'a Value,
}

/// The three steps of the only Ultima in this game.
fn steps(game: &Value) -> [Recorded<'_>; 3] {
    let mut found = Vec::new();
    for (row, event) in history(game).iter().enumerate() {
        let record = &event["TimeStopJournalV1"]["journal"];
        if record.is_object() {
            assert_eq!(number(&record["output"]["history_count"]), row);
            found.push(Recorded {
                first: number(&record["original"]["history_count"]),
                row,
                record,
            });
        }
    }
    let kinds: Vec<&str> = found
        .iter()
        .map(|step| kind(&step.record["operation"]))
        .collect();
    assert_eq!(kinds, ["Dispose", "BeforeCleanup", "Expire"]);
    found.try_into().ok().expect("three steps")
}

/// The number of the card with this name after `earlier` others. There are no
/// further ones.
fn numbered(game: &Value, name: &str, earlier: usize) -> ObjectId {
    let objects = game["objects"]["items"].as_array().expect("the objects");
    let wanted = json!(id(name));
    let found: Vec<usize> = (0..objects.len())
        .filter(|&at| objects[at]["card_def"] == wanted)
        .collect();
    assert_eq!(found.len(), earlier + 1, "how many {name}");
    ObjectId(u32::try_from(found[earlier]).unwrap())
}

/// Each place where two saves differ, as a JSON pointer. A list of another
/// length is one place, and so is a field that only one of them has.
fn differences(ours: &Value, older: &Value, place: &str, found: &mut Vec<String>) {
    match (ours, older) {
        (Value::Object(ours), Value::Object(older)) => {
            let keys: BTreeSet<&String> = ours.keys().chain(older.keys()).collect();
            for key in keys {
                let place = format!("{place}/{key}");
                match (ours.get(key), older.get(key)) {
                    (Some(ours), Some(older)) => differences(ours, older, &place, found),
                    _ => found.push(place),
                }
            }
        }
        (Value::Array(ours), Value::Array(older)) if ours.len() == older.len() => {
            for (at, (ours, older)) in ours.iter().zip(older).enumerate() {
                differences(ours, older, &format!("{place}/{at}"), found);
            }
        }
        _ if ours != older => found.push(place.to_owned()),
        _ => {}
    }
}

// ---- What an Ultima did -----------------------------------------------------------

#[derive(Clone, Copy, PartialEq, Eq)]
enum Rules {
    /// Those of rules 95.
    Older,
    Now,
}

/// What the record of `Dispose` holds.
struct Outcome {
    /// Its events in their order.
    events: Vec<Value>,
    /// The last sizes of the creatures that left this turn.
    sizes: Value,
    /// The notes about each Lhurgoyf that left while Pyrogoyf was there.
    notes: Value,
    /// The regeneration shields before and after it.
    shields: [Value; 2],
    /// A permanent that is there after it, and whether it is tapped then.
    tapped: Option<(ObjectId, bool)>,
}

fn moved(object: ObjectId, from: Zone, to: Zone, controller: PlayerId) -> Value {
    json!({
        "ZoneChange": {
            "object": object,
            "from": from,
            "to": to,
            "controller_before": controller,
        }
    })
}

/// The mark in front of a departure: none of the permanent's own abilities
/// worked anymore.
fn marked(object: ObjectId) -> Value {
    json!({
        "PrintedAbilitiesRemovedBeforeZoneChange": {
            "object": object,
            "zone_change_count": 0,
        }
    })
}

fn last_size(object: ObjectId, power: i32, toughness: i32) -> Value {
    json!({
        "source": { "object": object, "zone_change_count": 0 },
        "power": power,
        "toughness": toughness,
    })
}

/// A whole note. The mask has 1 for white, 8 for red and 16 for green.
fn note(object: ObjectId, name: &str, color_mask: u8, werewolf: bool, caster: PlayerId) -> Value {
    json!({
        "link": { "object": object, "zone_change_count": 0 },
        "turn": { "turn": 1, "active": caster },
        "power": 2,
        "facts": {
            "source": {
                "source": object,
                "card_def": id(name),
                "owner": caster,
                "controller": caster,
                "zone": Zone::Battlefield,
                "zone_change_count": 0,
            },
            "color_mask": color_mask,
            "lifelink": false,
            "deathtouch": false,
            "werewolf": werewolf,
        },
    })
}

/// A save leaves an empty list out.
fn list(rows: Vec<Value>) -> Value {
    if rows.is_empty() {
        Value::Null
    } else {
        rows.into()
    }
}

/// What `rules` make of the Ultima in this scene. `game` only gives the numbers
/// of the cards.
fn outcome(board: Board, rules: Rules, game: &Value, caster: PlayerId) -> Outcome {
    let now = rules == Rules::Now;
    let card = |name: &str| numbered(game, name, 0);
    let died = |card: ObjectId| moved(card, Zone::Battlefield, Zone::Graveyard, caster);
    let mut events = Vec::new();
    let mut sizes = Vec::new();
    let mut notes = Vec::new();
    let mut shields = [Value::Null, Value::Null];
    let mut tapped = None;
    match board {
        Board::Arbor { safekeeping } => {
            if !(now && safekeeping) {
                let arbor = card(ARBOR);
                events = vec![marked(arbor), died(arbor)];
            }
        }
        Board::BloomKin { vehicle } => {
            let [plains, bloom_kin] = [PLAINS, BLOOM_KIN].map(card);
            events = vec![died(plains), died(bloom_kin)];
            if !vehicle {
                sizes.push(last_size(plains, 3, 3));
            }
            let forests = if now && vehicle { 1 } else { 2 };
            sizes.push(last_size(bloom_kin, forests, forests));
        }
        Board::Power { again } => {
            let [halana, nettlecyst, foundry] = [HALANA, NETTLECYST, FOUNDRY].map(card);
            let counted = if now && again { 3 } else { 2 };
            let power = json!({
                "PowerBeforeLeavingBattlefield": {
                    "object": halana,
                    "zone_change_count": 0,
                    "power": 2 + counted,
                }
            });
            events = vec![
                power,
                died(halana),
                died(nettlecyst),
                marked(foundry),
                died(foundry),
            ];
            let land = if again { 2 } else { 1 };
            sizes = vec![
                last_size(halana, 2 + counted, 3 + counted),
                last_size(foundry, land, land),
            ];
        }
        Board::Shield {
            safekeeping,
            tapped: before,
        } => {
            let arbor = card(ARBOR);
            let shield = json!([[
                { "object": arbor, "zone_change_count": 0 },
                { "player": caster, "turn": 1, "active": caster, "count": 0 },
            ]]);
            if now && safekeeping {
                shields = [shield.clone(), shield];
                tapped = Some((arbor, before));
            } else {
                // It regenerates, and that taps it if it isn't tapped yet.
                if !before {
                    events.push(json!({ "Tap": { "object": arbor } }));
                }
                shields = [shield, Value::Null];
                tapped = Some((arbor, true));
            }
        }
        // Bloom-Kin and the Vehicle are indestructible in both versions.
        Board::Survivor { .. } => {
            let plain = numbered(game, ARBOR, 1);
            events = vec![died(plain)];
            sizes = vec![last_size(plain, 1, 1)];
        }
        Board::Mutavault { beside } => {
            let mutavault = card(MUTAVAULT);
            events = vec![marked(mutavault), died(mutavault)];
            let boosted = now && beside == Beside::Triumph;
            let land = if boosted { 3 } else { 2 };
            sizes.push(last_size(mutavault, land, land));
            if beside == Beside::Pyrogoyf {
                let pyrogoyf = card(PYROGOYF);
                events.push(died(pyrogoyf));
                sizes.push(last_size(pyrogoyf, 2, 3));
                if now {
                    // Green and white from the Aura, and every creature type.
                    notes.push(note(mutavault, MUTAVAULT, 17, true, caster));
                }
                notes.push(note(pyrogoyf, PYROGOYF, 8, false, caster));
            }
        }
        Board::Return { mountain } => {
            let [cage, arena] = [CAGE, ARENA].map(card);
            let back = moved(arena, Zone::Exile, Zone::Battlefield, caster);
            events = vec![died(cage), back];
            // From when Starcage exiled it as a creature.
            sizes = vec![last_size(arena, 3, 3)];
            tapped = Some((arena, now && !mountain));
        }
    }
    events.push(moved(card(ULTIMA.name), Zone::Stack, Zone::Exile, caster));
    Outcome {
        events,
        sizes: list(sizes),
        notes: list(notes),
        shields,
        tapped,
    }
}

/// `game` holds one finished Ultima, and its `Dispose` did exactly what `rules`
/// say.
fn check_ultima(game: &Value, board: Board, rules: Rules, caster: PlayerId, label: &str) {
    let [dispose, _, _] = steps(game);
    let source = &dispose.record["operation"]["Dispose"]["item"]["source"];
    let ultima = numbered(game, ULTIMA.name, 0);
    assert_eq!(*source, json!(ultima), "{label}: what ended the turn");
    let expected = outcome(board, rules, game, caster);
    let events = &history(game)[dispose.first..dispose.row];
    assert_eq!(events, expected.events, "{label}: the events");

    let [before, after] = ["original", "output"].map(|world| game_in(&dispose.record[world]));
    let sizes = &after["creature_stats_lki_v1"];
    assert_eq!(*sizes, expected.sizes, "{label}: the last sizes");
    let notes = &after["eternal_v1"]["c8c"]["departed_lhurgoyfs"];
    assert_eq!(*notes, expected.notes, "{label}: the notes");
    let shields = [&before, &after].map(|game| &game["eternal_v1"]["e7b"]["shields"]);
    let [first, second] = &expected.shields;
    assert_eq!(shields, [first, second], "{label}: the shields");
    if let Some((object, tapped)) = expected.tapped {
        for game in [&after, game] {
            let card = &game["objects"]["items"][object.0 as usize];
            assert_eq!(card["zone"], json!(Zone::Battlefield), "{label}");
            assert_eq!(card["tapped"], json!(tapped), "{label}: tapped");
        }
    }
    if let Board::Shield { tapped, .. } = board {
        let arbor = &before["objects"]["items"][numbered(game, ARBOR, 0).0 as usize];
        assert_eq!(arbor["tapped"], json!(tapped), "{label}: before it");
    }
}

/// Where the first difference is.
enum First {
    /// In the first event of `Dispose`.
    Event,
    /// In these places of the game after `Dispose`. All its events are equal.
    GameAfter(Vec<String>),
    /// In the events of `BeforeCleanup`. All of `Dispose` is equal.
    BeforeCleanup,
}

fn first_difference(board: Board, game: &Value) -> First {
    let one_size =
        || ["power", "toughness"].map(|field| format!("/creature_stats_lki_v1/0/{field}"));
    match board {
        Board::Arbor { .. } | Board::Power { .. } | Board::Shield { tapped: false, .. } => {
            First::Event
        }
        Board::BloomKin { .. } => First::GameAfter(one_size().to_vec()),
        Board::Shield { tapped: true, .. } => First::GameAfter(vec!["/eternal_v1/e7b".into()]),
        Board::Survivor { .. } => First::BeforeCleanup,
        Board::Mutavault { beside } => First::GameAfter(if beside == Beside::Pyrogoyf {
            vec!["/eternal_v1/c8c/departed_lhurgoyfs".into()]
        } else {
            one_size().to_vec()
        }),
        Board::Return { .. } => {
            let arena = numbered(game, ARENA, 0);
            First::GameAfter(vec![format!("/objects/items/{}/tapped", arena.0)])
        }
    }
}

// ---- Tests ------------------------------------------------------------------------

/// Runs `work` on a thread with a large stack, as the engine's binaries do. A
/// loaded game plays the Ultima again from the games inside the save.
fn on_big_stack(work: fn()) {
    std::thread::Builder::new()
        .name("popular-ultima-older-saves-v1".to_owned())
        .stack_size(64 << 20)
        .spawn(work)
        .expect("the thread starts")
        .join()
        .expect("the test on the large stack");
}

/// Each save holds one finished Ultima that did what rules 95 made of the
/// scene. Object 0 is a hidden card.
#[test]
fn issue1519_the_older_ultima_saves_are_the_recorded_files() {
    for (scene, caster, label) in cases(true).chain(cases(false)) {
        let bytes = scene.older(caster);
        let digest = format!("{:x}", Sha256::digest(&bytes));
        assert_eq!(digest, scene.files[caster.index()].sha256, "{label}");
        let saved = json_of(&bytes);
        assert_eq!(saved["engine"].get("halted"), Some(&Value::Null), "{label}");
        let hidden = &saved["objects"]["items"][0];
        assert_eq!(hidden["card_def"], json!(id(LIBRARY)), "{label}");
        assert_eq!(hidden["zone"], json!(Zone::Library), "{label}");
        check_ultima(&saved, scene.board, Rules::Older, caster, &label);
    }
}

/// The present version plays the same scenes. In the nine that come out
/// differently now, every row of the history before the changed step is equal,
/// also the game from right before it. In that step either the first event
/// differs, or all events are equal and the game after it differs in the named
/// places. Nothing else in the record of the step differs then. The saves of the
/// other eight scenes are equal in every place.
///
/// With one Yavimaya of the opponent and no land left, Bloom-Kin is a 0/0. So it
/// goes to the graveyard in the second step, after a first one that is equal.
#[test]
fn issue1519_an_older_ultima_save_differs_first_where_the_land_rule_counts() {
    on_big_stack(|| {
        for (scene, caster, label) in cases(true) {
            let board = scene.board;
            let older = json_of(&scene.older(caster));
            let own = json_of(&save(&play(board, caster)));
            check_ultima(&own, board, Rules::Now, caster, &label);

            let first = first_difference(board, &own);
            let [our_dispose, our_cleanup, _] = steps(&own);
            let [older_dispose, older_cleanup, _] = steps(&older);
            let (ours, theirs) = if matches!(first, First::BeforeCleanup) {
                (our_cleanup, older_cleanup)
            } else {
                (our_dispose, older_dispose)
            };
            assert_eq!(ours.first, theirs.first, "{label}");
            let [our_rows, older_rows] = [&own, &older].map(history);
            let same = our_rows[..ours.first] == older_rows[..theirs.first];
            assert!(same, "{label}: a row before the step");
            for part in ["original", "operation"] {
                let same = ours.record[part] == theirs.record[part];
                assert!(same, "{label}: {part}");
            }
            let our_events = &our_rows[ours.first..ours.row];
            let older_events = &older_rows[theirs.first..theirs.row];
            match first {
                First::Event => {
                    assert_ne!(our_events[0], older_events[0], "{label}");
                    if matches!(board, Board::Power { .. }) {
                        // Only the power in it, 5 instead of 4.
                        assert_eq!(our_events[1..], older_events[1..], "{label}");
                    }
                }
                First::GameAfter(places) => {
                    assert_eq!(our_events, older_events, "{label}");
                    let outputs = [&ours, &theirs].map(|step| &step.record["output"]);
                    let [our_rest, older_rest] = outputs.map(beside_the_game);
                    assert_eq!(our_rest, older_rest, "{label}: beside the game");
                    let [our_game, older_game] = outputs.map(game_in);
                    let mut found = Vec::new();
                    differences(&our_game, &older_game, "", &mut found);
                    assert_eq!(found, places, "{label}");
                    if matches!(board, Board::Shield { .. }) {
                        // That place is new, and only the shield is in it.
                        let [_, left] = outcome(board, Rules::Now, &own, caster).shields;
                        let [new, old] =
                            [&our_game, &older_game].map(|game| game["eternal_v1"].get("e7b"));
                        assert_eq!(new, Some(&json!({ "shields": left })), "{label}");
                        assert_eq!(old, None, "{label}");
                    }
                }
                First::BeforeCleanup => {
                    let bloom_kin = numbered(&own, BLOOM_KIN, 0);
                    let died = moved(bloom_kin, Zone::Battlefield, Zone::Graveyard, caster);
                    assert_eq!(our_events, [died], "{label}");
                    assert!(older_events.is_empty(), "{label}: {older_events:?}");
                }
            }
        }
        for (scene, caster, label) in cases(false) {
            let own = json_of(&save(&play(scene.board, caster)));
            let mut found = Vec::new();
            differences(&own, &json_of(&scene.older(caster)), "", &mut found);
            assert!(found.is_empty(), "{label}: {found:?}");
        }
    });
}

/// An answer right after loading is refused if the Ultima comes out differently
/// now, and the saved game stays the same. Rules 95 accepted it. Before an
/// answer counts, the game asks for its decision again on a copy. The copy stops
/// and is thrown away, so the loaded game itself isn't stopped.
///
/// The first refusal uses up the one time that the game asks again by itself,
/// and it keeps the work of that check, which plays the Ultima again. Neither
/// is in a save. The next refusals add nothing.
#[test]
fn issue1519_a_direct_answer_to_a_changed_older_ultima_save_is_refused() {
    on_big_stack(|| {
        for (scene, caster, label) in cases(true) {
            let bytes = scene.older(caster);
            let mut game = load(&bytes);
            assert!(save(&game) == bytes, "{label}: loading changes nothing");
            assert_eq!(steps_since_decision_v1(&game), 0, "{label}: loaded");
            let mut work = Vec::new();
            for refusal in [NOT_AT_ITS_DECISION, NOTHING_ISSUED, NOTHING_ISSUED] {
                let refused = engine::step(&mut game, Action::Pass);
                work.push(steps_since_decision_v1(&game));
                assert_eq!(refused, Err(refusal.to_string()), "{label}");
                assert_eq!(game.engine.halted, None, "{label}");
                assert!(save(&game) == bytes, "{label}: {refusal}");
                assert!(game.observation_journal.notes().is_empty(), "{label}");
            }
            assert!(work[0] > 0, "{label}: the check is counted");
            assert_eq!(work, [work[0]; 3], "{label}: a later refusal adds nothing");
        }
    });
}

/// Asked for its decision, such a game stops, and no answer is taken any more.
/// The error always names object 0. Here that is a card in a library, and
/// nothing about it is shown. In the saved game only `engine.halted` changes.
/// Without it the save is the same byte for byte. The question clears the count
/// of the work, and a refusal after it adds none.
#[test]
fn issue1519_asking_stops_a_changed_older_ultima_save() {
    on_big_stack(|| {
        let mechanic = UnsupportedMechanic::InvalidEffectContinuation;
        let source = ObjectId(0);
        for (scene, caster, label) in cases(true) {
            let bytes = scene.older(caster);
            let mut game = load(&bytes);
            assert_eq!(zone(&game, source), Zone::Library, "{label}");
            for _ in 0..2 {
                assert_eq!(
                    engine::advance_until_decision(&mut game),
                    Decision::Halted { mechanic, source },
                    "{label}"
                );
                assert_eq!(steps_since_decision_v1(&game), 0, "{label}: stopped");
                let refused = engine::step(&mut game, Action::Pass);
                assert_eq!(steps_since_decision_v1(&game), 0, "{label}: refused");
                assert_eq!(refused, Err(NOT_OFFERED.to_string()), "{label}");
                assert_eq!(game.engine.halted, Some((mechanic, source)), "{label}");
                assert!(game.observation_journal.notes().is_empty(), "{label}");

                let mut unmarked = game.clone();
                unmarked.engine.halted = None;
                assert!(save(&unmarked) == bytes, "{label}: more than the mark");
            }
        }
    });
}

/// In the neighbors the Ultima does the same as in rules 95, and the older
/// saves go on.
#[test]
fn issue1519_an_older_ultima_save_with_the_same_outcome_goes_on() {
    on_big_stack(|| {
        for (scene, caster, label) in cases(false) {
            let own = play(scene.board, caster);
            goes_on(&own, &scene.older(caster), caster, &label);
        }
    });
}

/// New saves of the nine changed scenes aren't affected. They hold the Ultima as
/// it comes out now, and they go on.
#[test]
fn issue1519_a_new_save_after_a_changed_ultima_goes_on() {
    on_big_stack(|| {
        for (scene, caster, label) in cases(true) {
            let own = play(scene.board, caster);
            goes_on(&own, &save(&own), caster, &label);
        }
    });
}
