//! Echo after the creature changed its controller (#1607) or left the
//! battlefield (#1679), and with a land whose type an effect sets (#1451).

use super::*;
use mtg_kernel::rl::{
    policy_legal_action_candidates_v5, ObservationV5, PendingEffectChoiceSemanticV4,
};

const SEATS: [PlayerId; 2] = [P0, P1];

/// When a test saves and loads the game.
#[derive(Clone, Copy, PartialEq)]
enum Reload {
    Never,
    BeforePayment,
    AtEachQuestion,
}

const RELOADS: [Reload; 3] = [Reload::Never, Reload::BeforePayment, Reload::AtEachQuestion];

#[derive(Clone)]
struct Echo {
    state: GameState,
    seat: PlayerId,
    name: &'static str,
    creature: ObjectId,
    permanents: Vec<ObjectId>,
    reload: Reload,
}

fn start(seat: PlayerId) -> GameState {
    let mut state = islands();
    state.active_player = seat;
    state.priority_player = seat;
    state
}

fn reloaded(state: &GameState) -> GameState {
    let loaded: GameState = serde_json::from_slice(&serde_json::to_vec(state).unwrap()).unwrap();
    assert_eq!(state.state_hash(), loaded.state_hash());
    loaded
}

impl Echo {
    /// `seat`'s upkeep with the echo trigger of `name` on the stack.
    fn new(
        mut state: GameState,
        seat: PlayerId,
        name: &'static str,
        permanents: &[&str],
        prepare: impl FnOnce(&mut GameState),
    ) -> Self {
        let creature = put(&mut state, seat, name, Zone::Hand);
        enter(&mut state, creature);
        let opponent = Target::Player(seat.opponent());
        settle_with(&mut state, |_, decision| match decision {
            Decision::ChooseTargets { legal_targets, .. } if legal_targets.contains(&opponent) => {
                Action::ChooseTarget(opponent)
            }
            other => first_answer(other),
        });
        let permanents = permanents
            .iter()
            .map(|name| put(&mut state, seat, name, Zone::Battlefield))
            .collect::<Vec<_>>();
        prepare(&mut state);
        let turn = state.turn;
        run_until(
            &mut state,
            |state| {
                state.turn > turn
                    && state.active_player == seat
                    && state.step == Step::Upkeep
                    && state.stack.iter().any(|item| item.source == creature)
            },
            |_, _| None,
        );
        assert_eq!(state.players[seat.index()].life, 20);
        Self {
            state,
            seat,
            name,
            creature,
            permanents,
            reload: Reload::Never,
        }
    }

    fn with_reload(mut self, reload: Reload) -> Self {
        self.reload = reload;
        if reload == Reload::BeforePayment {
            self.state = reloaded(&self.state);
        }
        self
    }

    /// Plays on and returns whether "pay or sacrifice" is asked. If not, the
    /// trigger has resolved.
    fn asks(&mut self) -> bool {
        match settle(&mut self.state) {
            Some(Decision::ChooseEffectOption {
                player,
                option_count,
                ..
            }) => {
                assert_eq!((player, option_count), (self.seat, 2));
                true
            }
            None => false,
            other => panic!("unexpected choice: {other:?}"),
        }
    }

    fn answer(&mut self, option: u16) {
        if self.reload == Reload::AtEachQuestion {
            self.state = reloaded(&self.state);
        }
        act(&mut self.state, Action::ChooseEffectOption(option));
    }

    fn life(&self) -> i32 {
        self.state.players[self.seat.index()].life
    }

    fn pool(&self) -> [u8; 6] {
        self.state.players[self.seat.index()].mana_pool
    }

    fn tapped(&self) -> Vec<ObjectId> {
        self.permanents
            .iter()
            .copied()
            .filter(|&object| self.state.objects.get(object).tapped)
            .collect()
    }

    fn assert_untouched(&self) {
        assert_eq!((self.life(), self.pool()), (20, [0; 6]));
        assert!(self.tapped().is_empty());
    }

    /// The trigger has resolved, and the creature is in `expected`.
    fn assert_resolved(&mut self, expected: Zone) {
        assert!(!self.asks());
        assert_eq!(
            zone(&self.state, self.creature),
            expected,
            "{} of {:?}",
            self.name,
            self.seat
        );
    }

    fn saw(&self, viewer: PlayerId) -> ObservationV5 {
        observe_policy_v5(&self.state, &PolicySurfaceV5::new(), viewer, 0, 0, 0, 1).unwrap()
    }

    /// The answers to the waiting question, in order.
    fn answers(&self) -> Vec<ActionSemanticV1> {
        let mut surface = PolicySurfaceV5::new();
        let mut state = self.state.clone();
        let decision = surface.next_decision(&mut state).unwrap();
        let rows = policy_legal_action_candidates_v5(&decision, &surface, &state)
            .unwrap()
            .into_iter()
            .map(|row| row.record.semantic)
            .collect::<Vec<_>>();
        for (index, row) in rows.iter().enumerate() {
            let ActionSemanticV1::ChooseEffectOption {
                option_index,
                option_count,
                ..
            } = row
            else {
                panic!("unexpected answer: {row:?}");
            };
            assert_eq!(usize::from(*option_index), index);
            assert_eq!(usize::from(*option_count), rows.len());
        }
        rows
    }
}

/// A Magus of the Moon that Oko made an Elk has no abilities but still makes
/// nonbasic lands Mountains (613.1d, 613.6, #1451). Yavimaya Coast then pays
/// the {R} of an echo cost without damage. Dress Down can't stand in for Oko
/// here: it would take echo from the creature too.
#[test]
fn a_painland_under_a_magus_without_abilities_pays_red_without_damage() {
    let lands = ["Forest", "Forest", "Forest", "Yavimaya Coast"];
    for seat in SEATS {
        for reload in RELOADS {
            let prepare = |state: &mut GameState| elk_magus(state, seat);
            let mut game = Echo::new(start(seat), seat, "Avalanche Riders", &lands, prepare)
                .with_reload(reload);
            assert!(game.asks(), "pay or sacrifice");
            game.answer(0);
            game.assert_resolved(Zone::Battlefield);
            assert_eq!((game.life(), game.pool()), (20, [0; 6]));
            assert_eq!(game.tapped(), game.permanents);
        }
    }
}

/// The opponent's Magus of the Moon, which `seat`'s Oko made an Elk.
fn elk_magus(state: &mut GameState, seat: PlayerId) {
    let magus = put(state, seat.opponent(), "Magus of the Moon", Zone::Hand);
    enter(state, magus);
    let oko = put(state, seat, "Oko, Thief of Crowns", Zone::Hand);
    enter(state, oko);
    settled(state);
    activate(state, oko, 1, &[Target::Object(magus)]);
    settled(state);
    let elk = [Subtype::Elk.stable_id()];
    assert_eq!(engine::effective_subtype_ids(state, magus), elk);
}

mod departed_echo {
    use super::*;

    // Elves and Survival both play Wirewood Symbiote with these three Elves.
    // Return one to reuse its entry ability while echo is on the stack.
    fn returned(seat: PlayerId, name: &'static str, lands: &[&str], reload: Reload) -> Echo {
        let mut state = start(seat);
        let symbiote = put(&mut state, seat, "Wirewood Symbiote", Zone::Battlefield);
        let mut game = Echo::new(state, seat, name, lands, |_| {});
        let elf = game.creature;
        activate(&mut game.state, symbiote, 0, &[Target::Object(symbiote)]);
        run_until(
            &mut game.state,
            |s| s.stack.len() == 1 && s.stack[0].source == elf && zone(s, elf) == Zone::Hand,
            |_, choice| match choice {
                Decision::ChooseCostTargets { candidates, .. } => {
                    assert_eq!(candidates.as_slice(), &[elf]);
                    Some(Action::ChooseCostTarget(elf))
                }
                Decision::CastSpellOrPass { .. } => None,
                other => panic!("unexpected choice during the untap: {other:?}"),
            },
        );
        game.with_reload(reload)
    }

    fn check_question(game: &mut Echo) {
        assert!(game.asks());
        let mut loaded = game.clone();
        loaded.state = reloaded(&game.state);
        for viewer in SEATS {
            let seen = game.saw(viewer);
            assert_eq!(seen, loaded.saw(viewer));
            let context = seen.projection.surface.engine_context;
            let pending = context.pending_effect.unwrap();
            assert_eq!(pending.controller, game.seat.into());
            let source = pending.source.unwrap();
            assert_eq!(source.arena_id, game.creature.0);
            assert_eq!(source.card_db_id, id(game.name));
            assert_eq!(source.zone, Zone::Battlefield);
            assert_eq!(
                source.zone_change_count + 1,
                game.state.objects.get(game.creature).zone_change_count
            );
            assert!(matches!(
                pending.choice,
                Some(PendingEffectChoiceSemanticV4::Options {
                    player,
                    option_count: 2,
                    ..
                }) if player == game.seat.into()
            ));
        }
        assert_eq!(game.answers(), loaded.answers());
    }

    #[test]
    fn symbiote_returns_the_elf_but_its_echo_can_still_be_paid() {
        for seat in SEATS {
            for reload in RELOADS {
                for (name, cost) in [
                    ("Multani's Acolyte", 2),
                    ("Yavimaya Granger", 3),
                    ("Deranged Hermit", 5),
                ] {
                    let mut game = returned(seat, name, &["Forest"; 5][..cost], reload);
                    check_question(&mut game);
                    let mut decline = game.clone();
                    decline.answer(1);
                    decline.assert_resolved(Zone::Hand);
                    decline.assert_untouched();

                    game.answer(0);
                    game.assert_resolved(Zone::Hand);
                    assert_eq!(game.tapped(), game.permanents);
                    assert_eq!(game.pool(), [0; 6]);
                }
            }
        }
    }

    #[test]
    fn declining_the_old_echo_cannot_sacrifice_a_new_incarnation() {
        for seat in SEATS {
            for reload in RELOADS {
                let mut game = returned(seat, "Multani's Acolyte", &["Forest"; 2], reload);
                // Model the card entering again before the old trigger resolves.
                enter(&mut game.state, game.creature);
                assert!(game.asks());
                game.answer(1);
                game.assert_resolved(Zone::Battlefield);
                game.assert_untouched();
            }
        }
    }

    /// Without the mana nobody is asked, and a creature that left isn't
    /// sacrificed, whether it stayed away or came back.
    #[test]
    fn an_old_echo_that_cannot_be_paid_sacrifices_nothing() {
        for seat in SEATS {
            for reload in RELOADS {
                let mut game = returned(seat, "Multani's Acolyte", &["Plains"; 2], reload);
                let mut again = game.clone();
                game.assert_resolved(Zone::Hand);
                game.assert_untouched();

                enter(&mut again.state, again.creature);
                again.assert_resolved(Zone::Battlefield);
                again.assert_untouched();
            }
        }
    }
}

mod stolen_echo {
    use super::*;

    const CARDS: [(&str, &[&str]); 5] = [
        ("Multani's Acolyte", &["Forest"; 2]),
        ("Yavimaya Granger", &["Forest"; 3]),
        ("Deranged Hermit", &["Forest"; 5]),
        ("Avalanche Riders", &["Mountain"; 4]),
        ("Ghitu Slinger", &["Mountain"; 3]),
    ];

    // The active player has priority. Their opponent casts Dominate for
    // exactly the creature's mana value.
    fn take(game: &mut Echo, lands: &[&str]) {
        let player = game.seat.opponent();
        let state = &mut game.state;
        let spell = put(state, player, "Dominate", Zone::Hand);
        let x = u8::try_from(engine::object_mana_value(state, game.creature)).unwrap();
        act(state, Action::Pass);
        pool(state, player, &[ManaColor::U; 2], 1 + x);
        cast(state, spell, &[Target::Object(game.creature)]);
        settle_with(state, |_, decision| match decision {
            Decision::ChooseEffectOption { .. } => Action::ChooseEffectOption(0),
            other => panic!("unexpected choice for Dominate: {other:?}"),
        });
        assert_eq!(state.objects.get(game.creature).controller, player);
        game.seat = player;
        game.permanents = lands
            .iter()
            .map(|name| put(state, player, name, Zone::Battlefield))
            .collect();
        if game.reload == Reload::BeforePayment {
            game.state = reloaded(state);
        }
    }

    fn next_upkeep(game: &mut Echo, due: bool) {
        // The turn number advances only as the starting player becomes active.
        let start = (game.state.turn, game.state.active_player);
        let player = game.seat;
        run_until(
            &mut game.state,
            |s| {
                (s.turn, s.active_player) != start
                    && s.active_player == player
                    && s.step == Step::Upkeep
            },
            |_, choice| match choice {
                Decision::ChooseEffectOption { .. } => panic!("early echo"),
                _ => None,
            },
        );
        assert_eq!(game.state.stack.len(), usize::from(due));
        if due {
            assert_eq!(game.state.stack[0].source, game.creature);
            assert_eq!(game.state.stack[0].controller, player);
        }
    }

    fn paid(owner: PlayerId, name: &'static str, lands: &[&str], reload: Reload) -> Echo {
        let mut game = Echo::new(start(owner), owner, name, lands, |_| {}).with_reload(reload);
        assert!(game.asks());
        game.answer(0);
        game.assert_resolved(Zone::Battlefield);
        game
    }

    fn check_question(game: &mut Echo) {
        assert!(game.asks());
        let views = SEATS.map(|viewer| game.saw(viewer));
        let rows = game.answers();
        assert_eq!(rows.len(), 2);
        let mut copy = game.clone();
        copy.state = reloaded(&game.state);
        assert_eq!(views, SEATS.map(|viewer| copy.saw(viewer)));
        assert_eq!(rows, copy.answers());
    }

    #[test]
    fn dominate_after_payment_renews_echo_once_for_either_controller() {
        for owner in SEATS {
            for reload in RELOADS {
                for (name, lands) in CARDS {
                    let mut game = paid(owner, name, lands, reload);
                    take(&mut game, lands);
                    next_upkeep(&mut game, true);
                    check_question(&mut game);
                    let mut decline = game.clone();
                    decline.answer(1);
                    decline.assert_resolved(Zone::Graveyard);
                    assert!(decline.state.players[owner.index()]
                        .graveyard
                        .contains(&game.creature));

                    game.answer(0);
                    game.assert_resolved(Zone::Battlefield);
                    assert_eq!(game.tapped(), game.permanents);
                    next_upkeep(&mut game.clone(), false);

                    // The first controller takes it back after both paid.
                    take(&mut game, &[]);
                    assert_eq!(game.seat, owner);
                    next_upkeep(&mut game, true);
                    check_question(&mut game);
                    game.answer(1);
                    game.assert_resolved(Zone::Graveyard);
                }
            }
        }
    }

    #[test]
    fn dominate_before_first_upkeep_moves_the_one_echo_to_the_new_controller() {
        for owner in SEATS {
            for reload in RELOADS {
                for (name, lands) in CARDS {
                    let mut state = start(owner);
                    let creature = put(&mut state, owner, name, Zone::Hand);
                    enter(&mut state, creature);
                    settle_with(&mut state, |_, choice| match choice {
                        Decision::ChooseTargets { .. } if name == "Ghitu Slinger" => {
                            Action::ChooseTarget(Target::Player(owner.opponent()))
                        }
                        other => first_answer(other),
                    });
                    let mut game = Echo {
                        state,
                        seat: owner,
                        name,
                        creature,
                        permanents: Vec::new(),
                        reload,
                    };
                    take(&mut game, lands);
                    next_upkeep(&mut game, true);
                    check_question(&mut game);
                    game.answer(0);
                    game.assert_resolved(Zone::Battlefield);
                    next_upkeep(&mut game, false);
                }
            }
        }
    }

    #[test]
    fn stolen_acolyte_is_sacrificed_without_mana_and_paid_with_floated_mana() {
        for owner in SEATS {
            for reload in RELOADS {
                let original = paid(owner, "Multani's Acolyte", &["Forest"; 2], reload);
                let mut unable = original.clone();
                take(&mut unable, &["Island"; 2]);
                next_upkeep(&mut unable, true);
                unable.assert_resolved(Zone::Graveyard);
                unable.assert_untouched();

                let mut floated = original;
                take(&mut floated, &["Forest"; 2]);
                next_upkeep(&mut floated, true);
                pool(&mut floated.state, floated.seat, &[ManaColor::G; 2], 0);
                check_question(&mut floated);
                floated.answer(0);
                floated.assert_resolved(Zone::Battlefield);
                floated.assert_untouched();
            }
        }
    }
}
