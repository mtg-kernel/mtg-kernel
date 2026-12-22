//! #1618: Lotus Petal's cost is "{T}, Sacrifice Lotus Petal", so a tapped
//! Petal makes no mana, and neither does a Petal that is a creature and
//! still summoning sick. Tinder Wall and the Eldrazi tokens have no {T} in
//! their costs and keep working while tapped.
//!
//! Every position is played for both seats, live and with a reload before
//! each decision.
#![cfg(feature = "eternal-fixtures")]

use mtg_kernel::card_def::{card_id_by_name, CardType, CARD_DEFS};
use mtg_kernel::engine::{self, Action, CastMode, Decision};
use mtg_kernel::ids::{ObjectId, PlayerId};
use mtg_kernel::mana::ManaColor;
use mtg_kernel::rl::{legal_action_candidates_v1, ActionSemanticV1};
use mtg_kernel::state::{GameObject, GameState, ObjectStateV4, Step, Target, Zone};
use mtg_kernel::surface_v2::SurfaceDecision;

const PETAL: &str = "Lotus Petal";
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
                0x1618,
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

impl Game {
    fn put(&mut self, name: &str, zone: Zone) -> ObjectId {
        let card_def = id(name);
        let object = self.state.objects.push(GameObject {
            card_def,
            name: CARD_DEFS[card_def as usize].object_name.into(),
            owner: self.player,
            controller: self.player,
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
        let seat = &mut self.state.players[self.player.index()];
        match zone {
            Zone::Hand => seat.hand.push(object),
            Zone::Battlefield => seat.battlefield.push(object),
            _ => panic!("helper zone"),
        }
        object
    }

    fn add_mana(&mut self, color: ManaColor, amount: u8) {
        self.state.players[self.player.index()].mana_pool[color.pool_index()] += amount;
    }

    fn mana(&self) -> [u8; 6] {
        self.state.players[self.player.index()].mana_pool
    }

    fn next(&mut self) -> Decision {
        if self.reload {
            let saved = serde_json::to_vec(&self.state).unwrap();
            self.state = serde_json::from_slice(&saved).unwrap();
        }
        let decision = engine::advance_until_decision(&mut self.state);
        assert!(
            !matches!(decision, Decision::Halted { .. }),
            "{:?}: {decision:?}",
            self.player
        );
        decision
    }

    fn act(&mut self, action: Action) {
        self.next();
        engine::step(&mut self.state, action.clone())
            .unwrap_or_else(|error| panic!("{action:?}: {error}"));
    }

    /// Passes until `stop` holds for a decision, which it returns. Nobody
    /// attacks or blocks on the way.
    fn pass_until(&mut self, stop: impl Fn(&GameState, &Decision) -> bool) -> Decision {
        for _ in 0..500 {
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
                other => panic!("unexpected choice: {other:?}"),
            };
            self.act(action);
        }
        panic!("the game never got there");
    }

    /// Resolves everything on the stack.
    fn settle(&mut self) {
        self.pass_until(|state, decision| {
            matches!(decision, Decision::CastSpellOrPass { .. })
                && state.stack.is_empty()
                && state.engine.pending_triggers.is_empty()
        });
    }

    fn cast(&mut self, name: &str) -> ObjectId {
        let card = self.put(name, Zone::Hand);
        self.act(Action::CastSpell(card));
        self.settle();
        assert!(self.controls(card), "{name}");
        card
    }

    fn controls(&self, object: ObjectId) -> bool {
        self.state.players[self.player.index()]
            .battlefield
            .contains(&object)
    }

    fn is_creature(&self, object: ObjectId) -> bool {
        engine::object_has_type(&self.state, object, CardType::Creature)
    }

    /// The mana the priority menu offers from `source`, in menu order.
    fn offered(&mut self, source: ObjectId) -> Vec<ManaColor> {
        let decision = self.next();
        let Decision::CastSpellOrPass {
            player,
            mana_abilities,
            ..
        } = &decision
        else {
            panic!("expected priority, got {decision:?}");
        };
        assert_eq!(*player, self.player);
        let listed = mana_abilities.contains(&source);
        let rows: Vec<ManaColor> =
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
                .collect();
        assert_eq!(listed, !rows.is_empty(), "the list and the rows agree");
        rows
    }

    /// The menu leaves the Petal out, and every answer that names it is
    /// refused and changes nothing.
    #[track_caller]
    fn check_unusable(&mut self, petal: ObjectId) {
        let label = format!("{:?}, reload {}", self.player, self.reload);
        let offered = self.offered(petal);
        assert!(offered.is_empty(), "{label}: {offered:?}");
        let before = self.state.diagnostic_state_hash();
        let answers = FIVE_COLORS
            .map(|color| Action::ActivateManaAbilityChoice(petal, color))
            .into_iter()
            .chain([Action::ActivateManaAbility(petal)]);
        for answer in answers {
            assert!(
                engine::step(&mut self.state, answer.clone()).is_err(),
                "{label}: {answer:?}"
            );
            assert_eq!(
                self.state.diagnostic_state_hash(),
                before,
                "{label}: {answer:?}"
            );
        }
    }

    /// The Petal is offered in five colors. In a copy of the game,
    /// sacrificing it for red adds one red mana.
    #[track_caller]
    fn check_usable(&mut self, petal: ObjectId) {
        let label = format!("{:?}, reload {}", self.player, self.reload);
        assert_eq!(self.offered(petal), FIVE_COLORS, "{label}");
        let mut copy = Game {
            state: self.state.clone(),
            ..*self
        };
        let mut mana = copy.mana();
        mana[ManaColor::R.pool_index()] += 1;
        copy.act(Action::ActivateManaAbilityChoice(petal, ManaColor::R));
        assert_eq!(copy.mana(), mana, "{label}");
        assert_eq!(
            copy.state.objects.get(petal).zone,
            Zone::Graveyard,
            "{label}"
        );
    }

    /// Plays on to `player`'s next first main phase.
    fn next_turn(&mut self) {
        let (player, turn) = (self.player, self.state.turn);
        self.pass_until(|state, decision| {
            state.turn > turn
                && state.active_player == player
                && state.step == Step::Main1
                && matches!(decision, Decision::CastSpellOrPass { player: asked, .. } if *asked == player)
        });
    }
}

/// Urza taps the Petal for {U}. That mana is spent as before, the tapped
/// Petal makes no second mana, and it works again after it untaps.
#[test]
fn issue1618_a_petal_tapped_for_urza_makes_no_second_mana() {
    for mut game in games() {
        let urza = game.put("Urza, Lord High Artificer", Zone::Battlefield);
        let petal = game.put(PETAL, Zone::Battlefield);
        game.check_usable(petal);
        let blue = ManaColor::U;
        game.act(Action::ActivateManaAbilityWithCostTarget(urza, blue, petal));
        assert!(game.state.objects.get(petal).tapped);
        let mut mana = [0; 6];
        mana[blue.pool_index()] = 1;
        assert_eq!(game.mana(), mana);
        game.check_unusable(petal);

        game.cast("Voltaic Key");
        assert_eq!(game.mana(), [0; 6], "Urza's mana paid for it");
        assert!(game.controls(petal));
        game.check_unusable(petal);

        game.next_turn();
        assert!(!game.state.objects.get(petal).tapped);
        game.check_usable(petal);
    }
}

/// Improvise taps the Petal and four Stars for Kappa Cannoneer. The payment
/// goes through as before, and the tapped Petal makes no mana after it.
#[test]
fn issue1618_a_petal_tapped_for_improvise_makes_no_mana() {
    for mut game in games() {
        let petal = game.put(PETAL, Zone::Battlefield);
        let mut artifacts = vec![Target::Object(petal)];
        for _ in 0..4 {
            let star = game.put("Chromatic Star", Zone::Battlefield);
            artifacts.push(Target::Object(star));
        }
        let kappa = game.put("Kappa Cannoneer", Zone::Hand);
        game.add_mana(ManaColor::U, 1);
        game.check_usable(petal);
        game.act(Action::CastSpell(kappa));
        let mut improvised = Vec::new();
        loop {
            match game.next() {
                Decision::ChooseCastMode { options, .. } => {
                    assert!(options.contains(&CastMode::Alternative));
                    game.act(Action::ChooseCastMode(CastMode::Alternative));
                }
                Decision::ChooseEffectTargets { legal_targets, .. } => {
                    match legal_targets.first() {
                        Some(&target) => {
                            improvised.push(target);
                            game.act(Action::ChooseEffectTarget(target));
                        }
                        None => game.act(Action::FinishEffectSelection),
                    }
                }
                Decision::CastSpellOrPass { .. } => break,
                other => panic!("unexpected choice: {other:?}"),
            }
        }
        assert_eq!(improvised.len(), artifacts.len());
        for artifact in artifacts {
            assert!(improvised.contains(&artifact), "{artifact:?}");
        }
        assert!(game.state.objects.get(petal).tapped);
        assert_eq!(game.mana(), [0; 6]);
        game.check_unusable(petal);

        game.settle();
        assert!(game.controls(kappa));
        game.check_unusable(petal);
    }
}

/// Tezzeret's emblem makes a Petal a creature. If the Petal came in this
/// turn it makes no mana until its controller's next turn. A Petal from an
/// earlier turn works at once.
#[test]
fn issue1618_a_petal_that_became_a_creature_waits_out_summoning_sickness() {
    for new in [true, false] {
        for mut game in games() {
            let older = (!new).then(|| game.put(PETAL, Zone::Battlefield));
            game.add_mana(ManaColor::C, 3);
            let tezzeret = game.cast("Tezzeret, Cruel Captain");
            for mox in ["Mox Pearl", "Mox Jet", "Mox Ruby"] {
                game.cast(mox);
            }
            game.act(Action::ActivateAbility(tezzeret, 2));
            game.settle();
            let petal = older.unwrap_or_else(|| game.cast(PETAL));
            // It isn't a creature yet, so a Petal cast this turn works.
            assert_eq!(game.state.objects.get(petal).summoning_sick, new);
            game.check_usable(petal);

            game.pass_until(|_, decision| matches!(decision, Decision::ChooseTargets { .. }));
            assert_eq!(game.state.step, Step::BeginCombat);
            game.act(Action::ChooseTarget(Target::Object(petal)));
            game.settle();
            assert!(game.is_creature(petal));
            assert!(!game.state.objects.get(petal).tapped);
            if new {
                game.check_unusable(petal);
            } else {
                game.check_usable(petal);
            }

            game.next_turn();
            assert!(game.is_creature(petal));
            game.check_usable(petal);
        }
    }
}

/// These costs have no {T}: tapped and summoning sick, each still makes its
/// mana.
#[test]
fn issue1618_tapped_tinder_wall_and_eldrazi_tokens_still_make_mana() {
    for (name, color, amount) in [
        ("Tinder Wall", ManaColor::R, 2),
        ("Eldrazi Spawn Token", ManaColor::C, 1),
        ("Eldrazi Scion Token", ManaColor::C, 1),
    ] {
        for mut game in games() {
            let source = game.put(name, Zone::Battlefield);
            let object = game.state.objects.get_mut(source);
            object.tapped = true;
            object.summoning_sick = true;
            assert_eq!(game.offered(source), [color], "{name}");
            game.act(Action::ActivateManaAbility(source));
            let mut mana = [0; 6];
            mana[color.pool_index()] = amount;
            assert_eq!(game.mana(), mana, "{name}");
            assert!(!game.controls(source), "{name}");
        }
    }
}
