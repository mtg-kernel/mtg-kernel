//! #1619: Badgermole Cub reads "Whenever you tap a creature for mana, add an
//! additional {G}." A creature that is tapped and sacrificed for its own mana
//! was still tapped for mana, so each Cub that is left adds {G}.
//!
//! Every position is played for both seats, live and with a reload before
//! each decision.
#![cfg(feature = "eternal-fixtures")]

use mtg_kernel::card_def::{card_id_by_name, CardType, CARD_DEFS};
use mtg_kernel::engine::{self, Action, Decision, ReplacedManaAbilityV1};
use mtg_kernel::eternal_lurrus_v1::add_companions;
use mtg_kernel::ids::{ObjectId, PlayerId};
use mtg_kernel::mana::ManaColor;
use mtg_kernel::rl::legal_action_candidates_v1;
use mtg_kernel::state::{GameObject, GameState, ObjectStateV4, Step, Target, Zone};
use mtg_kernel::surface_v2::{SurfaceAction, SurfaceDecision};

const CUB: &str = "Badgermole Cub";
const TREASURE: &str = "Treasure Token";

/// Artifacts that are tapped and sacrificed for mana of any color: name,
/// generic mana to pay, and amount made.
const SOURCES: [(&str, u8, u8); 4] = [
    (TREASURE, 0, 1),
    ("Lotus Petal", 0, 1),
    ("Black Lotus", 0, 3),
    ("Chromatic Star", 1, 1),
];
const FIVE_COLORS: [ManaColor; 5] = [
    ManaColor::W,
    ManaColor::U,
    ManaColor::B,
    ManaColor::R,
    ManaColor::G,
];

struct Game {
    state: GameState,
    player: PlayerId,
    reload: bool,
}

/// Every seat, live and reloaded: `player`'s first main phase, with twenty
/// Islands in each library.
fn games() -> impl Iterator<Item = Game> {
    [PlayerId::P0, PlayerId::P1]
        .into_iter()
        .flat_map(|player| [false, true].map(|reload| (player, reload)))
        .map(|(player, reload)| {
            let ids = vec![id("Island"); 20];
            let mut state = GameState::new_from_libraries(
                &ids,
                &ids,
                |id| CARD_DEFS[id as usize].object_name.into(),
                0x1619,
            );
            state.active_player = player;
            state.priority_player = player;
            state.step = Step::Main1;
            Game {
                state,
                player,
                reload,
            }
        })
}

fn id(name: &str) -> u16 {
    card_id_by_name(name).unwrap_or_else(|| panic!("{name}"))
}

/// A mana pool in the engine's order.
fn pool(mana: &[(ManaColor, u8)]) -> [u8; 6] {
    let mut pool = [0; 6];
    for &(color, amount) in mana {
        pool[color.pool_index()] += amount;
    }
    pool
}

impl Game {
    fn put_for(&mut self, player: PlayerId, name: &str, zone: Zone) -> ObjectId {
        let card_def = id(name);
        let mut v4 = ObjectStateV4::from_card_def(card_def);
        v4.is_token = CARD_DEFS[card_def as usize].is_token;
        let object = self.state.objects.push(GameObject {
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
            v4,
            spell_copy_origin: None,
            plotted_turn: None,
            zone_change_count: 0,
        });
        let seat = &mut self.state.players[player.index()];
        match zone {
            Zone::Hand => seat.hand.push(object),
            Zone::Battlefield => seat.battlefield.push(object),
            _ => panic!("helper zone"),
        }
        object
    }

    fn put(&mut self, name: &str, zone: Zone) -> ObjectId {
        self.put_for(self.player, name, zone)
    }

    fn set_mana(&mut self, player: PlayerId, mana: &[(ManaColor, u8)]) {
        self.state.players[player.index()].mana_pool = pool(mana);
    }

    fn mana(&self) -> [u8; 6] {
        self.state.players[self.player.index()].mana_pool
    }

    /// The same game, to try one line without changing the other.
    fn copy(&self) -> Game {
        Game {
            state: self.state.clone(),
            ..*self
        }
    }

    fn label(&self) -> String {
        format!("{:?}, reload {}", self.player, self.reload)
    }

    fn next(&mut self) -> Decision {
        if self.reload {
            let saved = serde_json::to_vec(&self.state).unwrap();
            self.state = serde_json::from_slice(&saved).unwrap();
        }
        let decision = engine::advance_until_decision(&mut self.state);
        assert!(
            !matches!(decision, Decision::Halted { .. }),
            "{}: {decision:?}",
            self.label()
        );
        decision
    }

    fn act(&mut self, action: Action) {
        self.next();
        engine::step(&mut self.state, action.clone())
            .unwrap_or_else(|error| panic!("{}: {action:?}: {error}", self.label()));
    }

    /// Plays on until `stop` holds for a decision, which it returns. Players
    /// pass, attack with nobody, pay what is asked and take the first target.
    fn play_until(&mut self, stop: impl Fn(&GameState, &Decision) -> bool) -> Decision {
        for _ in 0..200 {
            let decision = self.next();
            if stop(&self.state, &decision) {
                return decision;
            }
            let action = match decision {
                Decision::CastSpellOrPass { .. } => Action::Pass,
                Decision::DeclareAttackers { .. } => Action::DeclareAttackers(Vec::new()),
                Decision::DeclareBlockers { .. } => Action::DeclareBlockers(Vec::new()),
                Decision::OrderTriggers { pending, .. } => {
                    Action::OrderTriggers((0..pending.len()).collect())
                }
                Decision::ChooseTargets { legal_targets, .. } => {
                    Action::ChooseTarget(legal_targets[0])
                }
                Decision::ChooseEffectTargets { legal_targets, .. } => {
                    Action::ChooseEffectTarget(legal_targets[0])
                }
                Decision::ChooseEffectBoolean { .. } => Action::ChooseEffectBoolean(true),
                other => panic!("unexpected choice: {other:?}"),
            };
            self.act(action);
        }
        panic!("the game never got there");
    }

    /// Resolves everything on the stack.
    fn settle(&mut self) {
        self.play_until(|state, decision| {
            matches!(decision, Decision::CastSpellOrPass { .. })
                && state.stack.is_empty()
                && state.engine.pending_triggers.is_empty()
        });
    }

    fn cast(&mut self, name: &str) -> ObjectId {
        let card = self.put(name, Zone::Hand);
        self.act(Action::CastSpell(card));
        self.settle();
        card
    }

    fn is_creature(&self, object: ObjectId) -> bool {
        engine::object_has_type(&self.state, object, CardType::Creature)
    }

    fn on_battlefield(&self, object: ObjectId) -> bool {
        self.state
            .players
            .iter()
            .any(|seat| seat.battlefield.contains(&object))
    }

    /// Gets Tezzeret's emblem and stops at the beginning of combat, once the
    /// emblem has made `artifact` a creature. The mana pool is empty.
    fn animate(&mut self, artifact: ObjectId) {
        self.set_mana(self.player, &[(ManaColor::C, 3)]);
        let tezzeret = self.cast("Tezzeret, Cruel Captain");
        for mox in ["Mox Pearl", "Mox Jet", "Mox Ruby"] {
            let mox = self.cast(mox);
            // A tapped Mox can't help to pay for anything below.
            self.state.objects.get_mut(mox).tapped = true;
        }
        self.act(Action::ActivateAbility(tezzeret, 2));
        self.settle();
        self.play_until(|_, decision| matches!(decision, Decision::ChooseTargets { .. }));
        assert_eq!(self.state.step, Step::BeginCombat);
        self.act(Action::ChooseTarget(Target::Object(artifact)));
        self.settle();
        assert_eq!(self.state.step, Step::BeginCombat);
        assert!(self.is_creature(artifact), "{}", self.label());
        assert_eq!(self.mana(), [0; 6]);
    }

    /// The mana actions the priority menu offers from `source`, in order.
    fn taps(&mut self, source: ObjectId) -> Vec<Action> {
        let decision = self.next();
        legal_action_candidates_v1(&SurfaceDecision::Decision(decision), &self.state)
            .unwrap()
            .into_iter()
            .filter_map(|row| match row.surface_action {
                SurfaceAction::Action(action)
                    if matches!(
                        &action,
                        Action::ActivateManaAbility(id)
                            | Action::ActivateManaAbilityChoice(id, _)
                            | Action::ActivateManaAbilityWithCostTarget(id, ..)
                            | Action::ActivateReplacedManaAbilityV1(id, ..)
                            if *id == source
                    ) =>
                {
                    Some(action)
                }
                _ => None,
            })
            .collect()
    }

    /// An answer that the menu doesn't offer is refused and changes nothing.
    #[track_caller]
    fn refuse(&mut self, action: Action) {
        self.next();
        let before = self.state.diagnostic_state_hash();
        assert!(
            engine::step(&mut self.state, action.clone()).is_err(),
            "{}: {action:?}",
            self.label()
        );
        assert_eq!(
            self.state.diagnostic_state_hash(),
            before,
            "{}: {action:?}",
            self.label()
        );
    }
}

/// Each source is a creature here. Only the player's own Cubs add mana, one
/// {G} each.
#[test]
fn issue1619_a_creature_sacrificed_for_mana_adds_green_for_each_cub() {
    for (name, cost, amount) in SOURCES {
        for (cubs, opposing) in [(0, 1), (1, 0), (2, 1)] {
            for mut game in games() {
                let source = game.put(name, Zone::Battlefield);
                for _ in 0..cubs {
                    game.put(CUB, Zone::Battlefield);
                }
                for _ in 0..opposing {
                    game.put_for(game.player.opponent(), CUB, Zone::Battlefield);
                }
                game.animate(source);
                game.set_mana(game.player, &[(ManaColor::C, cost)]);
                game.act(Action::ActivateManaAbilityChoice(source, ManaColor::W));
                let label = format!("{name}, {cubs} Cubs, {}", game.label());
                assert!(!game.on_battlefield(source), "{label}");
                assert_eq!(
                    game.mana(),
                    pool(&[(ManaColor::W, amount), (ManaColor::G, cubs)]),
                    "{label}"
                );
            }
        }
    }
}

/// The same sources aren't creatures here, so a Cub adds nothing.
#[test]
fn issue1619_a_noncreature_sacrificed_for_mana_adds_no_green() {
    for (name, cost, amount) in SOURCES {
        for mut game in games() {
            game.put(CUB, Zone::Battlefield);
            let source = game.put(name, Zone::Battlefield);
            game.set_mana(game.player, &[(ManaColor::C, cost)]);
            game.act(Action::ActivateManaAbilityChoice(source, ManaColor::W));
            let label = format!("{name}, {}", game.label());
            assert!(!game.on_battlefield(source), "{label}");
            assert_eq!(game.mana(), pool(&[(ManaColor::W, amount)]), "{label}");
        }
    }
}

/// A creature that stays on the battlefield still adds exactly one {G} for
/// each Cub.
#[test]
fn issue1619_a_creature_that_stays_adds_green_once_for_each_cub() {
    for cubs in [1, 2] {
        for mut game in games() {
            for _ in 0..cubs {
                game.put(CUB, Zone::Battlefield);
            }
            let birds = game.put("Birds of Paradise", Zone::Battlefield);
            game.act(Action::ActivateManaAbilityChoice(birds, ManaColor::U));
            assert!(game.on_battlefield(birds));
            assert_eq!(
                game.mana(),
                pool(&[(ManaColor::U, 1), (ManaColor::G, cubs)]),
                "{cubs} Cubs, {}",
                game.label()
            );
        }
    }
}

/// The Cub makes a land a creature as it enters. Each land here is then
/// sacrificed for its own mana. Contamination changes the land's mana, but
/// not the Cub's.
#[test]
fn issue1619_an_animated_land_sacrificed_for_mana_adds_green() {
    let (black, green) = (ManaColor::B, ManaColor::G);
    for (name, contaminated, made) in [
        ("Phyrexian Tower", false, vec![(black, 2)]),
        ("Lazotep Quarry", false, vec![(black, 1)]),
        ("Geothermal Crevice", false, vec![(black, 1), (green, 1)]),
        ("Geothermal Crevice", true, vec![(black, 1)]),
    ] {
        for mut game in games() {
            let land = game.put(name, Zone::Battlefield);
            game.set_mana(game.player, &[(green, 1), (ManaColor::C, 1)]);
            let cub = game.cast(CUB);
            assert!(game.on_battlefield(cub) && game.is_creature(land));
            assert!(!game.state.objects.get(land).tapped);
            assert_eq!(game.mana(), [0; 6]);
            if contaminated {
                game.put_for(game.player.opponent(), "Contamination", Zone::Battlefield);
            }
            game.act(match (name, contaminated) {
                ("Geothermal Crevice", false) => Action::ActivateManaAbilityChoice(land, black),
                ("Geothermal Crevice", true) => Action::ActivateReplacedManaAbilityV1(
                    land,
                    ReplacedManaAbilityV1::Printed(black),
                    None,
                ),
                _ => Action::ActivateManaAbilityWithCostTarget(land, black, land),
            });
            let mut expected = pool(&made);
            expected[green.pool_index()] += 1;
            assert!(!game.on_battlefield(land));
            assert_eq!(
                game.mana(),
                expected,
                "{name}, Contamination {contaminated}, {}",
                game.label()
            );
        }
    }
}

/// Avalanche Riders' echo asks for {3}{R} at the next upkeep. Three Moxen make
/// {W}{B}{R}, and the resolving ability sacrifices the creature Treasure for
/// the rest. The Cub's {G} isn't part of the payment and stays in the pool.
#[test]
fn issue1619_a_creature_treasure_that_pays_for_echo_leaves_the_cubs_green() {
    for mut game in games() {
        let player = game.player;
        // The Riders come first: there is no land for them to destroy.
        game.set_mana(player, &[(ManaColor::R, 1), (ManaColor::C, 3)]);
        let riders = game.cast("Avalanche Riders");
        game.put(CUB, Zone::Battlefield);
        let treasure = game.put(TREASURE, Zone::Battlefield);
        game.animate(treasure);
        game.play_until(|state, decision| {
            state.active_player == player
                && state.step == Step::Upkeep
                && matches!(decision, Decision::CastSpellOrPass { player: asked, .. } if *asked == player)
        });
        let label = game.label();
        assert_eq!(game.state.stack.last().unwrap().source, riders, "{label}");
        assert!(game.is_creature(treasure), "{label}");
        let moxen = ["Mox Pearl", "Mox Jet", "Mox Ruby"].map(id);
        for permanent in game.state.players[player.index()].battlefield.clone() {
            if moxen.contains(&game.state.objects.get(permanent).card_def) {
                game.act(Action::ActivateManaAbility(permanent));
            }
        }
        let floating = [ManaColor::W, ManaColor::B, ManaColor::R].map(|color| (color, 1));
        assert_eq!(game.mana(), pool(&floating), "{label}");

        game.play_until(|_, decision| matches!(decision, Decision::ChooseEffectOption { .. }));
        assert!(game.on_battlefield(treasure), "{label}");
        game.act(Action::ChooseEffectOption(0));
        game.settle();
        assert!(!game.on_battlefield(treasure), "{label}: it paid");
        assert!(game.on_battlefield(riders), "{label}: echo was paid");
        assert_eq!(game.mana(), pool(&[(ManaColor::G, 1)]), "{label}");
    }
}

/// Lurrus joins the hand for {3}: a creature Treasure and two Islands pay.
/// The payment always counted the Cub's {G} when it checked for room. Now the
/// mana is really there afterwards.
#[test]
fn issue1619_a_creature_treasure_that_pays_for_a_companion_leaves_the_cubs_green() {
    for mut game in games() {
        let player = game.player;
        let mut companions = [None; 2];
        companions[player.index()] = Some(id("Lurrus of the Dream-Den"));
        add_companions(&mut game.state, companions);
        let lurrus = *game.state.exile.last().unwrap();
        game.put(CUB, Zone::Battlefield);
        let treasure = game.put(TREASURE, Zone::Battlefield);
        game.animate(treasure);
        let islands = [0; 2].map(|_| game.put("Island", Zone::Battlefield));
        // It works only as a sorcery: wait for the second main phase.
        game.play_until(|state, decision| {
            state.step == Step::Main2
                && matches!(decision, Decision::CastSpellOrPass { player: asked, .. } if *asked == player)
        });
        assert_eq!(game.mana(), [0; 6]);
        game.act(Action::ActivateAbility(lurrus, 0));
        let label = game.label();
        assert_eq!(game.state.objects.get(lurrus).zone, Zone::Hand, "{label}");
        assert!(!game.on_battlefield(treasure), "{label}: it paid");
        for island in islands {
            assert!(game.state.objects.get(island).tapped, "{label}");
        }
        assert_eq!(game.mana(), pool(&[(ManaColor::G, 1)]), "{label}");
    }
}

/// These costs have no {T} of their own, so nothing was tapped for mana
/// (106.12). Tinder Wall and the Spawn are only sacrificed. Urza taps
/// another artifact, here a creature, and Birchlore Rangers two Elves.
#[test]
fn issue1619_costs_without_a_tap_symbol_add_no_green() {
    for (name, color, amount) in [
        ("Tinder Wall", ManaColor::R, 2),
        ("Eldrazi Spawn Token", ManaColor::C, 1),
    ] {
        for mut game in games() {
            game.put(CUB, Zone::Battlefield);
            let source = game.put(name, Zone::Battlefield);
            assert!(game.is_creature(source));
            game.act(Action::ActivateManaAbility(source));
            assert!(!game.on_battlefield(source));
            assert_eq!(game.mana(), pool(&[(color, amount)]), "{name}");
        }
    }
    let blue = ManaColor::U;
    for mut game in games() {
        game.put(CUB, Zone::Battlefield);
        let urza = game.put("Urza, Lord High Artificer", Zone::Battlefield);
        let treasure = game.put(TREASURE, Zone::Battlefield);
        game.animate(treasure);
        game.act(Action::ActivateManaAbilityWithCostTarget(
            urza, blue, treasure,
        ));
        assert!(game.on_battlefield(treasure));
        assert_eq!(game.mana(), pool(&[(blue, 1)]), "{}", game.label());
    }
    for mut game in games() {
        game.put(CUB, Zone::Battlefield);
        let rangers = game.put("Birchlore Rangers", Zone::Battlefield);
        let elves = game.put("Llanowar Elves", Zone::Battlefield);
        game.act(Action::ActivateManaAbilityWithTwoCostTargetsV1(
            rangers,
            blue,
            [rangers, elves],
        ));
        assert_eq!(game.mana(), pool(&[(blue, 1)]), "{}", game.label());
    }
}

/// The Wondrous Wasp takes one Cub's abilities away. Only the other adds {G}.
#[test]
fn issue1619_a_cub_without_abilities_adds_no_green() {
    for mut game in games() {
        let stung = game.put(CUB, Zone::Battlefield);
        game.put(CUB, Zone::Battlefield);
        let treasure = game.put(TREASURE, Zone::Battlefield);
        let wasp = game.put("The Wondrous Wasp", Zone::Hand);
        game.set_mana(game.player, &[(ManaColor::U, 1), (ManaColor::C, 1)]);
        game.act(Action::CastSpell(wasp));
        let decision = game.play_until(|_, decision| {
            matches!(
                decision,
                Decision::ChooseTargets { .. } | Decision::ChooseEffectTargets { .. }
            )
        });
        let target = Target::Object(stung);
        game.act(match decision {
            Decision::ChooseTargets { .. } => Action::ChooseTarget(target),
            _ => Action::ChooseEffectTarget(target),
        });
        game.settle();
        game.animate(treasure);
        game.act(Action::ActivateManaAbilityChoice(treasure, ManaColor::W));
        assert_eq!(
            game.mana(),
            pool(&[(ManaColor::W, 1), (ManaColor::G, 1)]),
            "{}",
            game.label()
        );
    }
}

/// A pool holds 255 of each color, and mana that doesn't fit stops the game.
/// So a color is offered only if it fits together with the Cub's {G}. Any
/// other answer is refused before anything is paid. The Star's {1} is paid
/// from the green pool first, which makes room.
#[test]
fn issue1619_the_cubs_green_needs_room_in_the_pool() {
    for (name, cost, amount) in SOURCES {
        for mut game in games() {
            game.put(CUB, Zone::Battlefield);
            let source = game.put(name, Zone::Battlefield);
            game.animate(source);
            for green in [250, 251, 252, 253, 254, 255] {
                game.set_mana(game.player, &[(ManaColor::G, green)]);
                // The most green there can be before the Cub adds its own.
                let fits = |color: ManaColor| {
                    let made = if color == ManaColor::G { amount } else { 0 };
                    u16::from(green) - u16::from(cost) + u16::from(made) < 255
                };
                let label = format!("{name}, {green} green, {}", game.label());
                let expected: Vec<Action> = FIVE_COLORS
                    .into_iter()
                    .filter(|&color| fits(color))
                    .map(|color| Action::ActivateManaAbilityChoice(source, color))
                    .collect();
                assert_eq!(game.taps(source), expected, "{label}");
                for color in FIVE_COLORS {
                    let action = Action::ActivateManaAbilityChoice(source, color);
                    if !fits(color) {
                        game.refuse(action);
                        continue;
                    }
                    let mut copy = game.copy();
                    copy.act(action);
                    let mut left = pool(&[(ManaColor::G, green - cost)]);
                    left[color.pool_index()] += amount;
                    left[ManaColor::G.pool_index()] += 1;
                    assert_eq!(copy.mana(), left, "{label}, {color:?}");
                    // `next` fails the test if the game stopped.
                    copy.next();
                }
            }
        }
    }
}

/// The same limit for a land that is sacrificed to its own ability, also
/// when Contamination or Damping Sphere changes the land's mana.
#[test]
fn issue1619_the_cubs_green_needs_room_beside_an_animated_lands_mana() {
    let (white, black, green) = (ManaColor::W, ManaColor::B, ManaColor::G);
    let colorless = ManaColor::C;
    for (name, replacement, made, own_green) in [
        ("Phyrexian Tower", None, (black, 2), 0),
        ("Lazotep Quarry", None, (white, 1), 0),
        ("Geothermal Crevice", None, (black, 1), 1),
        ("Geothermal Crevice", Some("Contamination"), (black, 1), 0),
        (
            "Geothermal Crevice",
            Some("Damping Sphere"),
            (colorless, 1),
            0,
        ),
    ] {
        for mut game in games() {
            let land = game.put(name, Zone::Battlefield);
            game.set_mana(game.player, &[(green, 1), (colorless, 1)]);
            game.cast(CUB);
            assert!(game.is_creature(land));
            if let Some(card) = replacement {
                game.put_for(game.player.opponent(), card, Zone::Battlefield);
            }
            let action = match (name, replacement) {
                ("Geothermal Crevice", Some("Contamination")) => {
                    Action::ActivateReplacedManaAbilityV1(
                        land,
                        ReplacedManaAbilityV1::Printed(black),
                        None,
                    )
                }
                ("Geothermal Crevice", _) => Action::ActivateManaAbilityChoice(land, made.0),
                _ => Action::ActivateManaAbilityWithCostTarget(land, made.0, land),
            };
            let label = format!("{name}, {replacement:?}, {}", game.label());
            let full = 254 - own_green;
            for before in [full, full + 1] {
                game.set_mana(game.player, &[(green, before)]);
                let offered = game.taps(land).contains(&action);
                assert_eq!(offered, before == full, "{label}, {before} green");
                if !offered {
                    game.refuse(action.clone());
                    continue;
                }
                let mut copy = game.copy();
                copy.act(action.clone());
                assert!(!copy.on_battlefield(land), "{label}");
                assert_eq!(copy.mana(), pool(&[made, (green, 255)]), "{label}");
                copy.next();
            }
        }
    }
}
