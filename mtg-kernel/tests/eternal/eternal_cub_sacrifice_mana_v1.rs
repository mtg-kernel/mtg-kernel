//! #1619: Badgermole Cub reads "Whenever you tap a creature for mana, add an
//! additional {G}." A creature that is tapped and sacrificed for its own mana
//! was still tapped for mana, so each Cub that is left adds {G}.
//!
//! Every position is played for both seats, live and with a reload before
//! each decision.
#![cfg(feature = "eternal-fixtures")]

use mtg_kernel::card_def::{card_id_by_name, CardType, CARD_DEFS};
use mtg_kernel::engine::{self, Action, Decision, ReplacedManaAbilityV1, UnsupportedMechanic};
use mtg_kernel::eternal_lurrus_v1::add_companions;
use mtg_kernel::ids::{ObjectId, PlayerId};
use mtg_kernel::mana::ManaColor;
use mtg_kernel::premodern_ordered_public_v1::observe;
use mtg_kernel::rl::legal_action_candidates_v1;
use mtg_kernel::state::{GameObject, GameState, ObjectStateV4, Step, Target, Zone};
use mtg_kernel::surface_v2::{SurfaceAction, SurfaceDecision};
use sha2::{Digest, Sha256};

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

    /// Casts The Wondrous Wasp, which takes the abilities of `target` for as
    /// long as it stays on the battlefield.
    fn sting(&mut self, target: ObjectId) -> ObjectId {
        let wasp = self.put("The Wondrous Wasp", Zone::Hand);
        self.set_mana(self.player, &[(ManaColor::U, 1), (ManaColor::C, 1)]);
        self.act(Action::CastSpell(wasp));
        let decision = self.play_until(|_, decision| {
            matches!(
                decision,
                Decision::ChooseTargets { .. } | Decision::ChooseEffectTargets { .. }
            )
        });
        let target = Target::Object(target);
        self.act(match decision {
            Decision::ChooseTargets { .. } => Action::ChooseTarget(target),
            _ => Action::ChooseEffectTarget(target),
        });
        self.settle();
        wasp
    }

    /// Plays on until the player may act in `step` of a turn of theirs.
    fn play_until_own(&mut self, step: Step) {
        let player = self.player;
        self.play_until(|state, decision| {
            state.active_player == player
                && state.step == step
                && matches!(decision, Decision::CastSpellOrPass { player: asked, .. } if *asked == player)
        });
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

    /// The Moxen from `animate` untap each turn. This taps them again.
    fn tap_moxen(&mut self) {
        let moxen = ["Mox Pearl", "Mox Jet", "Mox Ruby"].map(id);
        for permanent in self.state.players[self.player.index()].battlefield.clone() {
            let object = self.state.objects.get_mut(permanent);
            if moxen.contains(&object.card_def) {
                object.tapped = true;
            }
        }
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

/// Avalanche Riders' echo, {3}{R}, waits on the stack: its controller has a
/// Cub, a creature Treasure and three Moxen. Returns the Riders and the
/// Treasure.
fn await_riders_echo(game: &mut Game) -> (ObjectId, ObjectId) {
    // The Riders come first: there is no land for them to destroy.
    game.set_mana(game.player, &[(ManaColor::R, 1), (ManaColor::C, 3)]);
    let riders = game.cast("Avalanche Riders");
    game.put(CUB, Zone::Battlefield);
    let treasure = game.put(TREASURE, Zone::Battlefield);
    game.animate(treasure);
    game.play_until_own(Step::Upkeep);
    let label = game.label();
    assert_eq!(game.state.stack.last().unwrap().source, riders, "{label}");
    assert!(game.is_creature(treasure), "{label}");
    (riders, treasure)
}

/// Three Moxen make {W}{B}{R}, and the resolving ability sacrifices the
/// creature Treasure for the rest. The Cub's {G} isn't part of the payment and
/// stays in the pool.
#[test]
fn issue1619_a_creature_treasure_that_pays_for_echo_leaves_the_cubs_green() {
    for mut game in games() {
        let (riders, treasure) = await_riders_echo(&mut game);
        let label = game.label();
        let moxen = ["Mox Pearl", "Mox Jet", "Mox Ruby"].map(id);
        for permanent in game.state.players[game.player.index()].battlefield.clone() {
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

/// The Treasure makes {R} and floating green pays {3}. With 254 green the
/// Cub's {G} just fits before the three are spent. With 255 there is no room,
/// and the echo is paid without it. Declined, it costs only the Riders.
#[test]
fn issue1619_the_last_green_that_fits_is_added() {
    for mut game in games() {
        let (riders, treasure) = await_riders_echo(&mut game);
        game.tap_moxen();
        for (floating, left) in [(100, 98), (253, 251), (254, 252), (255, 252)] {
            for pay in [true, false] {
                let mut copy = game.copy();
                copy.set_mana(copy.player, &[(ManaColor::G, floating)]);
                let label = format!("{floating} green, paid {pay}, {}", copy.label());
                copy.play_until(|_, decision| {
                    matches!(decision, Decision::ChooseEffectOption { .. })
                });
                copy.act(Action::ChooseEffectOption(u16::from(!pay)));
                copy.settle();
                assert_eq!(copy.on_battlefield(riders), pay, "{label}");
                assert_eq!(copy.on_battlefield(treasure), !pay, "{label}");
                let left = if pay { left } else { floating };
                assert_eq!(copy.mana(), pool(&[(ManaColor::G, left)]), "{label}");
            }
        }
    }
}

/// Lurrus joins the hand for {3}: a creature Treasure and two Islands pay.
/// The payment always counted the Cub's {G} when it checked for room. Now the
/// mana is really there afterwards. A hundred other permanents don't matter.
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
        for _ in 0..100 {
            game.put_for(player.opponent(), "Island", Zone::Battlefield);
        }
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
        game.sting(stung);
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

/// Tries the creature `star` with different floating mana. Its {1} is paid
/// with whatever leaves enough room. Its owner usually spends the colorless
/// mana first. Where that leaves no room for the new mana, green pays
/// instead, and the colorless mana stays.
fn check_star(game: &mut Game, star: ObjectId) {
    let (green, colorless) = (ManaColor::G, ManaColor::C);
    for (floating, color, left) in [
        (100, ManaColor::W, Some((101, 0))),
        (100, green, Some((102, 0))),
        (253, green, Some((255, 0))),
        (254, ManaColor::W, Some((255, 0))),
        (254, green, Some((255, 1))),
        (255, ManaColor::W, Some((255, 1))),
        (255, ManaColor::R, Some((255, 1))),
        (255, green, None),
    ] {
        game.set_mana(game.player, &[(green, floating), (colorless, 1)]);
        let label = format!("{floating} green, {color:?}, {}", game.label());
        let action = Action::ActivateManaAbilityChoice(star, color);
        assert_eq!(game.taps(star).contains(&action), left.is_some(), "{label}");
        let Some((green_left, colorless_left)) = left else {
            game.refuse(action);
            continue;
        };
        let mut copy = game.copy();
        copy.act(action);
        let mut expected = pool(&[(green, green_left), (colorless, colorless_left)]);
        if color != green {
            expected[color.pool_index()] = 1;
        }
        assert_eq!(copy.mana(), expected, "{label}");
        assert!(!copy.on_battlefield(star), "{label}");
        copy.next();
    }
}

#[test]
fn issue1619_a_stars_own_cost_makes_room_for_the_cubs_green() {
    for mut game in games() {
        game.put(CUB, Zone::Battlefield);
        let star = game.put("Chromatic Star", Zone::Battlefield);
        game.animate(star);
        check_star(&mut game, star);
    }
}

/// The Wondrous Wasp stings the player's Cub. In the player's next turn it
/// becomes a copy of `name` and a creature. The copied permanent came to the
/// battlefield after it and is a creature too. Returns both, the Wasp first.
fn wasp_copy_of(game: &mut Game, name: &str) -> [ObjectId; 2] {
    let cub = game.put(CUB, Zone::Battlefield);
    let wasp = game.sting(cub);
    let original = game.put(name, Zone::Battlefield);
    let coating = game.put("Liquimetal Coating", Zone::Battlefield);
    game.animate(original);
    game.play_until_own(Step::Main1);
    game.set_mana(
        game.player,
        &[(ManaColor::U, 1), (ManaColor::R, 1), (ManaColor::C, 1)],
    );
    let saheeli = game.cast("Saheeli, Sublime Artificer");
    game.act(Action::ActivateAbility(coating, 0));
    game.act(Action::ChooseTarget(Target::Object(wasp)));
    game.settle();
    game.act(Action::ActivateAbility(saheeli, 0));
    game.act(Action::ChooseTarget(Target::Object(wasp)));
    game.act(Action::ChooseTarget(Target::Object(original)));
    game.settle();
    // Tezzeret's emblem.
    game.play_until(|_, decision| matches!(decision, Decision::ChooseTargets { .. }));
    assert_eq!(game.state.active_player, game.player);
    game.act(Action::ChooseTarget(Target::Object(wasp)));
    game.settle();
    let label = format!("{name}, {}", game.label());
    assert_eq!(game.state.objects.get(wasp).card_def, id(name), "{label}");
    assert!(game.is_creature(wasp), "{label}");
    assert!(game.is_creature(original), "{label}");
    [wasp, original]
}

/// The stinging Wasp is a copy of the Star here. Its sacrifice ends the
/// sting, so the Cub has its ability back in time to add {G}. That {G} needs
/// room like any other.
#[test]
fn issue1619_a_sacrifice_that_restores_a_cub_makes_room_for_its_green() {
    for mut game in games() {
        let [wasp, _] = wasp_copy_of(&mut game, "Chromatic Star");
        check_star(&mut game, wasp);
    }
}

/// Only the mana that has no room is missing from the menu. Every other
/// answer stays, in the same form and order as with room, even if it is the
/// only one left.
#[test]
fn issue1619_a_full_pool_leaves_the_other_mana_actions_as_they_were() {
    let (black, green, colorless) = (ManaColor::B, ManaColor::G, ManaColor::C);
    for (name, damping_sphere, full) in [
        ("Geothermal Crevice", false, 254),
        ("Geothermal Crevice", true, 255),
        ("Phyrexian Tower", false, 255),
        ("Lazotep Quarry", false, 255),
    ] {
        for mut game in games() {
            let land = game.put(name, Zone::Battlefield);
            game.set_mana(game.player, &[(green, 1), (colorless, 1)]);
            let cub = game.cast(CUB);
            assert!(game.is_creature(land));
            if damping_sphere {
                game.put_for(game.player.opponent(), "Damping Sphere", Zone::Battlefield);
            }
            let label = format!("{name}, Damping Sphere {damping_sphere}, {}", game.label());

            game.set_mana(game.player, &[(green, 100)]);
            let with_room = game.taps(land);
            game.set_mana(game.player, &[(green, full)]);
            let left = game.taps(land);
            // A land that is sacrificed adds the Cub's {G}. If the Cub itself
            // is sacrificed, there is none. The Crevice's own {R} adds it too,
            // and with a full green pool that has no room either (#1683).
            let expected: Vec<Action> = match name {
                "Geothermal Crevice" if damping_sphere => vec![],
                "Geothermal Crevice" => {
                    vec![Action::ActivateManaAbilityChoice(land, ManaColor::R)]
                }
                "Phyrexian Tower" => {
                    vec![Action::ActivateManaAbilityWithCostTarget(land, black, cub)]
                }
                _ => FIVE_COLORS
                    .into_iter()
                    .filter(|&color| color != green)
                    .map(|color| Action::ActivateManaAbilityWithCostTarget(land, color, cub))
                    .collect(),
            };
            assert_eq!(left, expected, "{label}");
            let same_rows: Vec<Action> = with_room
                .iter()
                .filter(|&row| expected.contains(row))
                .cloned()
                .collect();
            assert_eq!(same_rows, expected, "{label}: form and order");
            assert!(with_room.len() > expected.len(), "{label}");

            for row in with_room {
                if !expected.contains(&row) {
                    game.refuse(row);
                }
            }
            game.refuse(Action::ActivateManaAbility(land));

            let Some(first) = left.first() else {
                continue;
            };
            let mut copy = game.copy();
            copy.act(first.clone());
            let made = match name {
                "Geothermal Crevice" => (ManaColor::R, 1),
                "Phyrexian Tower" => (black, 2),
                _ => (ManaColor::W, 1),
            };
            assert_eq!(copy.mana(), pool(&[made, (green, 255)]), "{label}");
            assert!(copy.on_battlefield(land), "{label}");
            copy.next();
        }
    }
}

/// The player has a Cub and two creature Treasures and may act in their second
/// main phase.
fn two_creature_treasures(game: &mut Game) -> [ObjectId; 2] {
    game.put(CUB, Zone::Battlefield);
    let treasures = [0; 2].map(|_| game.put(TREASURE, Zone::Battlefield));
    game.animate(treasures[0]);
    // The emblem makes the other Treasure a creature in the next combat.
    game.play_until(|_, decision| matches!(decision, Decision::ChooseTargets { .. }));
    assert_eq!(game.state.active_player, game.player);
    game.act(Action::ChooseTarget(Target::Object(treasures[1])));
    game.settle();
    game.play_until_own(Step::Main2);
    assert!(treasures.iter().all(|&treasure| game.is_creature(treasure)));
    treasures
}

/// Two creature Treasures pay Karmic Guide's echo, {3}{W}{W}, with three
/// floating green mana. Each Treasure leaves the Cub's {G} if both surely fit
/// before the three are spent. If not, the echo is still paid, without them.
#[test]
fn issue1619_an_echo_payment_adds_green_only_if_it_surely_fits() {
    for mut game in games() {
        let treasures = two_creature_treasures(&mut game);
        game.set_mana(game.player, &[(ManaColor::W, 2), (ManaColor::C, 3)]);
        let guide = game.cast("Karmic Guide");
        game.play_until_own(Step::Upkeep);
        assert_eq!(game.state.stack.last().unwrap().source, guide);
        game.tap_moxen();
        for (floating, left) in [(100, 99), (253, 252), (254, 251), (255, 252)] {
            let mut copy = game.copy();
            copy.set_mana(copy.player, &[(ManaColor::G, floating)]);
            let label = format!("{floating} green, {}", copy.label());
            copy.play_until(|_, decision| matches!(decision, Decision::ChooseEffectOption { .. }));
            copy.act(Action::ChooseEffectOption(0));
            copy.settle();
            assert!(copy.on_battlefield(guide), "{label}: echo was paid");
            for treasure in treasures {
                assert!(!copy.on_battlefield(treasure), "{label}");
            }
            assert_eq!(copy.mana(), pool(&[(ManaColor::G, left)]), "{label}");
        }
    }
}

/// Casts Zoraline, who asks for {W}{B} and 2 life as she enters, and stops
/// with that ability on the stack. The Moxen are tapped.
fn await_zoraline(game: &mut Game) {
    let player = game.player;
    game.tap_moxen();
    let zoraline = game.put("Zoraline, Cosmos Caller", Zone::Hand);
    game.set_mana(
        player,
        &[(ManaColor::W, 1), (ManaColor::B, 1), (ManaColor::C, 2)],
    );
    game.act(Action::CastSpell(zoraline));
    game.play_until(|state, _| {
        state.players[player.index()]
            .battlefield
            .contains(&zoraline)
    });
}

/// The stinging Wasp and the Treasure it copied pay for Zoraline, both
/// creatures. The Wasp goes first. That brings the Cub back, which adds {G}
/// for each of the two if both surely fit. With 254 or 255 green the same
/// payment is made without them.
#[test]
fn issue1619_a_payment_that_restores_a_cub_adds_green_only_if_it_surely_fits() {
    for mut game in games() {
        let treasures = wasp_copy_of(&mut game, TREASURE);
        game.play_until_own(Step::Main2);
        await_zoraline(&mut game);
        let player = game.player;
        for (floating, left) in [(100, 102), (253, 255), (254, 254), (255, 255)] {
            let mut copy = game.copy();
            copy.set_mana(player, &[(ManaColor::G, floating)]);
            let label = format!("{floating} green, {}", copy.label());
            copy.play_until(|_, decision| matches!(decision, Decision::ChooseEffectOption { .. }));
            let life = copy.state.players[player.index()].life;
            copy.act(Action::ChooseEffectOption(1));
            // The payment is made on the way to the next decision. `next`
            // fails the test if the game stopped.
            copy.next();
            for treasure in treasures {
                assert!(!copy.on_battlefield(treasure), "{label}: it paid");
            }
            let paid = life - copy.state.players[player.index()].life;
            assert_eq!(paid, 2, "{label}");
            assert_eq!(copy.mana(), pool(&[(ManaColor::G, left)]), "{label}");
        }
    }
}

/// Memory Jar exiles the opponent's one card face down, an Island or a Cub.
/// The player who pays for Zoraline can't tell which. The offer, the payment,
/// the pool and the next decision are the same.
#[test]
fn issue1619_a_hidden_cub_changes_no_payment() {
    for mut game in games() {
        two_creature_treasures(&mut game);
        let player = game.player;
        let jar = game.put("Memory Jar", Zone::Battlefield);
        let [island, cub] = ["Island", CUB].map(|name| {
            let mut game = game.copy();
            game.state.players[player.opponent().index()].hand.clear();
            let hidden = game.put_for(player.opponent(), name, Zone::Hand);
            game.act(Action::ActivateAbility(jar, 0));
            game.settle();
            let live = game.state.objects.get(hidden);
            assert_eq!(live.zone, Zone::Exile);
            assert!(live.v4.face_down_v1.is_some());
            await_zoraline(&mut game);
            [250, 251, 252, 253, 254, 255].map(|floating| {
                let mut copy = game.copy();
                copy.set_mana(player, &[(ManaColor::G, floating)]);
                let offer = copy.play_until(|state, decision| {
                    matches!(decision, Decision::ChooseEffectOption { .. })
                        || matches!(decision, Decision::CastSpellOrPass { .. })
                            && state.stack.is_empty()
                            && state.engine.pending_triggers.is_empty()
                });
                let payable = matches!(
                    offer,
                    Decision::ChooseEffectOption { option_count, .. } if option_count > 1
                );
                if payable {
                    copy.act(Action::ChooseEffectOption(1));
                }
                let after = copy.next();
                (
                    payable,
                    copy.mana(),
                    format!("{offer:?}"),
                    format!("{after:?}"),
                )
            })
        });
        let label = game.label();
        assert_eq!(island, cub, "{label}");
        for (floating, result) in (250..=255).zip(&island) {
            let payable = floating <= 253;
            let left = if payable { floating + 2 } else { floating };
            assert_eq!(result.0, payable, "{floating} green, {label}");
            let left = pool(&[(ManaColor::G, left)]);
            assert_eq!(result.1, left, "{floating} green, {label}");
        }
    }
}

/// Taps the creature `source` for its paid ability with different floating
/// mana, beside one Cub. Its {1} makes room for its mana or for the Cub's {G},
/// not for both.
fn check_paid_tap(game: &mut Game, name: &str, source: ObjectId) {
    let (green, colorless) = (ManaColor::G, ManaColor::C);
    for (floating, color, left) in [
        (100, green, Some((102, 0))),
        (254, ManaColor::W, Some((255, 0))),
        (254, green, Some((255, 1))),
        (255, ManaColor::W, Some((255, 1))),
        (255, green, None),
    ] {
        game.set_mana(game.player, &[(green, floating), (colorless, 1)]);
        let label = format!("{name}, {floating} green, {color:?}, {}", game.label());
        let action = Action::ActivateManaAbilityChoice(source, color);
        assert_eq!(
            game.taps(source).contains(&action),
            left.is_some(),
            "{label}"
        );
        let Some((green_left, colorless_left)) = left else {
            game.refuse(action);
            continue;
        };
        let mut copy = game.copy();
        copy.act(action);
        let mut expected = pool(&[(green, green_left), (colorless, colorless_left)]);
        if color != green {
            expected[color.pool_index()] = 1;
        }
        assert_eq!(copy.mana(), expected, "{label}");
        assert!(copy.state.objects.get(source).tapped, "{label}");
        copy.next();
    }
}

/// A creature that is tapped for a paid ability stays, and the Cub adds {G}
/// for it too. Its {1} makes room in the same way (#1661).
#[test]
fn issue1661_a_paid_tap_makes_room_for_the_cubs_green() {
    for name in ["Prophetic Prism", "Giant's Boulder"] {
        for mut game in games() {
            game.put(CUB, Zone::Battlefield);
            let rock = game.put(name, Zone::Battlefield);
            game.animate(rock);
            check_paid_tap(&mut game, name, rock);
        }
    }
}

/// The same for a land that the Cub itself makes a creature (#1661).
#[test]
fn issue1661_a_paid_creature_land_makes_room_for_the_cubs_green() {
    for name in ["Heap Gate", "Planar Nexus"] {
        for mut game in games() {
            let land = game.put(name, Zone::Battlefield);
            game.set_mana(game.player, &[(ManaColor::G, 1), (ManaColor::C, 1)]);
            game.cast(CUB);
            assert!(game.is_creature(land));
            assert!(!game.state.objects.get(land).tapped);
            check_paid_tap(&mut game, name, land);
        }
    }
}

/// `game` in the profile that lets players order cards entering a graveyard
/// together. A creature Treasure with Spirit Link and Armadillo Cloak makes
/// {W} beside `other`, and its player is asked which Aura goes to the bottom.
/// Returns that question's position, `other` and the Auras.
fn order_two_auras(mut game: Game, other: &str) -> (Game, ObjectId, [ObjectId; 2]) {
    let ids = vec![id("Island"); 20];
    game.state = GameState::new_from_libraries_with_graveyard_order_v1(
        &ids,
        &ids,
        |id| CARD_DEFS[id as usize].object_name.into(),
        0x1619,
        game.player,
    );
    game.state.step = Step::Main1;
    let treasure = game.put(TREASURE, Zone::Battlefield);
    game.animate(treasure);
    game.play_until_own(Step::Main2);
    // The Treasure is the only creature that these can enchant.
    game.set_mana(game.player, &[(ManaColor::W, 1)]);
    let link = game.cast("Spirit Link");
    let cloak = [ManaColor::G, ManaColor::W, ManaColor::C];
    game.set_mana(game.player, &cloak.map(|color| (color, 1)));
    let cloak = game.cast("Armadillo Cloak");
    let other = game.put(other, Zone::Battlefield);
    let enchanted = &game.state.objects.get(treasure).attachments;
    assert_eq!(*enchanted, [link, cloak], "{}", game.label());
    assert_eq!(game.mana(), [0; 6], "{}", game.label());

    game.act(Action::ActivateManaAbilityChoice(treasure, ManaColor::W));
    let auras = [link, cloak];
    let asked = game.next();
    assert!(
        matches!(
            &asked,
            Decision::ChooseEffectTargets { player, legal_targets, .. }
                if *player == game.player && *legal_targets == auras.map(Target::Object)
        ),
        "{}: {asked:?}",
        game.label()
    );
    (game, other, auras)
}

/// SHA-256 of the real older saves, in the order of `games()`: live and
/// reloaded for the first player, then for the second. Engine rules 95 (commit
/// d60c9f82efdd) played a copy of `order_two_auras` with a Cub, saved each game
/// at the question, loaded it again and went on with either order. Live and
/// reloaded games wrote the same bytes there.
///
/// If a later version writes this scene differently, the model below isn't the
/// older save any more. Then the test needs the real files, not new hashes.
const OLDER_SAVES: [&str; 4] = [
    "feb94800505ecf15b6a43926018a742ba0f0c004f703e867c85bf228d8f84a32",
    "feb94800505ecf15b6a43926018a742ba0f0c004f703e867c85bf228d8f84a32",
    "bf2efdff33cf0970c56befa7d9c0e377ab5bb3077f00879f8c551287ac0e1cef",
    "bf2efdff33cf0970c56befa7d9c0e377ab5bb3077f00879f8c551287ac0e1cef",
];

/// A question about the order of cards in a graveyard keeps the game from
/// before the tap. Loading it plays that tap again and compares the two games
/// exactly. A game saved there before #1619 has no {G} from the Cub, so it
/// stops, whether the question is asked again or answered at once: nothing is
/// answered, added, moved, shown or recorded. Its public view is refused too.
/// The same question without a Cub goes on, and so does one saved now.
///
/// The older save is modeled here. `OLDER_SAVES` shows that it is, byte for
/// byte, the one that the older version wrote and went on with.
#[test]
fn issue1619_an_older_question_about_the_order_of_auras_stops_beside_a_cub() {
    let load = |save: &[u8]| -> GameState { serde_json::from_slice(save).unwrap() };
    for (game, real_save) in games().zip(OLDER_SAVES) {
        let label = game.label();
        let [cub, elves, birds] = [CUB, "Llanowar Elves", "Birds of Paradise"]
            .map(|other| order_two_auras(game.copy(), other));
        let other = cub.1;
        assert_eq!([elves.1, birds.1], [other; 2], "{label}");

        // Each of these is a real save and goes on with either order, answered
        // at once and after the question has been asked again.
        for ((asked, _, auras), green) in [(&cub, 1), (&elves, 0), (&birds, 0)] {
            let made = pool(&[(ManaColor::W, 1), (ManaColor::G, green)]);
            assert_eq!(asked.mana(), made, "{label}");
            let save = serde_json::to_vec(&asked.state).unwrap();
            for (bottom, asks_again) in [(0, false), (0, true), (1, false), (1, true)] {
                let mut later = asked.copy();
                later.state = load(&save);
                if asks_again {
                    later.next();
                }
                let answer = Action::ChooseEffectTarget(Target::Object(auras[bottom]));
                engine::step(&mut later.state, answer)
                    .unwrap_or_else(|error| panic!("{label}, {asks_again}: {error}"));
                later.settle();
                assert_eq!(later.mana(), made, "{label}");
                let graveyard = &later.state.players[later.player.index()].graveyard;
                let order = [auras[bottom], auras[1 - bottom]];
                assert!(graveyard.ends_with(&order), "{label}: {graveyard:?}");
            }
        }

        // Before #1619 a Cub added nothing here, like the Elves. So the older
        // save is the one with the Elves, with a Cub in their place both now
        // and before the tap. The Birds show that the exchange stops nothing.
        for ((with, ..), stops) in [(&cub, true), (&birds, false)] {
            let mut save = serde_json::to_value(&elves.0.state).unwrap();
            let from = serde_json::to_value(&with.state).unwrap();
            for world in ["", "/engine/graveyard_order_v1/pending/original"] {
                let object = format!("{world}/objects/items/{}", other.0);
                *save.pointer_mut(&object).unwrap() = from.pointer(&object).unwrap().clone();
            }
            // The bytes of that game. Every older game below is loaded from them.
            let save = serde_json::to_vec(&load(&serde_json::to_vec(&save).unwrap())).unwrap();
            if stops {
                let model = format!("{:x}", Sha256::digest(&save));
                assert_eq!(
                    model, real_save,
                    "{label}: the model isn't the save that rules 95 wrote. A hash in \
                     OLDER_SAVES may only come from a file written by that version \
                     (d60c9f82efdd), never from this test"
                );
            }
            let mut older = load(&save);
            let made = pool(&[(ManaColor::W, 1)]);
            assert_eq!(older.players[game.player.index()].mana_pool, made);
            // The whole game as it is saved, with the waiting operation, its
            // answers, the events so far and the order of each graveyard.
            let before = serde_json::to_value(&older).unwrap();
            let pending = "/engine/graveyard_order_v1/pending";
            assert!(before.pointer(&format!("{pending}/operation")).is_some());
            let answers = before.pointer(&format!("{pending}/answers")).unwrap();
            assert_eq!(answers.as_array().unwrap().len(), 0, "{label}");

            // Neither seat gets a public view of the game that stops. In the
            // other one only the player who is asked sees the choice.
            let check_views = |state: &GameState| {
                for viewer in [PlayerId::P0, PlayerId::P1] {
                    let seen = observe(state, viewer).map(|view| view.order_choice.is_some());
                    let expected = if stops {
                        Err("graveyard order checkpoint differs from its native replay".to_string())
                    } else {
                        Ok(viewer == game.player)
                    };
                    assert_eq!(seen, expected, "{label}, {viewer:?}");
                }
            };
            check_views(&older);

            // The question is asked again. The error that stops the game names
            // no card: object 0 stands for an unknown one.
            let decision = engine::advance_until_decision(&mut older);
            if stops {
                assert!(
                    matches!(
                        decision,
                        Decision::Halted {
                            mechanic: UnsupportedMechanic::InvalidEffectContinuation,
                            source: ObjectId(0),
                        }
                    ),
                    "{label}: {decision:?}"
                );
                assert!(older.engine.halted.take().is_some(), "{label}");
            } else {
                assert!(
                    matches!(decision, Decision::ChooseEffectTargets { .. }),
                    "{label}: {decision:?}"
                );
            }
            assert!(serde_json::to_value(&older).unwrap() == before, "{label}");
            // The save leaves out the notes of what players were shown.
            assert!(older.observation_journal.notes().is_empty(), "{label}");
            check_views(&older);

            // It is answered at once, in a copy that was only loaded.
            for bottom in 0..2 {
                let mut answered = with.copy();
                answered.state = load(&save);
                let answer = Action::ChooseEffectTarget(Target::Object(elves.2[bottom]));
                let result = engine::step(&mut answered.state, answer);
                if stops {
                    let refusal = "the world is not at the decision its driver issues: \
                                   advance the driver first";
                    assert_eq!(result, Err(refusal.to_string()), "{label}");
                    let state = &answered.state;
                    assert!(serde_json::to_value(state).unwrap() == before, "{label}");
                    assert!(state.observation_journal.notes().is_empty(), "{label}");
                    check_views(state);
                    continue;
                }
                result.unwrap_or_else(|error| panic!("{label}: {error}"));
                answered.settle();
                assert_eq!(answered.mana(), made, "{label}");
                let graveyard = &answered.state.players[game.player.index()].graveyard;
                let order = [elves.2[bottom], elves.2[1 - bottom]];
                assert!(graveyard.ends_with(&order), "{label}: {graveyard:?}");
            }
        }
    }
}

/// Karmic Guide's echo {3}{W}{W} is on the stack in the player's upkeep, next
/// to a Cub and two creature Treasures. The Moxen are tapped.
fn await_guides_echo(game: &mut Game) -> (ObjectId, [ObjectId; 2]) {
    let treasures = two_creature_treasures(game);
    game.set_mana(game.player, &[(ManaColor::W, 2), (ManaColor::C, 3)]);
    let guide = game.cast("Karmic Guide");
    game.play_until_own(Step::Upkeep);
    assert_eq!(game.state.stack.last().unwrap().source, guide);
    game.tap_moxen();
    (guide, treasures)
}

/// With 254 green a Treasure used by hand adds the last {G} that fits. Then
/// the other one isn't offered any more and can't help to pay for the echo.
/// The engine stores at most 255 mana of a color. The rules have no such
/// limit, so this is only what the engine does today (#1709).
#[test]
fn issue1709_one_treasure_used_by_hand_leaves_no_room_for_the_other() {
    let (white, green, colorless) = (ManaColor::W, ManaColor::G, ManaColor::C);
    for mut game in games() {
        let (guide, [used, other]) = await_guides_echo(&mut game);
        game.set_mana(game.player, &[(green, 254), (colorless, 5)]);
        let label = game.label();
        let color =
            |treasure| FIVE_COLORS.map(|color| Action::ActivateManaAbilityChoice(treasure, color));
        for treasure in [used, other] {
            // Its own {G} would leave no room for the Cub's.
            assert_eq!(game.taps(treasure), color(treasure)[..4], "{label}");
        }
        game.act(Action::ActivateManaAbilityChoice(used, white));
        let floating = pool(&[(white, 1), (green, 255), (colorless, 5)]);
        assert_eq!(game.mana(), floating, "{label}");
        assert_eq!(game.taps(other), Vec::new(), "{label}");
        for action in color(other) {
            game.refuse(action);
        }

        game.play_until(|_, decision| matches!(decision, Decision::ChooseEffectOption { .. }));
        game.act(Action::ChooseEffectOption(0));
        game.settle();
        assert!(!game.on_battlefield(guide), "{label}: a known limit");
        assert!(game.on_battlefield(other), "{label}");
        assert_eq!(game.mana(), floating, "{label}");
    }
}

/// The same echo paid by the resolving ability. With 253 green it is paid.
/// With more it is refused, and the Guide is sacrificed as if the player had
/// declined. Nothing else changes. That is a known limit of the engine (#1709).
/// By the rules both Treasures and the floating mana could pay.
#[test]
fn issue1709_a_guides_echo_is_refused_without_room_for_the_cubs_green() {
    let (green, colorless) = (ManaColor::G, ManaColor::C);
    for mut game in games() {
        let (guide, treasures) = await_guides_echo(&mut game);
        for floating in [253, 254, 255] {
            for pay in [true, false] {
                let mut copy = game.copy();
                copy.set_mana(copy.player, &[(green, floating), (colorless, 5)]);
                let label = format!("{floating} green, pay {pay}, {}", copy.label());
                copy.play_until(|_, decision| {
                    matches!(decision, Decision::ChooseEffectOption { .. })
                });
                copy.act(Action::ChooseEffectOption(u16::from(!pay)));
                copy.settle();
                let paid = pay && floating == 253;
                assert_eq!(copy.on_battlefield(guide), paid, "{label}");
                for treasure in treasures {
                    assert_eq!(copy.on_battlefield(treasure), !paid, "{label}");
                }
                let left = if paid {
                    pool(&[(green, 255), (colorless, 2)])
                } else {
                    pool(&[(green, floating), (colorless, 5)])
                };
                assert_eq!(copy.mana(), left, "{label}");
            }
        }
    }
}
