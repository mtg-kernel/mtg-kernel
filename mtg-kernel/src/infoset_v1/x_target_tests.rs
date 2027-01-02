//! Exports while a spell with "mana value X or less" waits and its target is
//! gone. When such a spell resolves, the engine looks for the event that
//! targeted the permanent, and for the event in which it left. An export has
//! to keep both.
use super::*;

/// The spell, and its mana for X = 1, the mana value of Llanowar Elves.
const X_SPELLS: [(&str, [(ManaColor, u8); 2]); 2] = [
    ("Dominate", [(ManaColor::U, 2), (ManaColor::C, 2)]),
    (
        "Blue Sun's Twilight",
        [(ManaColor::U, 2), (ManaColor::C, 1)],
    ),
];

struct Waiting {
    state: GameState,
    lists: [Vec<u16>; 2],
    elves: ObjectId,
    /// The one spell on the stack, which targets the Elves.
    spell: ObjectId,
}

/// `caster` aims `name` at the other player's Llanowar Elves. That player also
/// holds `answer` and a Counterspell, and has priority.
fn waiting(caster: PlayerId, (name, mana): (&str, [(ManaColor, u8); 2]), answer: &str) -> Waiting {
    let ids = |names: [&str; 3]| names.map(|name| card_id_by_name(name).unwrap()).to_vec();
    let owner = caster.opponent();
    let mut lists = [Vec::new(), Vec::new()];
    lists[caster.index()] = ids([name, "Island", "Island"]);
    lists[owner.index()] = ids(["Llanowar Elves", answer, "Counterspell"]);
    let mut state = copy_game_starting(&lists, &ALTERNATE_THREE, caster);
    let elves = hand_card(&state, owner, card_id_by_name("Llanowar Elves").unwrap());
    put(&mut state, elves, Zone::Battlefield);
    let spell = cast(&mut state, caster, name, &mana, elves);
    assert_eq!(state.stack[0].v4.x_value, 1, "{name}");
    pass(&mut state, 1);
    Waiting {
        state,
        lists,
        elves,
        spell,
    }
}

fn put(state: &mut GameState, object: ObjectId, zone: Zone) {
    propose_and_commit(state, ProposedEvent::zone_change(object, zone));
    advance_until_decision(state);
    assert_eq!(state.objects.get(object).zone, zone);
}

/// Cast at the smallest payable X for this target.
fn cast(
    state: &mut GameState,
    player: PlayerId,
    name: &str,
    mana: &[(ManaColor, u8)],
    target: ObjectId,
) -> ObjectId {
    float(state, player, mana);
    let spell = hand_card(state, player, card_id_by_name(name).unwrap());
    act(state, Action::CastSpell(spell)).unwrap();
    act(state, Action::ChooseTarget(Target::Object(target))).unwrap();
    let mut decision = advance_until_decision(state);
    if matches!(decision, Decision::ChooseEffectOption { .. }) {
        act(state, Action::ChooseEffectOption(0)).unwrap();
        decision = advance_until_decision(state);
    }
    assert!(
        matches!(decision, Decision::CastSpellOrPass { .. }),
        "{name}: {decision:?}"
    );
    spell
}

fn pass(state: &mut GameState, times: usize) {
    for _ in 0..times {
        assert!(matches!(
            advance_until_decision(state),
            Decision::CastSpellOrPass { .. }
        ));
        act(state, Action::Pass).unwrap();
    }
    advance_until_decision(state);
}

impl Waiting {
    /// The Elves' owner answers with `name`, and the Elves are in `zone`
    /// afterwards. The first spell still waits.
    fn answer(&mut self, name: &str, mana: &[(ManaColor, u8)], zone: Zone) {
        let owner = self.state.objects.get(self.elves).owner;
        cast(&mut self.state, owner, name, mana, self.elves);
        self.keep_a_response(owner);
        pass(&mut self.state, 2);
        assert_eq!(self.state.objects.get(self.elves).zone, zone);
        self.still_waits();
    }

    /// `player` can still cast Counterspell, so that no pass is forced later.
    fn keep_a_response(&mut self, player: PlayerId) {
        float(&mut self.state, player, &[(ManaColor::U, 2)]);
    }

    fn still_waits(&self) {
        let waiting: Vec<ObjectId> = self.state.stack.iter().map(|row| row.source).collect();
        assert_eq!(waiting, [self.spell]);
        assert_eq!(self.state.stack[0].targets, [Target::Object(self.elves)]);
    }

    fn hidden(&self, viewer: PlayerId, label: &str) {
        for (mode, export) in EXPORT_MODES {
            let at = format!("{label}, {mode}, {viewer:?}");
            let result = export(&token_input(&self.state, viewer, &self.lists));
            let Err(ExportErrorV1::Refused { code, detail }) = result else {
                panic!("{at}: expected a refusal");
            };
            assert_eq!(code, RefusalCodeV1::R1, "{at}: {detail}");
            assert!(!detail.contains("Llanowar"), "{at}: {detail}");
            if self.state.objects.get(self.elves).zone == Zone::Library {
                assert_eq!(detail, "a live reference names an untracked object", "{at}");
            }
        }
    }
}

/// The Elves die or are exiled in response, or die and are exiled after that.
/// The loaded game goes on for both viewers, and the spell does nothing.
#[test]
fn issue1780_an_export_plays_on_after_the_target_of_an_x_spell_left() {
    let red = [(ManaColor::R, 1)];
    let white = [(ManaColor::W, 1)];
    for caster in [PlayerId::P0, PlayerId::P1] {
        for spell in X_SPELLS {
            for (answer, mana, zone) in [
                ("Lightning Bolt", &red, Zone::Graveyard),
                ("Swords to Plowshares", &white, Zone::Exile),
            ] {
                let mut game = waiting(caster, spell, answer);
                game.answer(answer, mana, zone);
                let label = format!("{}, {answer}, {caster:?}", spell.0);
                check(&game.state, &game.lists, &label, Next::Settle);
                if zone == Zone::Graveyard {
                    put(&mut game.state, game.elves, Zone::Exile);
                    let label = format!("{label}, then exiled");
                    check(&game.state, &game.lists, &label, Next::Settle);
                }
            }
        }
    }
}

/// The Elves are in their owner's hand. The owner's export plays on. The other
/// player gets none, and the refusal doesn't name the card.
#[test]
fn issue1780_only_the_owner_exports_an_x_spell_with_its_target_in_hand() {
    let mana = [(ManaColor::U, 1), (ManaColor::C, 1)];
    for caster in [PlayerId::P0, PlayerId::P1] {
        for spell in X_SPELLS {
            let mut game = waiting(caster, spell, "Snap");
            game.answer("Snap", &mana, Zone::Hand);
            let label = format!("{}, Snap, {caster:?}", spell.0);
            check_views(
                &game.state,
                &game.lists,
                &label,
                Next::Settle,
                &[caster.opponent()],
            );
            game.hidden(caster, &label);
        }
    }
}

/// The Elves are on top of their owner's library, and both players saw them go
/// there. Both exports must play on.
#[test]
fn issue1780_both_viewers_follow_the_target_to_a_public_library_position() {
    let mana = [(ManaColor::W, 2)];
    for caster in [PlayerId::P0, PlayerId::P1] {
        for spell in X_SPELLS {
            let mut game = waiting(caster, spell, "Unexpectedly Absent");
            game.answer("Unexpectedly Absent", &mana, Zone::Library);
            let label = format!("{}, Unexpectedly Absent, {caster:?}", spell.0);
            check(&game.state, &game.lists, &label, Next::Settle);
        }
    }
}

#[test]
fn issue1780_an_unknown_library_position_stays_hidden() {
    for caster in [PlayerId::P0, PlayerId::P1] {
        let owner = caster.opponent();
        for spell in X_SPELLS {
            for private in [false, true] {
                let mut game = waiting(caster, spell, "Lightning Bolt");
                game.keep_a_response(owner);
                let event = if private {
                    ProposedEvent::private_top_library_insert(game.elves)
                } else {
                    ProposedEvent::zone_change(game.elves, Zone::Library)
                };
                propose_and_commit(&mut game.state, event);
                advance_until_decision(&mut game.state);
                assert_eq!(game.state.objects.get(game.elves).zone, Zone::Library);
                game.still_waits();
                let label = format!("{}, {caster:?}, private look {private}", spell.0);
                game.hidden(caster, &label);
                if private {
                    check_views(&game.state, &game.lists, &label, Next::Settle, &[owner]);
                } else {
                    game.hidden(owner, &label);
                }
            }
        }
    }
}

/// A legal target changes sides. Returning the same card after Bolt gives a
/// new permanent, which stays under its owner's control.
#[test]
fn issue1780_only_the_targeted_incarnation_changes_sides() {
    for caster in [PlayerId::P0, PlayerId::P1] {
        for spell in X_SPELLS {
            let mut game = waiting(caster, spell, "Lightning Bolt");
            game.keep_a_response(caster.opponent());
            let label = format!("{}, {caster:?}", spell.0);
            check(&game.state, &game.lists, &label, Next::Settle);
            game.answer("Lightning Bolt", &[(ManaColor::R, 1)], Zone::Graveyard);
            put(&mut game.state, game.elves, Zone::Battlefield);
            game.still_waits();
            let label = format!("{label}, returned");
            check(&game.state, &game.lists, &label, Next::Settle);
            // Bolt targeted the same creature, but only the X spell waits.
            for viewer in [caster, caster.opponent()] {
                for (mode, export) in EXPORT_MODES {
                    let out = export(&token_input(&game.state, viewer, &game.lists)).unwrap();
                    let row = &out.state.stack[0];
                    let events = out.state.engine.event_history.iter();
                    let linked: Vec<_> = events
                        .filter_map(|event| match event {
                            CommittedEvent::Targeted {
                                target,
                                targeting_stack_item,
                                ..
                            } if row.targets[0] == Target::Object(*target) => {
                                Some(*targeting_stack_item)
                            }
                            _ => None,
                        })
                        .collect();
                    assert_eq!(
                        linked,
                        [row.v4.stack_item_id],
                        "{label}, {mode}, {viewer:?}"
                    );
                }
            }
        }
    }
}

/// Psychatog's boarded Dominate against Sligh. Use ordinary Eternal libraries
/// so the ordered graveyard rules don't refuse the export first.
#[test]
fn issue1780_dominate_plays_on_after_mogg_fanatic_shoots_its_caster() {
    const FANATIC: &str = "Mogg Fanatic";
    const BOLT: &str = "Lightning Bolt";
    for caster in [PlayerId::P0, PlayerId::P1] {
        let owner = caster.opponent();
        let (name, mana) = X_SPELLS[0];
        // Two Bolts and one library slot leave Sligh a response after refill.
        let mine = [name, "Island", "Island", "Island", "Island", "Island"];
        let theirs = [FANATIC, FANATIC, FANATIC, BOLT, BOLT, FANATIC];
        let lists = life_payment::decks(caster, &mine, &theirs);
        let draws = [&ALTERNATE_THREE[..], &ALTERNATE_THREE[..4]].concat();
        let shoot = |index: usize| {
            let mut state = copy_game_starting(&lists, &draws, caster);
            let fanatic = state.players[owner.index()].hand[index];
            let id = card_id_by_name(FANATIC).unwrap();
            assert_eq!(state.objects.get(fanatic).card_def, id);
            put(&mut state, fanatic, Zone::Battlefield);
            let spell = cast(&mut state, caster, name, &mana, fanatic);
            assert_eq!(state.stack[0].v4.x_value, 1);
            pass(&mut state, 1);
            act(&mut state, Action::ActivateAbility(fanatic, 0)).unwrap();
            loop {
                let action = match advance_until_decision(&mut state) {
                    Decision::CastSpellOrPass { .. } => break,
                    Decision::ChooseTargets { .. } => Action::ChooseTarget(Target::Player(caster)),
                    Decision::ChooseCostTargets { .. } => Action::ChooseCostTarget(fanatic),
                    other => panic!("unexpected Fanatic decision: {other:?}"),
                };
                act(&mut state, action).unwrap();
            }
            assert_eq!(state.objects.get(fanatic).zone, Zone::Graveyard);
            assert_eq!(state.stack.len(), 2);
            float(&mut state, owner, &[(ManaColor::R, 1)]);
            pass(&mut state, 2);
            assert_eq!(state.players[caster.index()].life, 19);
            assert_eq!(state.stack.len(), 1);
            assert_eq!(state.stack[0].source, spell);
            assert_eq!(state.stack[0].targets, [Target::Object(fanatic)]);
            (state, fanatic)
        };
        let (mut game, fanatic) = shoot(0);
        let (mut other, twin) = shoot(1);
        let mut ordered = game.clone();
        ordered.engine.runtime_rules = engine::RuntimeRulesV1::OWNER_ORDERED_GRAVEYARD_V1;
        for viewer in [caster, owner] {
            for (mode, export) in EXPORT_MODES {
                assert_export_refused(
                    export(&token_input(&ordered, viewer, &lists)),
                    RefusalCodeV1::R2,
                    "native graveyard ordering requires its distinct public consumer",
                    mode,
                );
            }
        }
        for zone in [Zone::Graveyard, Zone::Exile] {
            if zone == Zone::Exile {
                put(&mut game, fanatic, zone);
                put(&mut other, twin, zone);
            }
            let label = format!("Dominate, Fanatic in {zone:?}, {caster:?}");
            for viewer in [caster, owner] {
                assert_export_refused(
                    export_v1_default(&token_input(&game, viewer, &lists)),
                    RefusalCodeV1::R2,
                    "generation field `zone_change_count` under `snapshot` pairs with no object",
                    &label,
                );
            }
            // The caster cannot tell which Fanatic left Sligh's hand.
            for (mode, export) in &EXPORT_MODES[1..] {
                let bytes =
                    |state: &GameState| export(&token_input(state, caster, &lists)).unwrap().bytes;
                assert!(bytes(&game) == bytes(&other), "{label}, {mode}");
            }
            check_exports(&game, &lists, &label, Next::Settle, |mode, _| mode != "v1");
        }
    }
}
