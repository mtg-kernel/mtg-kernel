use super::*;
use crate::environment_randomization_v2::PhysicalOwnerV2;
use crate::eternal_sideboard_s1b_v1::meddling_mage_entry::{JournalV1, FIRST_PREPARED_CHARGE};
use crate::policy_observation_v6::tests::put;
use crate::step_bound_v1::{
    late_writes_v1, receipt_tests_v1::start_at, steps_since_decision_v1, STEP_BOUND_V1,
};

const P0: PlayerId = PlayerId::P0;
const P1: PlayerId = PlayerId::P1;

struct CopyMenu {
    state: GameState,
    producer: ObjectId,
    entrant: ObjectId,
    donor: ObjectId,
}

impl CopyMenu {
    fn new(name: &str, producer_zone: Zone, from: Zone, donor_name: &str) -> Self {
        let island = card_def::card_id_by_name("Island").unwrap();
        let mut state = GameState::new_from_libraries_environment_v2(
            &[island; 3],
            &[island; 3],
            crate::rl::card_name,
            17,
        );
        state.step = Step::Main1;
        let producer = put(&mut state, P0, name, producer_zone);
        let entrant = put(&mut state, P0, "Phyrexian Metamorph", from);
        let donor = put(&mut state, P1, donor_name, Zone::Battlefield);
        assert_ne!(producer, ObjectId(0));
        Self {
            state,
            producer,
            entrant,
            donor,
        }
    }

    fn act(&mut self, action: Action) {
        issue_and_step_for_test(&mut self.state, action).unwrap();
    }

    fn cast(&mut self, color: ManaColor, generic: u8) {
        self.state.players[0].mana_pool[color.pool_index()] = 1;
        self.state.players[0].mana_pool[ManaColor::C.pool_index()] = generic;
        self.act(Action::CastSpell(self.producer));
    }

    fn reach_donor(&mut self) {
        for _ in 0..24 {
            let action = match advance_until_decision(&mut self.state) {
                Decision::ChooseEffectTargets { source, .. } if source == self.entrant => return,
                Decision::ChooseEffectTargets { source, .. } if source == self.producer => {
                    Action::ChooseEffectTarget(Target::Object(self.entrant))
                }
                Decision::CastSpellOrPass { .. } if !self.state.stack.is_empty() => Action::Pass,
                other => panic!(
                    "expected a copy choice for {}: {other:?}",
                    self.state.objects.get(self.producer).name
                ),
            };
            step(&mut self.state, action).unwrap();
        }
        panic!("copy choice was not issued");
    }

    fn answer(&self, initial_steps: u64) -> (GameState, u64, bool) {
        let mut state = self.state.clone();
        start_at(&mut state, initial_steps);
        FIRST_PREPARED_CHARGE.set(None);
        late_writes_v1::take();
        step(
            &mut state,
            Action::ChooseEffectTarget(Target::Object(self.donor)),
        )
        .unwrap();
        let (entrant, at, crossed) = FIRST_PREPARED_CHARGE.take().expect("prepared copy receipt");
        assert_eq!(entrant, self.entrant);
        let writes = late_writes_v1::take();
        assert!(!writes.contains(&"copy resolution restore"), "{writes:?}");
        assert!(!writes.contains(&"Flash payment choice"), "{writes:?}");
        (state, at, crossed)
    }

    /// Calibrate on the actual prepared receipt, including when the search
    /// discards the staged history on a crossing. The adjacent charge is the
    /// entry's zone-change receipt.
    fn boundary(&self) -> (GameState, GameState, GameState) {
        assert_eq!(
            self.state
                .engine
                .event_history
                .step_budget_v1()
                .staged_effect_source,
            None
        );
        let (control, cost, pilot_crossed) = self.answer(0);
        assert!(!pilot_crossed);
        assert_eq!(control.engine.halted, None);
        assert_eq!(control.objects.get(self.entrant).zone, Zone::Battlefield);
        assert_eq!(
            control.objects.get(self.entrant).card_def,
            control.objects.get(self.donor).card_def
        );

        let (at_limit, _, crossed_at_limit) =
            self.answer(STEP_BOUND_V1 - steps_since_decision_v1(&control));
        assert!(!crossed_at_limit);
        assert_eq!(steps_since_decision_v1(&at_limit), STEP_BOUND_V1);
        assert_eq!(at_limit.engine.halted, None);
        assert_eq!(
            at_limit
                .engine
                .event_history
                .step_budget_v1()
                .staged_effect_source,
            None
        );
        assert_eq!(at_limit.engine.event_history, control.engine.event_history);
        assert_eq!(at_limit.state_hash(), control.state_hash());
        assert_eq!(
            at_limit.diagnostic_state_hash(),
            control.diagnostic_state_hash()
        );

        let (below, at, first_crossed) = self.answer(STEP_BOUND_V1 - cost);
        assert_eq!((at, first_crossed), (STEP_BOUND_V1, false));
        let (crossed, at, first_crossed) = self.answer(STEP_BOUND_V1 + 1 - cost);
        assert_eq!((at, first_crossed), (STEP_BOUND_V1 + 1, true));
        for state in [&below, &crossed] {
            assert_eq!(steps_since_decision_v1(state), STEP_BOUND_V1 + 1);
            // The crossing returns inside the producer's resolving-source
            // scope, which is not restored after it (8cb74946b; the driver
            // already settled the halt with that source).
            assert_eq!(
                state
                    .engine
                    .event_history
                    .step_budget_v1()
                    .staged_effect_source,
                Some(self.producer)
            );
            assert_eq!(
                state.engine.halted,
                Some((UnsupportedMechanic::StepBoundExceeded, self.producer))
            );
        }
        if self.state.objects.get(self.producer).name != "Tinker" {
            assert!(
                matches!(below.engine.event_history.last(), Some(CommittedEvent::ZoneChange {
                object, to: Zone::Battlefield, ..
            }) if *object == self.entrant)
            );
            assert!(
                matches!(crossed.engine.event_history.last(), Some(CommittedEvent::MeddlingMageEntryV1 { journal })
                if matches!(journal.as_ref(), JournalV1::NoncastCopyPrepared { copy } if copy.physical.source == self.entrant))
            );
        }
        (control, below, crossed)
    }
}

#[test]
fn flash_copy_receipt_stops_before_payment_choice() {
    let mut menu = CopyMenu::new("Flash", Zone::Hand, Zone::Hand, "Mind Stone");
    menu.cast(ManaColor::U, 1);
    menu.reach_donor();
    let (mut control, _, crossed) = menu.boundary();
    assert!(matches!(advance_until_decision(&mut control),
        Decision::ChooseEffectOption { source, .. } if source == menu.producer));
    assert!(crossed.engine.pending_effect.is_none());
}

#[test]
fn corpse_dance_copy_receipt_stops_before_buyback_haste_and_exile() {
    let mut menu = CopyMenu::new(
        "Corpse Dance",
        Zone::Hand,
        Zone::Graveyard,
        "Llanowar Elves",
    );
    menu.cast(ManaColor::B, 4);
    menu.act(Action::ChooseKicker(true));
    menu.reach_donor();
    let (control, _, crossed) = menu.boundary();
    assert_eq!(control.objects.get(menu.producer).zone, Zone::Hand);
    assert!(has_effective_keyword(
        &control,
        menu.entrant,
        Keywords::HASTE
    ));
    assert!(control
        .eternal_v1
        .as_ref()
        .unwrap()
        .c5c
        .dance_exiles
        .iter()
        .any(|(creature, _)| creature.object == menu.entrant));
    assert_eq!(crossed.objects.get(menu.producer).zone, Zone::Stack);
    assert_eq!(
        crossed.engine.until_end_of_turn,
        menu.state.engine.until_end_of_turn
    );
    assert!(crossed.eternal_v1.as_ref().is_none_or(
        |eternal| eternal.c5c.buybacks.is_empty() && eternal.c5c.dance_exiles.is_empty()
    ));
}

#[test]
fn breach_copy_receipt_stops_before_timestamp_haste_and_sacrifice() {
    let mut menu = CopyMenu::new(
        "Through the Breach",
        Zone::Hand,
        Zone::Hand,
        "Llanowar Elves",
    );
    menu.cast(ManaColor::R, 4);
    menu.reach_donor();
    let (control, _, crossed) = menu.boundary();
    let breach = &control.eternal_v1.as_ref().unwrap().c9c;
    let [(creature, haste_timestamp)] = breach.breach_haste.as_slice() else {
        panic!("expected one haste grant");
    };
    assert_eq!(creature.object, menu.entrant);
    assert_eq!(breach.breach_sacrifices.as_slice(), &[(*creature, P0)]);
    assert_eq!(crossed.engine.next_effect_timestamp, *haste_timestamp);
    assert!(crossed
        .eternal_v1
        .as_ref()
        .is_none_or(|eternal| eternal.c9c.breach_haste.is_empty()
            && eternal.c9c.breach_sacrifices.is_empty()));
}

#[test]
fn tinker_copy_receipt_keeps_tinkers_source_before_shuffling_or_publishing_the_move() {
    for (with_spell_underneath, nested_preview) in [(true, false), (false, false), (true, true)] {
        // The nested preview needs Consuming Aberration on the battlefield,
        // a card only the Limited card table registers: a build without it
        // has no fixture for that variant.
        if nested_preview && card_def::card_id_by_name("Consuming Aberration").is_none() {
            continue;
        }
        let mut menu = CopyMenu::new("Tinker", Zone::Hand, Zone::Library, "Mind Stone");
        if nested_preview {
            put(&mut menu.state, P0, "Island", Zone::Graveyard);
            put(
                &mut menu.state,
                P1,
                "Consuming Aberration",
                Zone::Battlefield,
            );
            assert!(event::has_potential_aberration_battlefield_v1(&menu.state));
        }
        let fodder = put(&mut menu.state, P0, "Sol Ring", Zone::Battlefield);
        put(&mut menu.state, P0, "Mind Stone", Zone::Battlefield);
        let underneath = with_spell_underneath.then(|| {
            let teferi = put(
                &mut menu.state,
                P0,
                "Teferi, Time Raveler",
                Zone::Battlefield,
            );
            crate::planeswalker_v1::add_loyalty_counters(&mut menu.state, teferi, 4);
            begin_activation(&mut menu.state, P0, teferi, 0);
            finalize_activation(&mut menu.state);
            assert_eq!(
                resolve_top_of_stack(&mut menu.state),
                ResolutionProgress::Complete
            );
            let spell = put(&mut menu.state, P0, "Brainstorm", Zone::Hand);
            menu.state.players[0].mana_pool[ManaColor::U.pool_index()] = 1;
            begin_cast(&mut menu.state, P0, spell);
            finalize_cast(&mut menu.state, Vec::new()).unwrap();
            assert_ne!(spell, menu.producer);
            let underlying_item = menu.state.stack.last().unwrap();
            assert_eq!(underlying_item.source, spell);
            underlying_item.clone()
        });
        menu.cast(ManaColor::U, 2);
        menu.act(Action::ChooseCostTarget(fodder));
        menu.reach_donor();
        let (control, below, crossed) = menu.boundary();
        if nested_preview {
            let restored =
                serde_json::from_slice(&serde_json::to_vec(&menu.state).unwrap()).unwrap();
            let mut restored_menu = CopyMenu {
                state: restored,
                producer: menu.producer,
                entrant: menu.entrant,
                donor: menu.donor,
            };
            restored_menu.reach_donor();
            let (restored_control, _, restored_crossed) = restored_menu.boundary();
            assert_eq!(
                restored_control.diagnostic_state_hash(),
                control.diagnostic_state_hash()
            );
            assert_eq!(
                restored_crossed.diagnostic_state_hash(),
                crossed.diagnostic_state_hash()
            );
        }
        let ordinal = |state: &GameState| {
            state
                .environment_randomization_v2()
                .unwrap()
                .next_live_shuffle_ordinal(PhysicalOwnerV2::P0)
        };
        assert_eq!(ordinal(&control), ordinal(&menu.state) + 1);
        for state in [&below, &crossed] {
            assert_eq!(state.stack.as_slice(), underneath.as_slice());
            assert_eq!(state.objects.get(menu.entrant).zone, Zone::Library);
            assert_eq!(state.players[0].library, menu.state.players[0].library);
            assert_eq!(ordinal(state), ordinal(&menu.state));
            assert!(!state.engine.event_history.iter().any(|event| matches!(event,
                CommittedEvent::MeddlingMageEntryV1 { journal } if matches!(journal.as_ref(),
                    JournalV1::NoncastCopyPrepared { copy } if copy.physical.source == menu.entrant))));
        }
    }
}

#[test]
fn other_registered_copy_spells_stop_before_restoring_the_replay_scope() {
    for (name, from, color, generic) in [
        ("Reanimate", Zone::Graveyard, ManaColor::B, 0),
        ("Exhume", Zone::Graveyard, ManaColor::B, 1),
        ("Shallow Grave", Zone::Graveyard, ManaColor::B, 1),
        ("Stronghold Gambit", Zone::Hand, ManaColor::R, 1),
    ] {
        let mut menu = CopyMenu::new(name, Zone::Hand, from, "Llanowar Elves");
        menu.cast(color, generic);
        if name == "Reanimate" {
            menu.act(Action::ChooseTarget(Target::Object(menu.entrant)));
        }
        menu.reach_donor();
        let (_, below, crossed) = menu.boundary();
        if name == "Stronghold Gambit" {
            // The entries that it recorded before the first move are not updated after the limit.
            for state in [&below, &crossed] {
                let recorded = &state.eternal_v1.as_ref().unwrap().s1o.gambit_entries;
                assert!(matches!(recorded[..], [entry] if entry.object == menu.entrant));
            }
        }
    }
}

#[test]
fn registered_copy_abilities_stop_before_restoring_the_replay_scope() {
    for name in [
        "Goblin Welder",
        "Recurring Nightmare",
        "Animate Dead",
        "Oath of Druids",
    ] {
        let mut menu = match name {
            "Goblin Welder" => {
                let mut menu =
                    CopyMenu::new(name, Zone::Battlefield, Zone::Graveyard, "Mind Stone");
                let rock = put(&mut menu.state, P0, "Sol Ring", Zone::Battlefield);
                menu.act(Action::ActivateAbility(menu.producer, 0));
                menu.act(Action::ChooseTarget(Target::Object(rock)));
                menu.act(Action::ChooseTarget(Target::Object(menu.entrant)));
                menu
            }
            "Recurring Nightmare" => {
                let mut menu =
                    CopyMenu::new(name, Zone::Battlefield, Zone::Graveyard, "Mind Stone");
                let fodder = put(&mut menu.state, P0, "Llanowar Elves", Zone::Battlefield);
                put(&mut menu.state, P0, "Llanowar Elves", Zone::Battlefield);
                menu.act(Action::ActivateAbility(menu.producer, 0));
                menu.act(Action::ChooseTarget(Target::Object(menu.entrant)));
                menu.act(Action::ChooseCostTarget(fodder));
                menu
            }
            "Animate Dead" => {
                let mut menu = CopyMenu::new(name, Zone::Hand, Zone::Graveyard, "Llanowar Elves");
                menu.cast(ManaColor::B, 1);
                menu.act(Action::ChooseTarget(Target::Object(menu.entrant)));
                menu
            }
            "Oath of Druids" => {
                let mut menu =
                    CopyMenu::new(name, Zone::Battlefield, Zone::Library, "Llanowar Elves");
                menu.state.step = Step::Upkeep;
                let upkeep = CommittedEvent::UpkeepBegan { player: P0 };
                menu.state
                    .engine
                    .event_history
                    .push(upkeep.clone())
                    .unwrap();
                menu.state.engine.event_log.push(upkeep);
                collect_and_queue_triggers(&mut menu.state);
                assert!(drain_pending_triggers_or_decide(&mut menu.state).is_none());
                assert_eq!(
                    resolve_top_of_stack(&mut menu.state),
                    ResolutionProgress::Suspended
                );
                menu.act(Action::ChooseEffectOption(0));
                menu
            }
            _ => unreachable!(),
        };
        menu.reach_donor();
        menu.boundary();
    }
}
