//! #1618: Lotus Petal's cost is "{T}, Sacrifice Lotus Petal", so a tapped
//! Petal makes no mana, and neither does a Petal that is a creature and
//! still summoning sick. Tinder Wall and the Eldrazi Spawn token have no {T}
//! in their costs and keep working while tapped.
//!
//! Every position is played for both seats, live and with a reload before
//! each decision.
#![cfg(feature = "eternal-fixtures")]

use mtg_kernel::card_def::{card_id_by_name, CardType, CARD_DEFS};
use mtg_kernel::engine::{self, Action, CastMode, Decision};
use mtg_kernel::ids::{ObjectId, PlayerId};
use mtg_kernel::mana::ManaColor;
use mtg_kernel::priority_action_windows_v1::SeatPriorityWindowsV1;
use mtg_kernel::rl::{legal_action_candidates_v1, ActionSemanticV1};
use mtg_kernel::state::{GameObject, GameState, ObjectStateV4, Step, Target, Zone};
use mtg_kernel::surface::HarnessSurfaceV1;
use mtg_kernel::surface_v2::{
    HarnessSurfaceV2, PriorityModeV1, SuppressionAuditMode, SuppressionReason, SurfaceAction,
    SurfaceDecision,
};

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
        self.put_for(self.player, name, zone)
    }

    fn put_for(&mut self, player: PlayerId, name: &str, zone: Zone) -> ObjectId {
        let card_def = id(name);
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
            v4: ObjectStateV4::from_card_def(card_def),
            spell_copy_origin: None,
            plotted_turn: None,
            zone_change_count: 0,
        });
        let seat = &mut self.state.players[player.index()];
        match zone {
            Zone::Hand => seat.hand.push(object),
            Zone::Battlefield => seat.battlefield.push(object),
            Zone::Graveyard => seat.graveyard.push(object),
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
/// turn it makes no mana until its controller's next turn, unless it has
/// haste. A Petal from an earlier turn works at once.
#[test]
fn issue1618_a_petal_that_became_a_creature_waits_out_summoning_sickness() {
    for (new, haste) in [(true, false), (true, true), (false, false)] {
        for mut game in games() {
            if haste {
                // Anger gives its owner's creatures haste from the graveyard.
                game.put("Anger", Zone::Graveyard);
                game.put("Mountain", Zone::Battlefield);
            }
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
            assert_eq!(game.state.objects.get(petal).summoning_sick, new);
            if new && !haste {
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

/// The menu showed an untapped Petal. Urza then taps it, and an answer taken
/// from that older menu is refused and changes nothing.
#[test]
fn issue1618_an_answer_from_before_the_petal_was_tapped_is_refused() {
    for mut game in games() {
        let urza = game.put("Urza, Lord High Artificer", Zone::Battlefield);
        let petal = game.put(PETAL, Zone::Battlefield);
        let decision = game.next();
        let answers: Vec<Action> =
            legal_action_candidates_v1(&SurfaceDecision::Decision(decision), &game.state)
                .unwrap()
                .into_iter()
                .filter(|row| {
                    matches!(
                        &row.record.semantic,
                        ActionSemanticV1::ActivateManaAbility { source, .. }
                            if source.arena_id == petal.0
                    )
                })
                .map(|row| match row.surface_action {
                    SurfaceAction::Action(action) => action,
                    other => panic!("unexpected answer: {other:?}"),
                })
                .collect();
        assert_eq!(
            answers,
            FIVE_COLORS.map(|color| Action::ActivateManaAbilityChoice(petal, color))
        );
        let blue = ManaColor::U;
        game.act(Action::ActivateManaAbilityWithCostTarget(urza, blue, petal));
        game.next();
        let before = game.state.diagnostic_state_hash();
        for answer in answers {
            let label = format!("{:?}, reload {}: {answer:?}", game.player, game.reload);
            assert!(engine::step(&mut game.state, answer).is_err(), "{label}");
            assert_eq!(game.state.diagnostic_state_hash(), before, "{label}");
        }
    }
}

/// Phyrexian Metamorph enters as a copy of the opponent's Petal and follows
/// the Petal's cost.
#[test]
fn issue1618_a_copy_of_a_petal_makes_mana_only_while_untapped() {
    for mut game in games() {
        let urza = game.put("Urza, Lord High Artificer", Zone::Battlefield);
        let theirs = game.put_for(game.player.opponent(), PETAL, Zone::Battlefield);
        let metamorph = game.put("Phyrexian Metamorph", Zone::Hand);
        game.add_mana(ManaColor::U, 1);
        game.add_mana(ManaColor::C, 3);
        game.act(Action::CastSpell(metamorph));
        game.pass_until(|_, decision| matches!(decision, Decision::ChooseEffectTargets { .. }));
        game.act(Action::ChooseEffectTarget(Target::Object(theirs)));
        game.settle();
        assert!(game.controls(metamorph));
        assert_eq!(game.state.objects.get(metamorph).card_def, id(PETAL));
        game.check_usable(metamorph);

        let blue = ManaColor::U;
        game.act(Action::ActivateManaAbilityWithCostTarget(
            urza, blue, metamorph,
        ));
        game.check_unusable(metamorph);
    }
}

/// Saheeli makes a tapped Petal a copy of Tinder Wall. While it is one, it has
/// the Wall's cost, which has no {T}. After the turn it is a Petal again.
#[test]
fn issue1618_a_petal_that_became_a_tinder_wall_has_the_walls_cost() {
    for mut game in games() {
        let urza = game.put("Urza, Lord High Artificer", Zone::Battlefield);
        let wall = game.put("Tinder Wall", Zone::Battlefield);
        let petal = game.put(PETAL, Zone::Battlefield);
        game.add_mana(ManaColor::U, 1);
        game.add_mana(ManaColor::R, 1);
        game.add_mana(ManaColor::C, 1);
        let saheeli = game.cast("Saheeli, Sublime Artificer");
        let blue = ManaColor::U;
        game.act(Action::ActivateManaAbilityWithCostTarget(urza, blue, petal));
        game.check_unusable(petal);

        game.act(Action::ActivateAbility(saheeli, 0));
        game.act(Action::ChooseTarget(Target::Object(petal)));
        game.act(Action::ChooseTarget(Target::Object(wall)));
        game.settle();
        assert_eq!(game.state.objects.get(petal).card_def, id("Tinder Wall"));
        assert!(game.state.objects.get(petal).tapped);
        assert_eq!(game.offered(petal), [ManaColor::R]);
        let mut copy = Game {
            state: game.state.clone(),
            ..game
        };
        let mut mana = copy.mana();
        mana[ManaColor::R.pool_index()] += 2;
        copy.act(Action::ActivateManaAbility(petal));
        assert_eq!(copy.mana(), mana);
        assert!(!copy.controls(petal));

        game.next_turn();
        assert_eq!(game.state.objects.get(petal).card_def, id(PETAL));
        game.check_usable(petal);
    }
}

/// These costs have no {T}: untapped or tapped, and summoning sick, each still
/// makes its mana.
#[test]
fn issue1618_tinder_wall_and_eldrazi_spawn_make_mana_untapped_and_tapped() {
    for (name, color, amount) in [
        ("Tinder Wall", ManaColor::R, 2),
        ("Eldrazi Spawn Token", ManaColor::C, 1),
    ] {
        for tapped in [false, true] {
            for mut game in games() {
                let source = game.put(name, Zone::Battlefield);
                let object = game.state.objects.get_mut(source);
                object.tapped = tapped;
                object.summoning_sick = true;
                assert_eq!(game.offered(source), [color], "{name}, tapped {tapped}");
                game.act(Action::ActivateManaAbility(source));
                let mut mana = [0; 6];
                mana[color.pool_index()] = amount;
                assert_eq!(game.mana(), mana, "{name}, tapped {tapped}");
                assert!(!game.controls(source), "{name}, tapped {tapped}");
            }
        }
    }
}

/// The rules for a player's priority windows that these tests compare.
const RULES: [SeatPriorityWindowsV1; 4] = [
    SeatPriorityWindowsV1::HarnessV2,
    SeatPriorityWindowsV1::ActionWindowsEndStepV1,
    SeatPriorityWindowsV1::ActionWindowsV1,
    SeatPriorityWindowsV1::EngineWindowsV1,
];

/// A surface on which both seats play by `rule`.
fn surface(rule: SeatPriorityWindowsV1) -> HarnessSurfaceV2 {
    if rule == SeatPriorityWindowsV1::EngineWindowsV1 {
        return HarnessSurfaceV2::new_with_priority_mode_v1(
            PriorityModeV1::EngineWindowsV1,
            SuppressionAuditMode::Full,
        );
    }
    let mut surface = HarnessSurfaceV2::new();
    surface.set_action_window_seats_v1([rule; 2]).unwrap();
    surface
}

/// A game played through a surface. A reloaded game gets a new surface too.
struct Table {
    game: Game,
    rule: SeatPriorityWindowsV1,
    surface: HarnessSurfaceV2,
}

impl Table {
    fn new(game: &Game, rule: SeatPriorityWindowsV1) -> Table {
        Table {
            game: Game {
                state: game.state.clone(),
                ..*game
            },
            rule,
            surface: surface(rule),
        }
    }

    fn next(&mut self) -> Decision {
        if self.game.reload {
            let saved = serde_json::to_vec(&self.game.state).unwrap();
            self.game.state = serde_json::from_slice(&saved).unwrap();
            self.surface = surface(self.rule);
        }
        match self.surface.next_decision(&mut self.game.state) {
            SurfaceDecision::Decision(Decision::Halted { mechanic, .. }) => {
                panic!("{:?}: {mechanic:?}", self.rule)
            }
            SurfaceDecision::Decision(decision) => decision,
            other => panic!("{:?}: {other:?}", self.rule),
        }
    }

    fn act(&mut self, action: SurfaceAction) {
        self.surface
            .apply(&mut self.game.state, action.clone())
            .unwrap_or_else(|error| panic!("{:?}, {action:?}: {error}", self.rule));
    }

    /// Passes and attacks with nothing until `stop` holds for a decision,
    /// which it returns.
    fn pass_until(&mut self, stop: impl Fn(&GameState, &Decision) -> bool) -> Decision {
        for _ in 0..500 {
            let decision = self.next();
            if stop(&self.game.state, &decision) {
                return decision;
            }
            let action = match decision {
                Decision::CastSpellOrPass { .. } => Action::Pass,
                Decision::DeclareAttackers { .. } => Action::DeclareAttackers(Vec::new()),
                other => panic!("{:?}: unexpected choice: {other:?}", self.rule),
            };
            self.act(SurfaceAction::Action(action));
        }
        panic!("{:?}: the game never got there", self.rule);
    }
}

/// `player` has {U} floating and three untapped Forests, with Spinewoods
/// Paladin ({4}{G}, plot {3}{G}) in hand. The {U} comes from a Petal that Urza
/// tapped, or it is there without any Petal. The rest is the same.
fn before_the_plot(mut game: Game, petal: bool) -> (Game, [ObjectId; 3], ObjectId) {
    let urza = game.put("Urza, Lord High Artificer", Zone::Battlefield);
    let forests = [(); 3].map(|()| game.put("Forest", Zone::Battlefield));
    let paladin = game.put("Spinewoods Paladin", Zone::Hand);
    let blue = ManaColor::U;
    if petal {
        let petal = game.put(PETAL, Zone::Battlefield);
        game.act(Action::ActivateManaAbilityWithCostTarget(urza, blue, petal));
        game.check_unusable(petal);
    } else {
        game.add_mana(blue, 1);
    }
    (game, forests, paladin)
}

/// Plotting `paladin` is all that `player` can do besides passing.
#[track_caller]
fn check_only_the_plot(decision: &Decision, player: PlayerId, paladin: ObjectId) {
    assert_eq!(
        *decision,
        Decision::CastSpellOrPass {
            player,
            castable_spells: Vec::new(),
            mana_abilities: Vec::new(),
            land_drops: Vec::new(),
            activatable_abilities: Vec::new(),
            plot_actions: vec![paladin],
        }
    );
}

/// Once the last Forest is tapped by hand, a plot is all that is left to do.
/// The engine offers it with the tapped Petal and without any Petal. Two rules
/// for priority windows pass over it here, in both positions alike (#1708).
/// The other two ask.
#[test]
fn issue1618_a_window_with_only_a_plot_is_the_same_without_a_petal() {
    for rule in RULES {
        let asks = matches!(
            rule,
            SeatPriorityWindowsV1::ActionWindowsV1 | SeatPriorityWindowsV1::EngineWindowsV1
        );
        let play = |petal: bool| {
            let mut results = Vec::new();
            for start in games() {
                let label = format!(
                    "{rule:?}, {:?}, reload {}, petal {petal}",
                    start.player, start.reload
                );
                let (game, forests, paladin) = before_the_plot(start, petal);
                let player = game.player;
                let mut table = Table::new(&game, rule);
                for forest in forests {
                    let decision = table.next();
                    let Decision::CastSpellOrPass {
                        player: asked,
                        mana_abilities,
                        plot_actions,
                        ..
                    } = &decision
                    else {
                        panic!("{label}: {decision:?}");
                    };
                    assert_eq!(*asked, player, "{label}");
                    assert!(mana_abilities.contains(&forest), "{label}");
                    assert_eq!(*plot_actions, [paladin], "{label}");
                    table.act(SurfaceAction::Action(Action::ActivateManaAbility(forest)));
                }
                let mut mana = [0; 6];
                mana[ManaColor::U.pool_index()] = 1;
                mana[ManaColor::G.pool_index()] = 3;
                assert_eq!(table.game.mana(), mana, "{label}");

                // What the engine itself offers.
                let mut raw = Game {
                    state: table.game.state.clone(),
                    ..table.game
                };
                check_only_the_plot(&raw.next(), player, paladin);

                let decision = table.next();
                if asks {
                    check_only_the_plot(&decision, player, paladin);
                    assert_eq!(table.game.mana(), mana, "{label}");
                } else {
                    let passed = &table.surface.suppressions()[0];
                    assert_eq!(passed.reason, SuppressionReason::NoRealOption, "{label}");
                    assert_ne!(table.game.state.step, Step::Main1, "{label}");
                    assert_eq!(table.game.mana(), [0; 6], "{label}");
                }
                let card = table.game.state.objects.get(paladin);
                assert_eq!(card.zone, Zone::Hand, "{label}");
                results.push((decision, table.game.state.step));
            }
            results
        };
        assert_eq!(play(true), play(false), "{rule:?}");
    }
}

/// The plot can really be taken in that window, in the engine and from the
/// menu of the two rules that ask. It costs the four mana, and on the player's
/// next turn the Paladin is cast for nothing. `HarnessSurfaceV1`, the older
/// surface, which is no rule for a seat, passes over the plot with the tapped
/// Petal and without any Petal.
#[test]
fn issue1618_the_only_plot_beside_a_tapped_petal_can_be_taken() {
    for petal in [true, false] {
        for start in games() {
            let (mut game, forests, paladin) = before_the_plot(start, petal);
            let player = game.player;
            for forest in forests {
                game.act(Action::ActivateManaAbility(forest));
            }
            let turn = game.state.turn;
            let check_plotted = |game: &Game| {
                let card = game.state.objects.get(paladin);
                assert_eq!(card.zone, Zone::Exile);
                assert!(card.plotted_turn.is_some());
                assert_eq!(game.mana(), [0; 6]);
                assert!(game.state.players[player.index()].hand.is_empty());
            };

            let mut raw = Game {
                state: game.state.clone(),
                ..game
            };
            raw.act(Action::PlotSpell(paladin));
            check_plotted(&raw);
            raw.next();

            let mut state = game.state.clone();
            if game.reload {
                let saved = serde_json::to_vec(&state).unwrap();
                state = serde_json::from_slice(&saved).unwrap();
            }
            let mut older = HarnessSurfaceV1::new();
            older.next_decision(&mut state);
            let reason = older.suppressions()[0].reason;
            assert_eq!(reason, SuppressionReason::NoRealOption);
            assert_ne!(state.step, Step::Main1);
            assert_eq!(state.objects.get(paladin).zone, Zone::Hand);
            assert_eq!(state.players[player.index()].mana_pool, [0; 6]);

            for rule in [
                SeatPriorityWindowsV1::ActionWindowsV1,
                SeatPriorityWindowsV1::EngineWindowsV1,
            ] {
                let mut table = Table::new(&game, rule);
                let decision = table.next();
                check_only_the_plot(&decision, player, paladin);
                let menu = SurfaceDecision::Decision(decision);
                let plots: Vec<SurfaceAction> =
                    legal_action_candidates_v1(&menu, &table.game.state)
                        .unwrap()
                        .into_iter()
                        .filter(|row| {
                            matches!(row.record.semantic, ActionSemanticV1::PlotSpell { .. })
                        })
                        .map(|row| row.surface_action)
                        .collect();
                let plot = SurfaceAction::Action(Action::PlotSpell(paladin));
                assert_eq!(plots, std::slice::from_ref(&plot), "{rule:?}");
                table.act(plot);
                check_plotted(&table.game);

                table.pass_until(|state, decision| {
                    let Decision::CastSpellOrPass {
                        player: asked,
                        castable_spells,
                        ..
                    } = decision
                    else {
                        return false;
                    };
                    *asked == player && state.turn > turn && castable_spells.contains(&paladin)
                });
                let state = &table.game.state;
                assert_eq!((state.active_player, state.step), (player, Step::Main1));
                let life = state.players[player.index()].life;
                table.act(SurfaceAction::Action(Action::CastSpell(paladin)));
                table.pass_until(|state, _| {
                    state.stack.is_empty() && state.engine.pending_triggers.is_empty()
                });
                assert!(table.game.controls(paladin));
                let state = &table.game.state;
                assert_eq!(state.players[player.index()].life, life + 3);
                for forest in forests {
                    assert!(!state.objects.get(forest).tapped, "it cost no mana");
                }
            }
        }
    }
}

/// The opponent's end step, with an empty stack. `player` has Urza, an
/// untapped Winter Orb, two tapped Islands and Lightning Bolt in hand, and
/// either an untapped Petal or {U} floating without any Petal. The rest is the
/// same.
fn before_the_orb(mut game: Game, petal: bool) -> (Game, [ObjectId; 4], Option<ObjectId>) {
    let opponent = game.player.opponent();
    game.state.active_player = opponent;
    game.state.priority_player = opponent;
    game.state.step = Step::End;
    let urza = game.put("Urza, Lord High Artificer", Zone::Battlefield);
    let orb = game.put("Winter Orb", Zone::Battlefield);
    let islands = [(); 2].map(|()| {
        let island = game.put("Island", Zone::Battlefield);
        game.state.objects.get_mut(island).tapped = true;
        island
    });
    game.put("Lightning Bolt", Zone::Hand);
    let petal = if petal {
        Some(game.put(PETAL, Zone::Battlefield))
    } else {
        game.add_mana(ManaColor::U, 1);
        None
    };
    (game, [urza, orb, islands[0], islands[1]], petal)
}

/// After Urza taps the Petal in the opponent's end step, tapping Winter Orb
/// for a second {U} is all that is left to do, and that pays for nothing. But
/// a tapped Orb lets all lands untap in the player's untap step. The engine
/// and `EngineWindowsV1` offer that tap, and it can be taken. The two
/// `ActionWindows` rules pass over it, so that only one land untaps. All of
/// this is the same without any Petal.
#[test]
fn issue1618_a_window_with_only_a_winter_orb_tap_is_the_same_without_a_petal() {
    for rule in [
        SeatPriorityWindowsV1::ActionWindowsEndStepV1,
        SeatPriorityWindowsV1::ActionWindowsV1,
        SeatPriorityWindowsV1::EngineWindowsV1,
    ] {
        let play = |petal: bool| {
            let mut results = Vec::new();
            for start in games() {
                let label = format!(
                    "{rule:?}, {:?}, reload {}, petal {petal}",
                    start.player, start.reload
                );
                let (game, [urza, orb, first, second], petal) = before_the_orb(start, petal);
                let player = game.player;
                let blue = ManaColor::U;
                let tap_orb = Action::ActivateManaAbilityWithCostTarget(urza, blue, orb);
                let blue_mana = |amount: u8| {
                    let mut mana = [0; 6];
                    mana[blue.pool_index()] = amount;
                    mana
                };
                let asks_player = |_: &GameState, decision: &Decision| {
                    matches!(
                        decision,
                        Decision::CastSpellOrPass { player: asked, .. } if *asked == player
                    )
                };
                let after_untap = |state: &GameState, _: &Decision| {
                    state.active_player == player && state.step != Step::Untap
                };
                let untapped = |state: &GameState| {
                    [orb, first, second].map(|object| !state.objects.get(object).tapped)
                };
                // Tapping the Orb is all that `player` can do besides passing.
                let check_only_the_orb = |state: &GameState, decision: &Decision| {
                    assert_eq!(state.step, Step::End, "{label}");
                    assert_eq!(
                        *decision,
                        Decision::CastSpellOrPass {
                            player,
                            castable_spells: Vec::new(),
                            mana_abilities: vec![urza],
                            land_drops: Vec::new(),
                            activatable_abilities: Vec::new(),
                            plot_actions: Vec::new(),
                        },
                        "{label}"
                    );
                    let menu = SurfaceDecision::Decision(decision.clone());
                    let taps: Vec<SurfaceAction> = legal_action_candidates_v1(&menu, state)
                        .unwrap()
                        .into_iter()
                        .map(|row| row.surface_action)
                        .filter(|action| *action != SurfaceAction::Action(Action::Pass))
                        .collect();
                    assert_eq!(taps, [SurfaceAction::Action(tap_orb.clone())], "{label}");
                };

                let mut table = Table::new(&game, rule);
                if let Some(petal) = petal {
                    // Every rule asks while the Petal can still pay for the Bolt.
                    table.pass_until(asks_player);
                    assert_eq!(table.game.state.step, Step::End, "{label}");
                    let tap_petal = Action::ActivateManaAbilityWithCostTarget(urza, blue, petal);
                    table.act(SurfaceAction::Action(tap_petal));
                    assert!(table.game.state.objects.get(petal).tapped, "{label}");
                }
                assert_eq!(table.game.mana(), blue_mana(1), "{label}");

                // The engine itself. With the Orb tapped, everything untaps, and
                // nobody has to choose a land.
                let mut raw = Game {
                    state: table.game.state.clone(),
                    ..table.game
                };
                let decision = raw.pass_until(asks_player);
                check_only_the_orb(&raw.state, &decision);
                raw.act(tap_orb.clone());
                assert_eq!(raw.mana(), blue_mana(2), "{label}");
                raw.pass_until(after_untap);
                assert_eq!(untapped(&raw.state), [true; 3], "{label}");

                let decision = if rule == SeatPriorityWindowsV1::EngineWindowsV1 {
                    let decision = table.pass_until(asks_player);
                    check_only_the_orb(&table.game.state, &decision);
                    table.act(SurfaceAction::Action(tap_orb.clone()));
                    assert_eq!(table.game.mana(), blue_mana(2), "{label}");
                    table.pass_until(after_untap);
                    assert_eq!(untapped(&table.game.state), [true; 3], "{label}");
                    decision
                } else {
                    // The next question is already which land to untap.
                    let decision = table.next();
                    assert_eq!(
                        decision,
                        Decision::ChooseEffectOption {
                            player,
                            source: orb,
                            option_count: 2,
                        },
                        "{label}"
                    );
                    assert_eq!(table.game.state.step, Step::Untap, "{label}");
                    table.act(SurfaceAction::Action(Action::ChooseEffectOption(0)));
                    table.next();
                    assert_ne!(table.game.state.step, Step::Untap, "{label}");
                    let state = &table.game.state;
                    assert_eq!(untapped(state), [true, true, false], "{label}");
                    decision
                };
                results.push(decision);
            }
            results
        };
        assert_eq!(play(true), play(false), "{rule:?}");
    }
}
