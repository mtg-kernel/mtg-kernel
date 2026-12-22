//! #1619: Badgermole Cub reads "Whenever you tap a creature for mana, add an
//! additional {G}." A creature that is tapped and sacrificed for its own mana
//! was still tapped for mana, so each Cub that is left adds {G}.
//!
//! Every position is played for both seats, live and with a reload before
//! each decision.
#![cfg(feature = "eternal-fixtures")]

use mtg_kernel::card_def::{card_id_by_name, CardType, CARD_DEFS};
use mtg_kernel::engine::{self, Action, Decision, ReplacedManaAbilityV1};
use mtg_kernel::ids::{ObjectId, PlayerId};
use mtg_kernel::mana::ManaColor;
use mtg_kernel::rl::{legal_action_candidates_v1, ActionSemanticV1};
use mtg_kernel::state::{GameObject, GameState, ObjectStateV4, Step, Target, Zone};
use mtg_kernel::surface_v2::SurfaceDecision;

const CUB: &str = "Badgermole Cub";
const TREASURE: &str = "Treasure Token";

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

    /// The colors the priority menu offers from `source`.
    fn offered(&mut self, source: ObjectId) -> Vec<ManaColor> {
        let decision = self.next();
        legal_action_candidates_v1(&SurfaceDecision::Decision(decision), &self.state)
            .unwrap()
            .into_iter()
            .filter_map(|row| match row.record.semantic {
                ActionSemanticV1::ActivateManaAbility {
                    source: card,
                    mana_choice,
                    ..
                } if card.arena_id == source.0 => mana_choice,
                _ => None,
            })
            .collect()
    }
}

/// A Treasure, a Black Lotus and a Chromatic Star that are creatures. Only
/// the player's own Cubs add mana, one {G} each.
#[test]
fn issue1619_a_creature_sacrificed_for_mana_adds_green_for_each_cub() {
    // The Star's ability costs {1} as well.
    for (name, cost, amount) in [
        (TREASURE, 0, 1),
        ("Black Lotus", 0, 3),
        ("Chromatic Star", 1, 1),
    ] {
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

/// The same three aren't creatures here, so a Cub adds nothing.
#[test]
fn issue1619_a_noncreature_sacrificed_for_mana_adds_no_green() {
    for (name, cost, amount) in [
        (TREASURE, 0, 1),
        ("Black Lotus", 0, 3),
        ("Chromatic Star", 1, 1),
    ] {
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

/// A payment for Mana Leak sacrifices a creature Treasure by itself. The
/// Cub's {G} isn't part of the payment and stays in the pool.
#[test]
fn issue1619_a_creature_treasure_that_pays_for_mana_leak_leaves_the_cubs_green() {
    for mut game in games() {
        let (player, opponent) = (game.player, game.player.opponent());
        game.put(CUB, Zone::Battlefield);
        let treasure = game.put(TREASURE, Zone::Battlefield);
        let bolt = game.put("Lightning Bolt", Zone::Hand);
        let leak = game.put_for(opponent, "Mana Leak", Zone::Hand);
        game.animate(treasure);

        game.set_mana(player, &[(ManaColor::R, 1), (ManaColor::C, 2)]);
        game.act(Action::CastSpell(bolt));
        game.act(Action::ChooseTarget(Target::Player(opponent)));
        game.act(Action::Pass);
        game.set_mana(opponent, &[(ManaColor::U, 1), (ManaColor::C, 1)]);
        game.act(Action::CastSpell(leak));
        game.act(Action::ChooseTarget(Target::Object(bolt)));
        assert!(game.on_battlefield(treasure));
        assert_eq!(game.mana(), pool(&[(ManaColor::C, 2)]));

        game.settle();
        let label = game.label();
        assert!(!game.on_battlefield(treasure), "{label}: it paid");
        assert_eq!(game.state.players[opponent.index()].life, 17, "{label}");
        assert_eq!(game.mana(), pool(&[(ManaColor::G, 1)]), "{label}");
    }
}

/// A pool holds 255 of each color, and mana that doesn't fit stops the game.
/// Every color the menu offers from a creature Treasure must be playable,
/// however full the green pool is.
#[test]
fn issue1619_a_nearly_full_green_pool_never_stops_the_game() {
    for green in [253, 254, 255] {
        for mut game in games() {
            game.put(CUB, Zone::Battlefield);
            let treasure = game.put(TREASURE, Zone::Battlefield);
            game.animate(treasure);
            game.set_mana(game.player, &[(ManaColor::G, green)]);
            let offered = game.offered(treasure);
            // White and the Cub's green both fit.
            assert!(offered.contains(&ManaColor::W) || green == 255);
            for color in offered {
                let mut copy = game.copy();
                copy.act(Action::ActivateManaAbilityChoice(treasure, color));
                // `next` fails the test if the game stopped.
                copy.next();
                assert!(!copy.on_battlefield(treasure), "{green}, {color:?}");
            }
        }
    }
}
