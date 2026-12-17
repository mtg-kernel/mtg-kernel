use super::*;
use crate::expanded_deck_training_v1::ExpandedDeckListV1;
use crate::ids::{ObjectId, PlayerId};
use crate::mana::ManaColor::{B, R};
use crate::rl::{ActionSemanticV1 as Row, TargetRefV1};
use crate::rl_session::FastActorDecisionV1;
use crate::state::{GameState, Step};
use serde_json::json;

fn card(name: &str) -> u16 {
    crate::card_def::card_id_by_name(name).unwrap()
}

// The two registered 75s from registered_nine_75s.json. The explicit
// builder canonicalizes both lists before either physical shuffle.
fn deck(name: &str, side: &[(&str, usize)]) -> ExpandedDeckListV1 {
    let mut mainboard = crate::runtime_decks::runtime_deck_by_id(name)
        .unwrap()
        .card_ids
        .to_vec();
    let mut sideboard: Vec<u16> = side
        .iter()
        .flat_map(|&(name, n)| std::iter::repeat_n(card(name), n))
        .collect();
    mainboard.sort_unstable();
    sideboard.sort_unstable();
    assert_eq!((mainboard.len(), sideboard.len()), (60, 15));
    ExpandedDeckListV1 {
        label: name.into(),
        mainboard,
        sideboard,
    }
}

fn input(actor: PlayerId, london: bool, full: bool, manual: bool) -> PauperPaymentEpisodeV1 {
    let affinity = deck(
        "Affinity",
        &[
            ("Red Elemental Blast", 1),
            ("Krark-Clan Shaman", 1),
            ("Unexpected Fangs", 1),
            ("Gorilla Shaman", 1),
            ("Blue Elemental Blast", 2),
            ("Breath Weapon", 1),
            ("Pyroblast", 4),
            ("Hydroblast", 4),
        ],
    );
    assert_eq!(
        crate::rl_session::explicit_deck_hash_v1(&affinity.mainboard),
        0x7ed1401e1caa233f
    );
    let terror = deck(
        "Terror",
        &[
            ("Hydroblast", 4),
            ("Annul", 4),
            ("Gut Shot", 4),
            ("Envelop", 1),
            ("Blue Elemental Blast", 1),
            ("Piracy Charm", 1),
        ],
    );
    let mut decks = [affinity, terror];
    decks.swap(0, actor.index());
    let seed = [5556, 12896][actor.index()];
    let mut episode = json!({
        "id":"affinity-payment", "seed":seed,
        "starting_player":actor.0, "learner_seat":actor.0, "selected":decks,
        "registered":decks, "postboard":false, "max_physical_decisions":512, "max_policy_steps":1024
    });
    if london {
        episode["opening"] = json!("london-v1");
        episode["mulligan_modes"] = json!(["learned", "learned"]);
    }
    let mut full_priority = [false; 2];
    full_priority[actor.index()] = full;
    let mut payment = [false; 2];
    payment[actor.index()] = manual;
    PauperPriorityEpisodeV1 {
        episode: serde_json::from_value(episode).unwrap(),
        full_priority,
    }
    .with_manual_payment(payment)
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
enum Answer {
    Action(u64, u64, u32),
    Pay(PaymentAnswerV1),
}

struct Run {
    session: Box<PauperPaymentSessionV1>,
    answers: Vec<Answer>,
}

fn position(rows: &[Row], wanted: impl Fn(&Row) -> bool) -> u32 {
    rows.iter()
        .position(wanted)
        .unwrap_or_else(|| panic!("action missing from {rows:?}")) as u32
}

fn play(name: &str) -> impl Fn(&Row) -> bool + '_ {
    move |row| matches!(row, Row::PlayLand { source, .. } if source.card_db_id == card(name))
}

fn cast(name: &str) -> impl Fn(&Row) -> bool + '_ {
    move |row| matches!(row, Row::CastSpell { source, .. } if source.card_db_id == card(name))
}

fn pass(row: &Row) -> bool {
    matches!(row, Row::Pass { .. })
}

impl Run {
    fn state(&self) -> &GameState {
        self.session.session().game_state()
    }

    fn decision(&self) -> FastActorDecisionV1 {
        match self.session.current_response() {
            PauperResponseV1::Actor(FastActorResponseV1::Decision(d)) => d,
            other => panic!("expected an actor decision, got {other:?}"),
        }
    }

    fn rows(&self) -> Vec<Row> {
        self.session
            .session()
            .diagnostic_current_action_semantics()
            .unwrap()
    }

    fn preview(&self, index: u32) -> Result<Option<Vec<PaymentRowV1>>, String> {
        let d = self.decision();
        self.session
            .payment_options(self.session.profile_sha256(), d.episode_id, d.step, index)
    }

    fn payment(&self) -> Arc<PaymentMenuV1> {
        match self.session.current_response() {
            PauperResponseV1::Payment(m) => m,
            other => panic!("expected payment, got {other:?}"),
        }
    }

    fn submit(&mut self, answer: Answer) {
        match &answer {
            Answer::Action(id, step, index) => {
                self.session
                    .step(self.session.profile_sha256(), *id, *step, *index)
                    .unwrap();
            }
            Answer::Pay(receipt) => {
                let menu = self.payment();
                self.session.pay(&menu, receipt).unwrap();
            }
        }
        self.answers.push(answer);
    }

    fn choose(&mut self, wanted: impl Fn(&Row) -> bool) {
        let d = self.decision();
        self.submit(Answer::Action(
            d.episode_id,
            d.step,
            position(&self.rows(), wanted),
        ));
    }

    fn replay(&self, config: &PauperPaymentEpisodeV1) -> Run {
        let config: PauperPaymentEpisodeV1 =
            serde_json::from_slice(&serde_json::to_vec(config).unwrap()).unwrap();
        let answers: Vec<Answer> =
            serde_json::from_slice(&serde_json::to_vec(&self.answers).unwrap()).unwrap();
        let mut repeated = Run {
            session: Box::new(config.start().unwrap()),
            answers: Vec::new(),
        };
        assert_eq!(
            repeated.session.profile_sha256(),
            self.session.profile_sha256()
        );
        for answer in answers {
            repeated.submit(answer);
        }
        assert_eq!(self.answers, repeated.answers);
        assert_eq!(
            self.session.current_response(),
            repeated.session.current_response()
        );
        assert_eq!(
            self.session.submitted_payments(),
            repeated.session.submitted_payments()
        );
        assert_eq!(
            self.session.submitted_extra_priority(),
            repeated.session.submitted_extra_priority()
        );
        assert_eq!(self.state(), repeated.state());
        assert_eq!(self.rows(), repeated.rows());
        repeated
    }
}

fn opening(config: &PauperPaymentEpisodeV1) -> Run {
    let actor = PlayerId(config.episode.starting_player);
    let mut run = Run {
        session: Box::new(config.start().unwrap()),
        answers: Vec::new(),
    };
    if config.episode.opening.is_some() {
        for _ in 0..2 {
            run.choose(|row| {
                matches!(
                    row,
                    Row::ChooseLondonMulligan {
                        mulligan: false,
                        ..
                    }
                )
            });
        }
    }
    let state = run.state();
    let cards = &state.players[actor.index()];
    let top: Vec<_> = cards
        .hand
        .iter()
        .chain(cards.library.iter().take(1))
        .map(|&id| state.objects.get(id).card_def)
        .collect();
    assert_eq!(
        top,
        [
            [125, 48, 62, 79, 121, 58, 41, 117],
            [121, 62, 48, 79, 125, 18, 41, 58]
        ][actor.index()]
    );
    for _ in 0..8 {
        if run.state().step == Step::Main1 {
            break;
        }
        run.choose(pass);
    }
    run.choose(play("Great Furnace"));
    run
}

fn to_spellbomb(config: &PauperPaymentEpisodeV1, floating: [bool; 2]) -> Run {
    let actor = PlayerId(config.episode.starting_player);
    let mut run = opening(config);
    let first_turn = run.state().turn_key_v1();
    run.choose(cast("Krark-Clan Shaman"));
    if config.manual_payment[actor.index()] {
        let p = run.payment();
        assert_eq!(p.caster, PlayerSeatV1::from(actor));
        assert_eq!(p.spell.card_db_id, card("Krark-Clan Shaman"));
        assert!(
            matches!(p.rows.as_slice(), [PaymentRowV1::Tap { source, color: R }] if source.card_db_id == card("Great Furnace"))
        );
        run.submit(Answer::Pay(p.answer(0).unwrap()));
    }
    let mut played_island = false;
    for _ in 0..128 {
        let state = run.state();
        if state.step == Step::Main1
            && state.active_player == actor
            && state.turn_key_v1() > first_turn
            && run.decision().acting_player == PlayerSeatV1::from(actor)
        {
            break;
        }
        if !played_island
            && run.decision().acting_player == PlayerSeatV1::from(actor.opponent())
            && run.rows().iter().any(play("Island"))
        {
            run.choose(play("Island"));
            played_island = true;
        } else {
            run.choose(pass);
        }
    }
    assert!(played_island);
    assert_eq!(run.state().active_player, actor);
    assert!(run.state().turn_key_v1() > first_turn);
    run.choose(play("Vault of Whispers"));
    for (name, should_tap) in ["Great Furnace", "Vault of Whispers"]
        .into_iter()
        .zip(floating)
    {
        if should_tap {
            run.choose(|row| matches!(row,Row::ActivateManaAbility { source, .. } if source.card_db_id==card(name)));
        }
    }
    assert!(run.rows().iter().any(cast("Nihil Spellbomb")));
    run
}

fn on_board(state: &GameState, actor: PlayerId, name: &str) -> ObjectId {
    *state.players[actor.index()]
        .battlefield
        .iter()
        .find(|&&id| state.objects.get(id).card_def == card(name))
        .unwrap()
}

fn expected_row(run: &Run, actor: PlayerId, floating: bool, color: ManaColor) -> PaymentRowV1 {
    if floating {
        return PaymentRowV1::Floating { color };
    }
    let land = on_board(
        run.state(),
        actor,
        if color == R {
            "Great Furnace"
        } else {
            "Vault of Whispers"
        },
    );
    PaymentRowV1::Tap {
        source: crate::rl::card_ref(run.state(), land).unwrap(),
        color,
    }
}

// Inspect the actual held-priority menu and then the issued targets in a
// disposable ordinary branch. Targeted casts are outside the payment mode.
fn response(run: &Run, actor: PlayerId, spent: ManaColor, floating: [bool; 2]) {
    let state = run.state();
    assert_eq!(run.decision().acting_player, PlayerSeatV1::from(actor));
    assert!(state.engine.pending_cast.is_none());
    assert_eq!(state.stack.len(), 1);
    assert_eq!(
        state.objects.get(state.stack[0].source).card_def,
        card("Nihil Spellbomb")
    );
    let mut pool = [0; 6];
    for ((name, color), already_tapped) in [("Great Furnace", R), ("Vault of Whispers", B)]
        .into_iter()
        .zip(floating)
    {
        let source = on_board(state, actor, name);
        assert_eq!(
            state.objects.get(source).tapped,
            already_tapped || spent == color
        );
        pool[color.pool_index()] = u8::from(already_tapped && spent != color);
    }
    assert_eq!(state.players[actor.index()].mana_pool, pool);
    assert!(state.players[actor.index()].restricted_mana_pool.is_empty());

    let (kept, unavailable) = if spent == R {
        ("Toxin Analysis", "Galvanic Blast")
    } else {
        ("Galvanic Blast", "Toxin Analysis")
    };
    let rows = run.rows();
    assert!(!rows.iter().any(cast(unavailable)));
    let index = position(&rows, cast(kept));
    let d = run.decision();
    let mut ordinary = run.session.session().clone();
    ordinary.step(d.episode_id, d.step, index).unwrap();
    let targets = ordinary.diagnostic_current_action_semantics().unwrap();
    let shaman = on_board(state, actor, "Krark-Clan Shaman");
    assert!(
        targets.iter().any(|row| match row {
            Row::ChooseTarget { source, target, .. } if source.card_db_id == card(kept) =>
                match target {
                    TargetRefV1::Player { player } =>
                        spent == B && *player == PlayerSeatV1::from(actor.opponent()),
                    TargetRefV1::Object { object } => spent == R && object.arena_id == shaman.0,
                    _ => false,
                },
            _ => false,
        }),
        "missing target for {kept}: {targets:?}"
    );
}

#[test]
fn registered_affinity_keeps_the_chosen_response_for_all_eight_payments() {
    for actor in [PlayerId::P0, PlayerId::P1] {
        for london in [false, true] {
            let config = input(actor, london, true, true);
            for floating in [[false, false], [true, false], [false, true], [true, true]] {
                for (i, spent) in [R, B].into_iter().enumerate() {
                    let mut run = to_spellbomb(&config, floating);
                    let before = run.decision();
                    let choices = [
                        expected_row(&run, actor, floating[0], R),
                        expected_row(&run, actor, floating[1], B),
                    ];
                    let position_before = run.state().clone();
                    let cast_index = position(&run.rows(), cast("Nihil Spellbomb"));
                    let available = run.preview(cast_index).unwrap().unwrap();
                    assert_eq!(run.decision(), before);
                    assert_eq!(run.state(), &position_before);
                    assert_eq!(run.session.submitted_payments()[actor.index()], 1);
                    run.choose(cast("Nihil Spellbomb"));
                    let p = run.payment();
                    assert_eq!(p.cast_index, cast_index);
                    assert_eq!(p.rows, available);
                    assert_eq!(p.rows.len(), 2);
                    assert!(choices.iter().all(|c| p.rows.contains(c)));
                    assert_eq!(p.caster, PlayerSeatV1::from(actor));
                    assert_eq!(p.spell.card_db_id, card("Nihil Spellbomb"));
                    assert_eq!(p.step, before.step + 1);
                    assert_eq!(run.state(), &position_before);
                    assert_eq!(run.session.submitted_payments()[actor.index()], 1);
                    let index = p.rows.iter().position(|row| row == &choices[i]).unwrap() as u32;
                    run.submit(Answer::Pay(p.answer(index).unwrap()));
                    assert_eq!(run.session.submitted_payments()[actor.index()], 2);
                    assert_eq!(
                        run.session.submitted_payments()[actor.opponent().index()],
                        0
                    );
                    assert_eq!(run.decision().step, before.step + 2);
                    assert_eq!(
                        run.decision().physical_decision_id,
                        before.physical_decision_id + 1
                    );
                    assert_eq!(
                        run.decision().environment_revision,
                        before.environment_revision + 1
                    );
                    response(&run, actor, spent, floating);
                    run.replay(&config);
                }
            }
        }
    }
}

#[test]
fn full_priority_and_payment_are_independent_and_omission_keeps_legacy_bytes() {
    for actor in [PlayerId::P0, PlayerId::P1] {
        for london in [false, true] {
            let mut hashes = std::collections::BTreeSet::new();
            let mut common = None;
            for full in [false, true] {
                let auto = input(actor, london, full, false);
                let bytes = serde_json::to_vec(&auto).unwrap();
                let old: PauperPriorityEpisodeV1 = serde_json::from_slice(&bytes).unwrap();
                assert_eq!(bytes, serde_json::to_vec(&old).unwrap());
                let old = old.start().unwrap();
                let manual = input(actor, london, full, true);
                let mut control = to_spellbomb(&auto, [true, true]);
                let mut chosen = to_spellbomb(&manual, [true, true]);
                assert_eq!(old.profile_sha256(), control.session.profile_sha256());
                for run in [&control, &chosen] {
                    assert!(hashes.insert(run.session.profile_sha256()));
                    assert_eq!(
                        run.state(),
                        &*common.get_or_insert_with(|| run.state().clone())
                    );
                    assert_eq!(
                        run.session.submitted_extra_priority()[actor.index()] > 0,
                        full
                    );
                    assert_eq!(
                        run.session.submitted_extra_priority()[actor.opponent().index()],
                        0
                    );
                }
                assert_eq!(control.rows(), chosen.rows());
                let d = chosen.decision();
                let index = position(&chosen.rows(), cast("Nihil Spellbomb"));
                assert_eq!(control.preview(index).unwrap(), None);
                assert_eq!(
                    chosen.preview(position(&chosen.rows(), pass)).unwrap(),
                    None
                );
                assert!(chosen
                    .session
                    .payment_options(old.profile_sha256(), d.episode_id, d.step, index)
                    .is_err());
                assert!(chosen
                    .session
                    .step(old.profile_sha256(), d.episode_id, d.step, index)
                    .is_err());
                control.choose(cast("Nihil Spellbomb"));
                chosen.choose(cast("Nihil Spellbomb"));
                let p = chosen.payment();
                assert_eq!(
                    p.rows,
                    [
                        PaymentRowV1::Floating { color: B },
                        PaymentRowV1::Floating { color: R }
                    ]
                );
                chosen.submit(Answer::Pay(p.answer(0).unwrap()));
                assert_eq!(control.state(), chosen.state());
                assert_eq!(control.rows(), chosen.rows());
                assert_eq!(control.session.submitted_payments(), [0; 2]);
                assert_eq!(
                    control.session.submitted_extra_priority(),
                    chosen.session.submitted_extra_priority()
                );
                assert_eq!(
                    control.session.session().physical_decision_count(),
                    chosen.session.session().physical_decision_count()
                );
                assert_eq!(
                    control.session.session().policy_step_count() + 2,
                    chosen.session.session().policy_step_count()
                );
                if full {
                    response(&control, actor, B, [true, true]);
                }
            }
            assert_eq!(hashes.len(), 4);
        }
    }
}

#[test]
fn only_the_live_menu_can_commit_the_exact_recorded_payment_once() {
    let config = input(PlayerId::P1, true, true, true);
    let mut run = to_spellbomb(&config, [true, false]);
    let before = run.state().clone();
    let extra = run.session.submitted_extra_priority();
    let paid = run.session.submitted_payments();
    let d = run.decision();
    let index = position(&run.rows(), cast("Nihil Spellbomb"));
    let profile = run.session.profile_sha256();
    for (id, step, selected) in [
        (d.episode_id + 1, d.step, index),
        (d.episode_id, d.step + 1, index),
        (d.episode_id, d.step, u32::MAX),
    ] {
        assert!(run
            .session
            .payment_options(profile, id, step, selected)
            .is_err());
        assert!(run.session.step(profile, id, step, selected).is_err());
        assert_eq!(run.decision(), d);
    }
    run.choose(cast("Nihil Spellbomb"));
    let menu = run.payment();
    let mut replay = run.replay(&config);
    assert!(run
        .session
        .payment_options(profile, d.episode_id, d.step, index)
        .is_err());
    assert!(Arc::ptr_eq(&menu, &run.payment()));
    let other = replay.payment();
    assert_eq!(menu, other);
    assert!(!Arc::ptr_eq(&menu, &other));
    assert!(menu.answer(u32::MAX).is_err());
    let receipt = menu.answer(1).unwrap();
    assert!(matches!(
        &receipt.payment,
        PaymentRowV1::Tap { color: B, .. }
    ));
    assert!(run
        .session
        .step(profile, d.episode_id, d.step, index)
        .is_err());
    assert!(run.session.pay(&other, &receipt).is_err());
    assert!(replay.session.pay(&menu, &receipt).is_err());
    for edit in 0..10 {
        let mut wrong = receipt.clone();
        match edit {
            0 => wrong.profile_sha256[0] ^= 1,
            1 => wrong.episode_id += 1,
            2 => wrong.step += 1,
            3 => wrong.caster = PlayerSeatV1::P0,
            4 => wrong.spell.zone_change_count += 1,
            5 => wrong.spell.arena_id += 1,
            6 => wrong.cast_index += 1,
            7 => wrong.index = u32::MAX,
            8 => wrong.payment = menu.rows[0].clone(),
            _ => {
                let PaymentRowV1::Tap { source, .. } = &mut wrong.payment else {
                    unreachable!()
                };
                source.zone_change_count += 1;
            }
        }
        assert!(run.session.pay(&menu, &wrong).is_err());
        assert!(Arc::ptr_eq(&run.payment(), &menu));
        assert_eq!(&before, run.state());
        assert_eq!(run.session.submitted_payments(), paid);
        assert_eq!(run.session.submitted_extra_priority(), extra);
        assert_eq!(run.session.session().policy_step_count(), d.step);
    }
    run.submit(Answer::Pay(receipt.clone()));
    replay.submit(Answer::Pay(receipt.clone()));
    assert_eq!(run.state(), replay.state());
    let after = run.state().clone();
    assert!(run.session.pay(&menu, &receipt).is_err());
    assert_eq!(run.state(), &after);
    response(&run, PlayerId::P1, B, [true, false]);
}

#[test]
fn unsupported_casts_and_insufficient_policy_budget_never_run_the_automatic_payer() {
    let mut config = input(PlayerId::P0, false, true, true);
    let mut run = to_spellbomb(&config, [true, false]);
    let d = run.decision();
    for name in ["Galvanic Blast", "Toxin Analysis", "Ichor Wellspring"] {
        let index = position(&run.rows(), cast(name));
        let before = run.state().clone();
        let counts = run.session.submitted_payments();
        let unavailable = run.preview(index).unwrap_err();
        let error = run
            .session
            .step(run.session.profile_sha256(), d.episode_id, d.step, index)
            .unwrap_err();
        assert_eq!(error, unavailable);
        assert!(error.contains("untargeted one-mana"), "{error}");
        assert_eq!(run.state(), &before);
        assert_eq!(run.decision(), d);
        assert_eq!(run.session.submitted_payments(), counts);
    }
    // Give a copy of the current position a transport the Pauper contract
    // cannot represent. Both paths must reject it before applying the cast.
    let index = position(&run.rows(), cast("Nihil Spellbomb"));
    assert!(run.preview(index).unwrap().is_some());
    let mut edited = run.session.session().census_edited_clone_v1(|state| {
        state.extra_turn_v1 = Some(crate::extra_turn_v1::ExtraTurnStateV1 {
            occurrence: 1,
            own_turns_started: [1, 1],
            previous_player: state.active_player.opponent(),
            next_regular_player: state.active_player.opponent(),
            current_extra: None,
            original_first_turn: false,
            queued: Vec::new(),
        });
    });
    let before = edited.game_state().clone();
    let native = edited.step(d.episode_id, d.step, index).unwrap_err();
    assert_eq!(native.code, RlSessionErrorCode::StaleEnvironmentBinding);
    assert_eq!(edited.game_state(), &before);
    run.session.game.session = edited;
    assert_eq!(run.preview(index).unwrap_err(), native.to_string());
    assert_eq!(
        run.session
            .step(run.session.profile_sha256(), d.episode_id, d.step, index)
            .unwrap_err(),
        native.to_string()
    );
    assert_eq!(run.state(), &before);
    assert_eq!(run.decision(), d);

    config.episode.max_policy_steps = d.step + 1;
    let mut short = to_spellbomb(&config, [true, false]);
    assert_eq!(short.decision().step, d.step);
    let before = short.state().clone();
    let index = position(&short.rows(), cast("Nihil Spellbomb"));
    let s = short.decision();
    let error = short
        .session
        .step(short.session.profile_sha256(), s.episode_id, s.step, index)
        .unwrap_err();
    assert_eq!(short.preview(index).unwrap_err(), error);
    assert!(error.contains("two policy steps"), "{error}");
    assert_eq!(short.state(), &before);
    assert_eq!(short.decision(), s);
}

#[test]
fn a_payment_flag_on_the_other_seat_cannot_intercept_the_caster() {
    let mut config = input(PlayerId::P1, false, true, false);
    config.manual_payment = [true, false];
    let mut run = to_spellbomb(&config, [true, true]);
    run.choose(cast("Nihil Spellbomb"));
    assert_eq!(run.session.submitted_payments(), [0; 2]);
    response(&run, PlayerId::P1, B, [true, true]);
}
