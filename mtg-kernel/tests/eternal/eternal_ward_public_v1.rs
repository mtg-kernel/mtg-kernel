//! Limited schema 5 (the public shroud contract) follows Ward payments: its
//! policy observation reports each pending or queued Ward payment
//! (`ward_payments`) with the Ward source, the exact targeting stack item,
//! the payer and the typed cost. Schema 4 keeps refusing the states the
//! legacy observation cannot represent: a life-payment Ward (Sedgemoor
//! Witch) and a generic Ward whose source two live stack items target
//! (Kappa Cannoneer).
#![cfg(feature = "eternal-fixtures")]

use mtg_kernel::card_def::CARD_DEFS;
use mtg_kernel::limited_session_v1::LimitedJsonlServerV1;
use serde_json::{json, Value};

const MAX_STEPS: usize = 3000;

fn deck(land: &str, card: &str) -> Value {
    json!({"cards": [{"name": land, "count": 17}, {"name": card, "count": 23}]})
}

fn name_of(card: &Value) -> Option<&'static str> {
    card["card_db_id"]
        .as_u64()
        .map(|id| CARD_DEFS[id as usize].name)
}

fn other(seat: &str) -> &'static str {
    if seat == "p0" {
        "p1"
    } else {
        "p0"
    }
}

/// Whether `seat` controls a battlefield permanent named `name`.
fn controls(decision: &Value, seat: &str, name: &str) -> bool {
    decision["observation"]["projection"]["battlefield"]
        .as_array()
        .into_iter()
        .flatten()
        .flat_map(|cards| cards.as_array().into_iter().flatten())
        .any(|card| card["stable"]["controller"] == seat && name_of(&card["stable"]) == Some(name))
}

fn stack(decision: &Value) -> &Vec<Value> {
    decision["observation"]["projection"]["stack"]
        .as_array()
        .unwrap()
}

/// The public stack rows whose targets include a card named `name`.
fn stack_rows_targeting(decision: &Value, name: &str) -> Vec<u64> {
    stack(decision)
        .iter()
        .filter(|row| {
            row["targets"].as_array().unwrap().iter().any(|target| {
                target["target_kind"] == "object" && name_of(&target["object"]) == Some(name)
            })
        })
        .map(|row| row["stack_index"].as_u64().unwrap())
        .collect()
}

/// A scripted game: the warded deck plays its lands and casts its card; the
/// burn deck holds its spells until the warded card is on the opposing
/// battlefield, then casts them at it (as often as it can), and answers
/// every Ward payment with `pay`.
struct Script {
    warded: &'static str,
    burn: &'static str,
    pay: bool,
}

impl Script {
    fn rank(&self, decision: &Value, action: &Value) -> u8 {
        let s = &action["semantic"];
        let actor = s["actor"].as_str().unwrap_or("p0");
        match s["action_kind"].as_str().unwrap() {
            "choose_london_mulligan" if s["mulligan"] == false => 0,
            "choose_effect_boolean" if s["value"] == self.pay => 0,
            "choose_effect_boolean" => 20,
            "choose_target" | "choose_effect_target"
                if s["target"]["target_kind"] == "object"
                    && name_of(&s["target"]["object"]) == Some(self.warded) =>
            {
                0
            }
            "choose_target" | "choose_effect_target" => 6,
            "play_land" => 0,
            "cast_spell" if name_of(&s["source"]) == Some(self.burn) => {
                if controls(decision, other(actor), self.warded) {
                    1
                } else {
                    30
                }
            }
            "cast_spell" => 1,
            "choose_attacker_inclusion" if s["include"] == false => 2,
            "pass" => 10,
            "activate_mana_ability" | "activate_ability" => 11,
            _ => 5,
        }
    }
}

struct Outcome {
    /// Every decision, in order.
    decisions: Vec<Value>,
    /// The action taken at each decision.
    actions: Vec<Value>,
    /// Each decision's raw reply line, exactly as the session wrote it.
    raw: Vec<String>,
    /// The terminal reason, if the game ended within the step bound.
    terminal_reason: Option<String>,
}

fn play(schema: u32, decks: [Value; 2], script: &Script) -> Outcome {
    let mut server = match schema {
        4 => LimitedJsonlServerV1::new_with_london_mulligans_v1(),
        5 => LimitedJsonlServerV1::new_with_public_shroud_v1(),
        _ => unreachable!(),
    };
    let mut request = json!({"schema_version": schema, "request_type": "reset",
        "request_id": "reset", "decks": decks,
        "episode_id": 11, "env_seed": 0x5741_5244_u64,
        "max_physical_decisions": 65536, "max_policy_steps": MAX_STEPS})
    .to_string();
    let mut outcome = Outcome {
        decisions: Vec::new(),
        actions: Vec::new(),
        raw: Vec::new(),
        terminal_reason: None,
    };
    for index in 0..MAX_STEPS {
        let line = server.handle_line(&request);
        let reply: Value = serde_json::from_str(&line).unwrap();
        assert_ne!(reply["response_type"], "error", "step {index}: {reply}");
        if reply["response_type"] == "terminal" {
            outcome.terminal_reason = reply["terminal"]["terminal_reason"]
                .as_str()
                .map(str::to_owned);
            return outcome;
        }
        let decision = reply["decision"].clone();
        let action = decision["legal_actions"]
            .as_array()
            .unwrap()
            .iter()
            .min_by_key(|action| script.rank(&decision, action))
            .unwrap()
            .clone();
        request = json!({"schema_version": schema, "request_type": "step",
            "request_id": format!("step-{index}"), "episode_id": decision["episode_id"],
            "expected_step": decision["step"], "selected_index": action["selected_index"],
            "selected_action_id": action["stable_id"]})
        .to_string();
        outcome.decisions.push(decision);
        outcome.raw.push(line);
        outcome.actions.push(action);
    }
    outcome
}

fn assert_followed(outcome: &Outcome) {
    if let Some(reason) = &outcome.terminal_reason {
        assert!(!reason.starts_with("fail_closed"), "{reason}");
    }
}

/// The lead's condition on the additive field: `ward_payments` is absent
/// from the raw reply (not null, not an empty object) at every decision
/// without a bound Ward payment, and when present it holds a pending or a
/// queued payment.
fn assert_ward_payments_only_when_bound(outcome: &Outcome, warded: &str) {
    let mut absent = 0;
    for (decision, raw) in outcome.decisions.iter().zip(&outcome.raw) {
        let payments = ward_payments(decision);
        if payments.is_null() {
            assert!(!raw.contains("ward_payments"), "{raw}");
            absent += 1;
            continue;
        }
        let pending = !payments["pending"].is_null();
        let queued = payments["queued"]
            .as_array()
            .is_some_and(|queued| !queued.is_empty());
        assert!(pending || queued, "an empty Ward record: {payments}");
        assert!(
            !stack_rows_targeting(decision, warded).is_empty(),
            "a Ward record with nothing targeting {warded}: {payments}"
        );
    }
    assert!(absent > 0, "decisions without a Ward payment were checked");
}

fn ward_payments(decision: &Value) -> &Value {
    &decision["observation"]["projection"]["ward_payments"]
}

/// Checks one Ward payment record against the public stack: its source is
/// the warded card, its targeting stack item targets that card and is
/// controlled by the payer, and its cost is `cost`.
fn check_payment(decision: &Value, payment: &Value, warded: &str, cost: &Value) {
    assert_eq!(name_of(&payment["ward_source"]), Some(warded), "{payment}");
    let index = payment["targeting_stack_index"].as_u64().unwrap();
    let row = stack(decision)
        .iter()
        .find(|row| row["stack_index"] == index)
        .unwrap_or_else(|| panic!("no stack row {index}: {payment}"));
    assert!(stack_rows_targeting(decision, warded).contains(&index));
    assert_eq!(row["controller"], payment["payer"]);
    assert_ne!(payment["payer"], payment["ward_source"]["controller"]);
    assert_eq!(&payment["cost"], cost);
}

#[test]
fn schema_5_follows_a_life_payment_ward_that_schema_4_refuses() {
    let decks = || {
        [
            deck("Swamp", "Sedgemoor Witch"),
            deck("Mountain", "Lightning Bolt"),
        ]
    };
    let life = json!({"kind": "life", "amount": 3});
    for pay in [true, false] {
        let script = Script {
            warded: "Sedgemoor Witch",
            burn: "Lightning Bolt",
            pay,
        };
        let public = play(5, decks(), &script);
        assert_followed(&public);
        let mut queued_seen = false;
        let mut answered = 0;
        for (index, decision) in public.decisions.iter().enumerate() {
            let payments = ward_payments(decision);
            for queued in payments["queued"].as_array().into_iter().flatten() {
                let trigger = queued["trigger_stack_index"].as_u64().unwrap();
                let row = stack(decision)
                    .iter()
                    .find(|row| row["stack_index"] == trigger)
                    .unwrap();
                assert_eq!(row["stack_item_kind"], "triggered_ability");
                assert_eq!(row["source"], queued["payment"]["ward_source"]);
                check_payment(decision, &queued["payment"], "Sedgemoor Witch", &life);
                queued_seen = true;
            }
            let action = &public.actions[index];
            if action["semantic"]["action_kind"] != "choose_effect_boolean" {
                continue;
            }
            // The payer chooses between paying and declining.
            let pending = &payments["pending"];
            check_payment(decision, pending, "Sedgemoor Witch", &life);
            let values: Vec<&Value> = decision["legal_actions"]
                .as_array()
                .unwrap()
                .iter()
                .map(|action| &action["semantic"]["value"])
                .collect();
            assert_eq!(values, [&json!(false), &json!(true)]);
            let payer = usize::from(pending["payer"] == "p1");
            let targeter = pending["targeting_stack_index"].as_u64().unwrap();
            let life_before = decision["observation"]["projection"]["life_totals"][payer]
                .as_i64()
                .unwrap();
            let after = &public.decisions[index + 1];
            let life_after = after["observation"]["projection"]["life_totals"][payer]
                .as_i64()
                .unwrap();
            let graveyard = &after["observation"]["projection"]["graveyards"][payer];
            let bolts_before = decision["observation"]["projection"]["graveyards"][payer]
                .as_array()
                .unwrap()
                .len();
            if pay {
                // Paying 3 life lets the Bolt resolve.
                assert_eq!(life_after, life_before - 3);
            } else {
                // Declining counters the Bolt: no life is paid, and the
                // countered Bolt goes to its owner's graveyard.
                assert_eq!(life_after, life_before);
                assert!(graveyard.as_array().unwrap().len() > bolts_before);
                assert!(!stack_rows_targeting(after, "Sedgemoor Witch").contains(&targeter));
            }
            answered += 1;
        }
        assert!(queued_seen, "pay={pay}: no queued life Ward");
        assert!(answered > 0, "pay={pay}: no life Ward answered");
        assert_ward_payments_only_when_bound(&public, "Sedgemoor Witch");
        for decision in &public.decisions {
            if stack_rows_targeting(decision, "Sedgemoor Witch").is_empty() {
                assert!(
                    ward_payments(decision).is_null(),
                    "{}",
                    ward_payments(decision)
                );
            }
        }

        let legacy = play(4, decks(), &script);
        assert_eq!(
            legacy.terminal_reason.as_deref(),
            Some("fail_closed:observation:life-payment Ward requires its typed observation successor")
        );
        for raw in &legacy.raw {
            assert!(!raw.contains("ward_payments"), "schema 4: {raw}");
        }
    }
}

#[test]
fn schema_5_binds_each_generic_ward_trigger_when_two_spells_target_its_source() {
    let decks = || {
        [
            deck("Island", "Kappa Cannoneer"),
            deck("Mountain", "Lightning Bolt"),
        ]
    };
    let script = Script {
        warded: "Kappa Cannoneer",
        burn: "Lightning Bolt",
        pay: false,
    };
    let generic = json!({"kind": "generic", "amount": 4});
    let public = play(5, decks(), &script);
    assert_followed(&public);
    assert_ward_payments_only_when_bound(&public, "Kappa Cannoneer");
    let mut doubly_targeted = 0;
    for decision in &public.decisions {
        let targeters = stack_rows_targeting(decision, "Kappa Cannoneer");
        let queued = ward_payments(decision)["queued"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        for record in &queued {
            check_payment(decision, &record["payment"], "Kappa Cannoneer", &generic);
            // Each trigger sits directly above the spell it is bound to.
            assert_eq!(
                record["trigger_stack_index"].as_u64().unwrap(),
                record["payment"]["targeting_stack_index"].as_u64().unwrap() + 1
            );
        }
        if targeters.len() >= 2 && queued.len() >= 2 {
            let mut bound: Vec<u64> = queued
                .iter()
                .map(|record| record["payment"]["targeting_stack_index"].as_u64().unwrap())
                .collect();
            bound.sort_unstable();
            bound.dedup();
            assert_eq!(bound.len(), queued.len(), "one trigger per targeter");
            doubly_targeted += 1;
        }
    }
    assert!(doubly_targeted > 0, "no position with two targeting spells");

    let legacy = play(4, decks(), &script);
    for raw in &legacy.raw {
        assert!(!raw.contains("ward_payments"), "schema 4: {raw}");
    }
    assert_eq!(
        legacy.terminal_reason.as_deref(),
        Some(
            "fail_closed:observation:legacy observation cannot identify the Ward-bound stack item unambiguously; the Ward observation successor is required"
        )
    );
}

// ---- Engine positions through the public policy surface ----------------------

mod positions {
    use super::name_of;
    use mtg_kernel::card_def::{card_id_by_name, CARD_DEFS};
    use mtg_kernel::effect::{EffectBooleanChoicePurpose, EffectOp};
    use mtg_kernel::engine::{self, Action, Decision};
    use mtg_kernel::event::{propose_and_commit, ProposedEvent};
    use mtg_kernel::human_bo3_v1::variable_cast_v1::{
        HumanVariableCastDecisionV1, HumanVariableCastSessionV1,
    };
    use mtg_kernel::human_bo3_v1::HumanDecisionErrorV1;
    use mtg_kernel::ids::{ObjectId, PlayerId, StackItemId};
    use mtg_kernel::mana::ManaColor;
    use mtg_kernel::policy_surface_v5::{PolicyDecisionV5, PolicySurfaceV5};
    use mtg_kernel::rl_session::variable_cast_v1::VariableCastSessionV1;
    use mtg_kernel::state::{
        DayNightV1, GameObject, GameState, ObjectStateV4, StackItem, StackItemKind,
        StackTargetContractV4, Step, Target, Zone,
    };
    use serde_json::{json, Value};

    const P0: PlayerId = PlayerId::P0;
    const P1: PlayerId = PlayerId::P1;

    fn id(name: &str) -> u16 {
        card_id_by_name(name).unwrap_or_else(|| panic!("{name}"))
    }

    /// P0's first main phase under the schema 5 public contract, P0 holding
    /// priority.
    fn game() -> GameState {
        let ids = vec![id("Island"); 20];
        let mut state = GameState::new_from_libraries(
            &ids,
            &ids,
            |id| CARD_DEFS[id as usize].object_name.into(),
            0x5741_5244_0001,
        );
        state.active_player = P0;
        state.priority_player = P0;
        state.step = Step::Main1;
        mtg_kernel::rl::enable_public_shroud_v1(&mut state);
        state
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
            _ => panic!("helper zone"),
        }
        object
    }

    fn pool(state: &mut GameState, player: PlayerId, colored: &[ManaColor], colorless: u8) {
        let pool = &mut state.players[player.index()].mana_pool;
        for color in colored {
            pool[color.pool_index()] += 1;
        }
        pool[ManaColor::C.pool_index()] += colorless;
    }

    fn next(state: &mut GameState) -> Decision {
        let decision = engine::advance_until_decision(state);
        assert!(
            !matches!(decision, Decision::Halted { .. }),
            "{decision:?}\nstack: {:#?}",
            state.stack
        );
        decision
    }

    fn act(state: &mut GameState, action: Action) {
        // The answer replies to the decision the driver issues for this world.
        let _ = engine::advance_until_decision(state);
        engine::step(state, action.clone()).unwrap_or_else(|error| panic!("{action:?}: {error}"));
    }

    /// Passes priority and orders triggers until `stop` holds at a decision.
    fn run_until(state: &mut GameState, stop: impl Fn(&GameState, &Decision) -> bool) -> Decision {
        for _ in 0..200 {
            let decision = next(state);
            if stop(state, &decision) {
                return decision;
            }
            match decision {
                Decision::CastSpellOrPass { .. } => act(state, Action::Pass),
                Decision::OrderTriggers { pending, .. } => {
                    act(state, Action::OrderTriggers((0..pending.len()).collect()))
                }
                other => panic!("unexpected decision: {other:?}"),
            }
        }
        panic!("never reached the expected decision");
    }

    fn priority_for(player: PlayerId) -> impl Fn(&GameState, &Decision) -> bool {
        move |_, decision| matches!(decision, Decision::CastSpellOrPass { player: p, .. } if *p == player)
    }

    /// P0 controls `warded`; P1 casts Lightning Bolt at it and passes, so P0
    /// holds priority with the Bolt and its Ward trigger on the stack.
    fn bolt_at(state: &mut GameState, warded: ObjectId) -> ObjectId {
        let bolt = put(state, P1, "Lightning Bolt", Zone::Hand);
        pool(state, P1, &[ManaColor::R], 0);
        run_until(state, priority_for(P1));
        act(state, Action::CastSpell(bolt));
        match next(state) {
            Decision::ChooseTargets { legal_targets, .. } => {
                assert!(legal_targets.contains(&Target::Object(warded)));
                act(state, Action::ChooseTarget(Target::Object(warded)));
            }
            other => panic!("expected the Bolt's target, got {other:?}"),
        }
        run_until(state, priority_for(P1));
        assert_eq!(state.stack.len(), 2, "the Bolt and its Ward trigger");
        act(state, Action::Pass);
        run_until(state, priority_for(P0));
        bolt
    }

    fn is_ward_boolean(decision: &Decision) -> bool {
        matches!(
            decision,
            Decision::ChooseEffectBoolean {
                purpose: EffectBooleanChoicePurpose::CounterUnlessPaysGeneric { .. }
                    | EffectBooleanChoicePurpose::CounterUnlessPaysLife { .. },
                ..
            }
        )
    }

    /// The public schema 5 observation and the policy action records at the
    /// current decision.
    fn public_view(state: &GameState) -> (Value, Vec<Value>) {
        let mut state = state.clone();
        let mut surface = PolicySurfaceV5::new();
        let decision = surface.next_decision(&mut state).unwrap();
        let actor = decision
            .actor(&state)
            .unwrap_or_else(|| panic!("no actor: {decision:?}"));
        let observation =
            mtg_kernel::rl::observe_policy_v5(&state, &surface, actor, 0, 0, 0, 1).unwrap();
        let actions = mtg_kernel::rl::legal_action_candidates_v5(&decision, &state)
            .unwrap()
            .into_iter()
            .map(|candidate| serde_json::to_value(&candidate.record).unwrap())
            .collect();
        (serde_json::to_value(&observation).unwrap(), actions)
    }

    /// `object`'s current stable public reference.
    fn card_stable(state: &GameState, object: ObjectId) -> Value {
        let live = state.objects.get(object);
        json!({"arena_id": object.0, "card_db_id": live.card_def,
            "controller": if live.controller == P0 { "p0" } else { "p1" },
            "owner": if live.owner == P0 { "p0" } else { "p1" },
            "zone": serde_json::to_value(live.zone).unwrap(),
            "zone_change_count": live.zone_change_count})
    }

    /// Review finding 1: the Ward source leaves the battlefield while its
    /// trigger waits, then (privately) stays in hand or goes into its
    /// owner's library (Brainstorm). Both Ward answers name the source by
    /// its public battlefield incarnation, the one `ward_payments` reports,
    /// so the two private outcomes give identical public actions.
    #[test]
    fn ward_answers_name_the_departed_source_by_its_public_incarnation() {
        for warded_name in ["Sedgemoor Witch", "Kappa Cannoneer"] {
            let mut views = Vec::new();
            for into_library in [false, true] {
                let mut state = game();
                let warded = put(&mut state, P0, warded_name, Zone::Battlefield);
                let on_battlefield = card_stable(&state, warded);
                bolt_at(&mut state, warded);
                propose_and_commit(&mut state, ProposedEvent::zone_change(warded, Zone::Hand));
                if into_library {
                    propose_and_commit(
                        &mut state,
                        ProposedEvent::zone_change(warded, Zone::Library),
                    );
                }
                pool(&mut state, P1, &[], 4);
                run_until(&mut state, |_, decision| is_ward_boolean(decision));
                let (observation, actions) = public_view(&state);
                let pending = &observation["projection"]["ward_payments"]["pending"];
                assert_eq!(pending["ward_source"], on_battlefield, "{warded_name}");
                let sources: Vec<&Value> = actions
                    .iter()
                    .map(|action| &action["semantic"]["source"])
                    .collect();
                assert_eq!(sources, [&on_battlefield, &on_battlefield], "{warded_name}");
                views.push(actions);
            }
            assert_eq!(
                views[0], views[1],
                "{warded_name}: the private move stays hidden"
            );
        }
    }

    /// The pending Ward record, both answers and their outcomes, for a
    /// generic and a life-payment Ward (review non-blocking finding 1).
    #[test]
    fn pending_ward_payment_answers_pay_or_counter() {
        for (warded_name, cost) in [
            ("Kappa Cannoneer", json!({"kind": "generic", "amount": 4})),
            ("Sedgemoor Witch", json!({"kind": "life", "amount": 3})),
        ] {
            for pay in [false, true] {
                let mut state = game();
                let warded = put(&mut state, P0, warded_name, Zone::Battlefield);
                let source = card_stable(&state, warded);
                let bolt = bolt_at(&mut state, warded);
                pool(&mut state, P1, &[], 4);
                run_until(&mut state, |_, decision| is_ward_boolean(decision));
                let (observation, actions) = public_view(&state);
                let pending = &observation["projection"]["ward_payments"]["pending"];
                assert_eq!(pending["ward_source"], source);
                assert_eq!(pending["payer"], "p1");
                assert_eq!(pending["cost"], cost);
                let index = pending["targeting_stack_index"].as_u64().unwrap() as usize;
                let row = &observation["projection"]["stack"][index];
                assert_eq!(row["source"]["arena_id"], bolt.0);
                assert_eq!(name_of(&row["source"]), Some("Lightning Bolt"));
                let values: Vec<&Value> = actions
                    .iter()
                    .map(|action| &action["semantic"]["value"])
                    .collect();
                assert_eq!(values, [&json!(false), &json!(true)]);
                assert!(actions.iter().all(|action| {
                    action["semantic"]["action_kind"] == "choose_effect_boolean"
                        && action["semantic"]["actor"] == "p1"
                }));
                let life = state.players[1].life;
                let mana: u8 = state.players[1].mana_pool.iter().sum();
                act(&mut state, Action::ChooseEffectBoolean(pay));
                run_until(&mut state, |state, decision| {
                    matches!(decision, Decision::CastSpellOrPass { .. }) && state.stack.is_empty()
                });
                assert_eq!(state.objects.get(bolt).zone, Zone::Graveyard);
                let damaged = state.objects.get(warded).damage == 3
                    || state.objects.get(warded).zone != Zone::Battlefield;
                assert_eq!(damaged, pay, "{warded_name} pay={pay}: the Bolt resolved");
                let paid_mana = mana - state.players[1].mana_pool.iter().sum::<u8>();
                let paid_life = life - state.players[1].life;
                match (cost["kind"].as_str().unwrap(), pay) {
                    ("generic", true) => assert_eq!((paid_mana, paid_life), (4, 0)),
                    ("life", true) => assert_eq!((paid_mana, paid_life), (0, 3)),
                    _ => assert_eq!((paid_mana, paid_life), (0, 0)),
                }
            }
        }
    }

    /// Review finding 5: Counterspell removes the Bolt before the Witch's
    /// Ward trigger resolves. Today the trigger reports no payment and
    /// resolves doing nothing: no payment choice and no halt.
    #[test]
    fn ward_trigger_whose_targeter_was_countered_resolves_without_a_choice() {
        let mut state = game();
        let witch = put(&mut state, P0, "Sedgemoor Witch", Zone::Battlefield);
        let bolt = bolt_at(&mut state, witch);
        let counterspell = put(&mut state, P0, "Counterspell", Zone::Hand);
        pool(&mut state, P0, &[ManaColor::U, ManaColor::U], 0);
        act(&mut state, Action::CastSpell(counterspell));
        match next(&mut state) {
            Decision::ChooseTargets { legal_targets, .. } => {
                assert!(legal_targets.contains(&Target::Object(bolt)));
                act(&mut state, Action::ChooseTarget(Target::Object(bolt)));
            }
            other => panic!("expected Counterspell's target, got {other:?}"),
        }
        // Counterspell resolves; the Ward trigger waits with no live targeter.
        let decision = run_until(&mut state, |state, _| state.stack.len() == 1);
        assert!(matches!(decision, Decision::CastSpellOrPass { .. }));
        assert_eq!(state.objects.get(bolt).zone, Zone::Graveyard);
        let (observation, _) = public_view(&state);
        assert!(observation["projection"]["ward_payments"].is_null());
        let life = state.players[1].life;
        run_until(&mut state, |state, decision| {
            assert!(!is_ward_boolean(decision), "no payment choice is offered");
            matches!(decision, Decision::CastSpellOrPass { .. }) && state.stack.is_empty()
        });
        assert_eq!(state.players[1].life, life);
        assert_eq!(state.objects.get(witch).zone, Zone::Battlefield);
    }

    /// Review finding 4: Phyrexian Metamorph copying Kappa Cannoneer leaves
    /// the battlefield while the copy's Ward trigger waits. It stops being a
    /// copy as it leaves, and the Ward trigger still resolves (113.7a).
    #[test]
    fn ward_of_a_copy_that_left_the_battlefield_still_resolves() {
        let mut state = game();
        let kappa = put(&mut state, P0, "Kappa Cannoneer", Zone::Battlefield);
        let metamorph = put(&mut state, P0, "Phyrexian Metamorph", Zone::Hand);
        pool(&mut state, P0, &[ManaColor::U], 3);
        act(&mut state, Action::CastSpell(metamorph));
        for _ in 0..40 {
            match next(&mut state) {
                Decision::ChooseEffectTargets { legal_targets, .. }
                    if legal_targets.contains(&Target::Object(kappa)) =>
                {
                    act(
                        &mut state,
                        Action::ChooseEffectTarget(Target::Object(kappa)),
                    )
                }
                Decision::ChooseEffectTargets {
                    can_finish: true, ..
                } => act(&mut state, Action::FinishEffectSelection),
                Decision::ChooseCastMode { options, .. } => {
                    act(&mut state, Action::ChooseCastMode(options[0]))
                }
                Decision::OrderTriggers { pending, .. } => act(
                    &mut state,
                    Action::OrderTriggers((0..pending.len()).collect()),
                ),
                Decision::CastSpellOrPass { .. }
                    if state.stack.is_empty()
                        && state.objects.get(metamorph).zone == Zone::Battlefield =>
                {
                    break
                }
                Decision::CastSpellOrPass { .. } => act(&mut state, Action::Pass),
                other => panic!("Metamorph: {other:?}"),
            }
        }
        assert_eq!(state.objects.get(metamorph).card_def, id("Kappa Cannoneer"));
        let bolt = bolt_at(&mut state, metamorph);
        propose_and_commit(
            &mut state,
            ProposedEvent::zone_change(metamorph, Zone::Hand),
        );
        assert_eq!(
            state.objects.get(metamorph).card_def,
            id("Phyrexian Metamorph")
        );
        public_view(&state);
        pool(&mut state, P1, &[], 4);
        run_until(&mut state, |_, decision| is_ward_boolean(decision));
        let (observation, _) = public_view(&state);
        assert_eq!(
            observation["projection"]["ward_payments"]["pending"]["cost"],
            json!({"kind": "generic", "amount": 4})
        );
        act(&mut state, Action::ChooseEffectBoolean(false));
        run_until(&mut state, |state, decision| {
            matches!(decision, Decision::CastSpellOrPass { .. }) && state.stack.is_empty()
        });
        assert_eq!(state.objects.get(bolt).zone, Zone::Graveyard, "countered");
    }

    /// Review finding 4: Talon Gates of Madara phases Kappa Cannoneer out
    /// while its Ward trigger waits. Phasing out is not leaving the
    /// battlefield (702.26d) and the trigger still resolves (113.7a).
    #[test]
    fn ward_of_a_phased_out_source_still_resolves() {
        let mut state = game();
        let kappa = put(&mut state, P0, "Kappa Cannoneer", Zone::Battlefield);
        let bolt = bolt_at(&mut state, kappa);
        let gates = put(&mut state, P0, "Talon Gates of Madara", Zone::Hand);
        pool(&mut state, P0, &[], 4);
        act(&mut state, Action::ActivateAbility(gates, 0));
        for _ in 0..40 {
            match next(&mut state) {
                Decision::ChooseTargets { legal_targets, .. } => {
                    assert!(legal_targets.contains(&Target::Object(kappa)));
                    act(&mut state, Action::ChooseTarget(Target::Object(kappa)));
                }
                Decision::OrderTriggers { pending, .. } => act(
                    &mut state,
                    Action::OrderTriggers((0..pending.len()).collect()),
                ),
                Decision::CastSpellOrPass { .. }
                    if state.objects.get(kappa).zone == Zone::Command && state.stack.len() == 2 =>
                {
                    break
                }
                Decision::CastSpellOrPass { .. } => act(&mut state, Action::Pass),
                other => panic!("phasing: {other:?}"),
            }
        }
        assert_eq!(state.objects.get(kappa).zone, Zone::Command, "phased out");
        pool(&mut state, P1, &[], 4);
        run_until(&mut state, |_, decision| is_ward_boolean(decision));
        public_view(&state);
        act(&mut state, Action::ChooseEffectBoolean(false));
        run_until(&mut state, |state, decision| {
            matches!(decision, Decision::CastSpellOrPass { .. }) && state.stack.is_empty()
        });
        assert_eq!(state.objects.get(bolt).zone, Zone::Graveyard, "countered");
    }

    /// What happens to Hexing Squelcher while the ward it gave waits.
    #[derive(Clone, Copy, Debug, PartialEq)]
    enum Grantor {
        /// A second Lightning Bolt kills it.
        Dies,
        /// It stays, but Dress Down takes its abilities.
        LosesAbilities,
        /// It dies, and its controller has another one.
        LeavesASecond,
    }

    /// `payer`'s Lightning Bolt targets Llanowar Elves, which has ward from
    /// Hexing Squelcher. The ward triggers wait above the Bolt, and `payer`
    /// has priority.
    #[derive(Clone)]
    struct SquelcherWard {
        state: GameState,
        payer: PlayerId,
        elves: ObjectId,
        bolt: ObjectId,
        squelcher: ObjectId,
        triggers: Vec<StackItem>,
    }

    /// Takes `action` in the game and in a JSON reload of it. Both must offer
    /// the same decisions and reach the same state.
    fn act_and_reload(state: &mut GameState, action: Action) {
        let before = next(state);
        let mut reloaded: GameState =
            serde_json::from_slice(&serde_json::to_vec(state).unwrap()).unwrap();
        assert_eq!(next(&mut reloaded), before);
        act(state, action.clone());
        act(&mut reloaded, action);
        assert_eq!(next(&mut reloaded), next(state));
        assert_eq!(*state, reloaded);
    }

    /// Passes, orders triggers and gives `pay` to every ward payment until
    /// `stop` holds. Returns how many payments were asked for.
    fn play_until(state: &mut GameState, pay: bool, stop: impl Fn(&GameState) -> bool) -> usize {
        let mut asked = 0;
        for _ in 0..60 {
            let decision = next(state);
            if stop(state) && matches!(decision, Decision::CastSpellOrPass { .. }) {
                return asked;
            }
            let action = match &decision {
                Decision::CastSpellOrPass { .. } => Action::Pass,
                Decision::OrderTriggers { pending, .. } => {
                    Action::OrderTriggers((0..pending.len()).collect())
                }
                boolean if is_ward_boolean(boolean) => {
                    asked += 1;
                    Action::ChooseEffectBoolean(pay)
                }
                other => panic!("unexpected decision: {other:?}"),
            };
            act_and_reload(state, action);
        }
        panic!("never reached the expected position");
    }

    /// `player` casts `name` at their next priority, and it resolves with
    /// `picks` as its targets and choices, in order.
    fn resolve(
        state: &mut GameState,
        player: PlayerId,
        name: &str,
        colorless: u8,
        picks: &[ObjectId],
    ) {
        run_until(state, priority_for(player));
        let spell = put(state, player, name, Zone::Hand);
        pool(state, player, &[ManaColor::U], colorless);
        act_and_reload(state, Action::CastSpell(spell));
        let mut picks = picks.iter().map(|&pick| Target::Object(pick));
        for _ in 0..20 {
            let decision = next(state);
            let resolved = state.objects.get(spell).zone != Zone::Stack;
            let action = match decision {
                Decision::CastSpellOrPass { .. } if resolved => {
                    assert_eq!(picks.next(), None, "{name} never asked");
                    return;
                }
                Decision::CastSpellOrPass { .. } => Action::Pass,
                Decision::ChooseTargets { .. } => Action::ChooseTarget(picks.next().unwrap()),
                Decision::ChooseEffectTargets { .. } => {
                    Action::ChooseEffectTarget(picks.next().unwrap())
                }
                other => panic!("{name}: {other:?}"),
            };
            act_and_reload(state, action);
        }
        panic!("{name} never resolved");
    }

    impl SquelcherWard {
        fn new(payer: PlayerId, squelchers: usize) -> Self {
            let mut state = game();
            state.active_player = payer;
            state.priority_player = payer;
            let owner = payer.opponent();
            let squelcher = put(&mut state, owner, "Hexing Squelcher", Zone::Battlefield);
            for _ in 1..squelchers {
                put(&mut state, owner, "Hexing Squelcher", Zone::Battlefield);
            }
            let elves = put(&mut state, owner, "Llanowar Elves", Zone::Battlefield);
            Self::bolt_elves(state, payer, squelcher, elves, squelchers)
        }

        /// `payer` casts Lightning Bolt at `elves`, and `wards` triggers wait.
        fn bolt_elves(
            state: GameState,
            payer: PlayerId,
            squelcher: ObjectId,
            elves: ObjectId,
            wards: usize,
        ) -> Self {
            let mut ward = Self {
                state,
                payer,
                elves,
                bolt: elves,
                squelcher,
                triggers: Vec::new(),
            };
            ward.bolt = ward.cast("Lightning Bolt", &[ManaColor::R], 0, Some(elves));
            // Orders two triggers, if there are two.
            assert_eq!(play_until(&mut ward.state, false, |_| true), 0);
            assert_eq!(ward.state.priority_player, payer);
            assert_eq!(ward.state.stack[0].source, ward.bolt);
            ward.triggers = ward.state.stack[1..].to_vec();
            assert_eq!(ward.triggers.len(), wards, "one per Squelcher");
            for trigger in &ward.triggers {
                assert_eq!(trigger.kind, StackItemKind::TriggeredAbility);
                let from = (trigger.source, trigger.controller);
                assert_eq!(from, (elves, payer.opponent()));
            }
            ward
        }

        fn cast(
            &mut self,
            name: &str,
            colored: &[ManaColor],
            colorless: u8,
            target: Option<ObjectId>,
        ) -> ObjectId {
            let spell = put(&mut self.state, self.payer, name, Zone::Hand);
            pool(&mut self.state, self.payer, colored, colorless);
            act_and_reload(&mut self.state, Action::CastSpell(spell));
            if let Some(target) = target {
                act_and_reload(
                    &mut self.state,
                    Action::ChooseTarget(Target::Object(target)),
                );
            }
            spell
        }

        /// Hexing Squelcher stops granting ward, and the triggers still wait.
        fn after(payer: PlayerId, grantor: Grantor) -> Self {
            let second = grantor == Grantor::LeavesASecond;
            let mut ward = Self::new(payer, if second { 2 } else { 1 });
            let answer = if grantor == Grantor::LosesAbilities {
                ward.cast("Dress Down", &[ManaColor::U], 1, None)
            } else {
                let squelcher = ward.squelcher;
                ward.cast("Lightning Bolt", &[ManaColor::R], 0, Some(squelcher))
            };
            // Squelcher has its own ward, and one more from another Squelcher.
            let asked = play_until(&mut ward.state, true, |state| {
                state.stack.iter().all(|item| item.source != answer)
            });
            let (zone, wards) = match grantor {
                Grantor::Dies => (Zone::Graveyard, 1),
                Grantor::LosesAbilities => (Zone::Battlefield, 0),
                Grantor::LeavesASecond => (Zone::Graveyard, 2),
            };
            assert_eq!(asked, wards);
            assert_eq!(ward.state.objects.get(ward.squelcher).zone, zone);
            assert_eq!(ward.life(), 20 - 2 * wards as i32);
            assert_eq!(ward.state.priority_player, payer);
            ward.assert_waiting();
            ward
        }

        /// The ward payment, after the creature's owner answered with Snap on
        /// it and then Brainstorm. They put back an Island and, as only they
        /// know, either the creature or another Island.
        fn after_brainstorm(&self, creature_put_back: bool) -> GameState {
            let mut ward = self.clone();
            let owner = ward.payer.opponent();
            let zone = |ward: &Self| ward.state.objects.get(ward.elves).zone;
            resolve(&mut ward.state, owner, "Snap", 1, &[self.elves]);
            assert_eq!(zone(&ward), Zone::Hand);
            let library = &ward.state.players[owner.index()].library;
            let (first, second) = (library[0], library[1]);
            let (last, expected) = if creature_put_back {
                (self.elves, Zone::Library)
            } else {
                (second, Zone::Hand)
            };
            resolve(&mut ward.state, owner, "Brainstorm", 0, &[first, last]);
            assert_eq!(zone(&ward), expected);
            run_until(&mut ward.state, |_, decision| {
                matches!(
                    decision,
                    Decision::ChooseEffectBoolean { .. } | Decision::ChooseEffectTargets { .. }
                )
            });
            ward.state
        }

        fn life(&self) -> i32 {
            self.state.players[self.payer.index()].life
        }

        /// The Bolt and the same ward triggers are on the stack.
        fn assert_waiting(&self) {
            let row = |item: &StackItem| {
                let id = item.v4.stack_item_id;
                (id, item.source, item.controller, item.inline_effect.clone())
            };
            let [bolt, triggers @ ..] = self.state.stack.as_slice() else {
                panic!("the Bolt left the stack");
            };
            assert_eq!(bolt.source, self.bolt);
            assert!(triggers.iter().map(row).eq(self.triggers.iter().map(row)));
        }

        /// `viewer` has priority and sees every waiting payment, in the
        /// schema 5 observation and in the V8 one. The surface asks for each
        /// pass, so neither observation can be of a later position.
        fn assert_payments_shown(&self, viewer: PlayerId) {
            let payer = if self.payer == P0 { "p0" } else { "p1" };
            let mut state = self.state.clone();
            let mut surface = PolicySurfaceV5::new_with_engine_priority_v1();
            let decision = surface.next_decision(&mut state).unwrap();
            assert_eq!(decision.actor(&state), Some(viewer));
            assert_eq!(state.stack, self.state.stack, "nothing has resolved");

            let v5 =
                mtg_kernel::rl::observe_policy_v5(&state, &surface, viewer, 0, 0, 0, 1).unwrap();
            let observation = serde_json::to_value(&v5).unwrap();
            let payments = &observation["projection"]["ward_payments"];
            assert!(payments["pending"].is_null(), "{payments}");
            let expected: Vec<Value> = (1..=self.triggers.len())
                .map(|index| {
                    json!({"trigger_stack_index": index, "payment": {
                        "ward_source": card_stable(&self.state, self.elves),
                        "targeting_stack_index": 0,
                        "payer": payer,
                        "cost": {"kind": "life", "amount": 2}}})
                })
                .collect();
            assert_eq!(payments["queued"], json!(expected));

            let v8 =
                mtg_kernel::rl::observe_policy_v8(&state, &surface, viewer, 0, 0, 0, 1).unwrap();
            let seat = mtg_kernel::rl::PlayerSeatV1::from(self.payer);
            let queued: Vec<_> = v8
                .extensions
                .queued_ward_life_payments
                .iter()
                .map(|row| {
                    let payment = &row.payment;
                    assert_eq!(payment.payer, seat);
                    (
                        row.stack_index as usize,
                        payment.targeting_stack_index,
                        payment.life,
                    )
                })
                .collect();
            let expected: Vec<_> = (1..=self.triggers.len())
                .map(|index| (index, 0, 2))
                .collect();
            assert_eq!(queued, expected);
        }

        /// The payer has priority and sees the payments. The payer passes,
        /// and the other player sees the same ones.
        fn assert_both_players_see_payments(&mut self) {
            self.assert_payments_shown(self.payer);
            act_and_reload(&mut self.state, Action::Pass);
            self.assert_payments_shown(self.payer.opponent());
        }
    }

    /// Every waiting ward asks for its payment. Paying lets the Bolt kill the
    /// Elves, and declining counters it.
    fn check_payments(mut ward: SquelcherWard, pay: bool, at: &str) {
        let life = ward.life();
        let wards = ward.triggers.len();
        let asked = play_until(&mut ward.state, pay, |state| state.stack.is_empty());
        // Declining counters the Bolt, so nothing asks a second time.
        assert_eq!(asked, if pay { wards } else { 1 }, "{at}");
        let paid = if pay { 2 * wards as i32 } else { 0 };
        assert_eq!(ward.life(), life - paid, "{at}");
        let bolt = ward.state.objects.get(ward.bolt).zone;
        assert_eq!(bolt, Zone::Graveyard, "{at}");
        let elves = if pay {
            Zone::Graveyard
        } else {
            Zone::Battlefield
        };
        assert_eq!(ward.state.objects.get(ward.elves).zone, elves, "{at}");
    }

    /// An ability on the stack doesn't depend on what granted it (113.7a):
    /// the ward asks for its payment after Hexing Squelcher is gone.
    fn check_squelcher_ward(grantor: Grantor) {
        for payer in [P0, P1] {
            for pay in [true, false] {
                let at = format!("{grantor:?}, {payer:?}, pay {pay}");
                check_payments(SquelcherWard::after(payer, grantor), pay, &at);
            }
        }
    }

    /// `payer`'s answers as each public function records them, with their
    /// stable IDs.
    fn payment_records(state: &GameState, payer: PlayerId) -> Vec<Value> {
        let mut state = state.clone();
        let mut surface = PolicySurfaceV5::new_with_engine_priority_v1();
        let decision = surface.next_decision(&mut state).unwrap();
        assert_eq!(decision.actor(&state), Some(payer));
        let PolicyDecisionV5::Surface(shown) = &decision else {
            panic!("expected the ward payment, got {decision:?}");
        };
        let offered =
            mtg_kernel::rl::policy_legal_action_candidates_v5(&decision, &surface, &state).unwrap();
        let original = mtg_kernel::rl::legal_action_candidates_v5(&decision, &state).unwrap();
        let oldest = mtg_kernel::rl::legal_action_candidates_v1(shown, &state).unwrap();
        let mut records: Vec<Value> = offered
            .iter()
            .chain(&original)
            .map(|candidate| serde_json::to_value(&candidate.record).unwrap())
            .collect();
        records.extend(
            oldest
                .iter()
                .map(|candidate| serde_json::to_value(&candidate.record).unwrap()),
        );
        records
    }

    type HumanView = Result<HumanVariableCastDecisionV1, HumanDecisionErrorV1>;

    /// The variable-cast session at the same decision: its observation, its
    /// answers, and what it shows a human `payer`. The binding is left out,
    /// because no two sessions share one.
    fn session_view(state: &GameState, payer: PlayerId) -> (Value, Vec<Value>, HumanView) {
        let session = VariableCastSessionV1::from_state(1604, state.clone()).unwrap();
        let shown = session.current().unwrap();
        let answers = shown
            .actions
            .iter()
            .map(|action| serde_json::to_value(action).unwrap())
            .collect();
        let human = HumanVariableCastSessionV1::new(session, payer.into()).current();
        let observation = serde_json::to_value(&shown.observation).unwrap();
        (observation, answers, human)
    }

    /// `payer` has the same decision in both `states`, which differ in where
    /// the creature is. Every record of the answers names it as `shown`. With
    /// `label`, a human gets a text for each answer, and it contains `label`.
    fn check_same_answers(
        states: &[GameState; 2],
        payer: PlayerId,
        shown: &Value,
        label: Option<&str>,
        at: &str,
    ) {
        let [put_back, kept] = states.each_ref().map(|state| {
            let reloaded: GameState =
                serde_json::from_slice(&serde_json::to_vec(state).unwrap()).unwrap();
            let records = payment_records(state, payer);
            assert_eq!(payment_records(&reloaded, payer), records, "{at}");
            let session = session_view(state, payer);
            assert_eq!(session_view(&reloaded, payer), session, "{at}");
            (records, session)
        });
        assert_eq!(put_back, kept, "{at}");
        let (records, (_, answers, human)) = put_back;
        // Two answers or more, from each of the three functions.
        assert!(records.len() >= 6, "{at}: {records:?}");
        for record in &records {
            assert_eq!(&record["semantic"]["source"], shown, "{at}");
        }
        assert!(answers.len() >= 2, "{at}: {answers:?}");
        for answer in &answers {
            assert_eq!(&answer["semantic"]["action"]["source"], shown, "{at}");
        }
        if let Some(label) = label {
            let labels: Vec<String> = human
                .unwrap_or_else(|error| panic!("{at}: {error:?}"))
                .actions
                .into_iter()
                .map(|action| action.label)
                .collect();
            assert_eq!(labels.len(), answers.len(), "{at}: {labels:?}");
            assert!(
                labels.iter().all(|text| text.contains(label)),
                "{at}: {labels:?}"
            );
        }
    }

    /// The payer can't learn from their own answers where the creature is.
    /// Each answer names it as it was when the ward triggered.
    fn check_answers_hide_the_creature(mut ward: SquelcherWard, name: &str) {
        let shown = card_stable(&ward.state, ward.elves);
        assert_eq!(shown["zone"], json!(Zone::Battlefield));
        // The human view has no text for a back face's life payment.
        let human_can_answer = !matches!(
            ward.triggers[0].inline_effect,
            Some(EffectOp::CounterUnlessPaysLife { .. })
        );
        let creature = format!("{name} [");
        let label = human_can_answer.then_some(creature.as_str());
        for public_shroud in [true, false] {
            let at = format!("{name}, {:?}, public shroud {public_shroud}", ward.payer);
            ward.state.public_shroud_v1 = public_shroud;
            let states = [true, false].map(|put_back| ward.after_brainstorm(put_back));
            check_same_answers(&states, ward.payer, &shown, label, &at);
        }
    }

    /// The Unagi of Kyoshi Island has a ward of its own, paid with waterbend,
    /// below the one from Hexing Squelcher. After the life payment, its two
    /// options and the taps that pay for it hide the creature as well.
    /// `popular_` in the name selects this test in the CI job that has the
    /// card.
    #[cfg(feature = "popular-202612-fixtures")]
    #[test]
    fn issue1604_popular_a_second_ward_payment_hides_where_the_creature_went() {
        for payer in [P0, P1] {
            let owner = payer.opponent();
            let mut state = game();
            state.active_player = payer;
            state.priority_player = payer;
            let squelcher = put(&mut state, owner, "Hexing Squelcher", Zone::Battlefield);
            let unagi = put(
                &mut state,
                owner,
                "The Unagi of Kyoshi Island",
                Zone::Battlefield,
            );
            // One creature to tap for waterbend.
            put(&mut state, payer, "Llanowar Elves", Zone::Battlefield);
            let mut ward = SquelcherWard {
                state,
                payer,
                elves: unagi,
                bolt: unagi,
                squelcher,
                triggers: Vec::new(),
            };
            let red = [ManaColor::R];
            ward.bolt = ward.cast("Lightning Bolt", &red, 0, Some(unagi));
            let Decision::OrderTriggers { pending, .. } = next(&mut ward.state) else {
                panic!("two ward triggers to order");
            };
            assert_eq!(pending.len(), 2);
            let is_life = |effect: &EffectOp| {
                matches!(effect, EffectOp::CounterUnlessPaysLifeWithChoice { .. })
            };
            let mut order = vec![0, 1];
            order.sort_by_key(|&index: &usize| is_life(&pending[index].effect));
            act_and_reload(&mut ward.state, Action::OrderTriggers(order));
            let waiting: Vec<bool> = ward.state.stack[1..]
                .iter()
                .map(|item| item.inline_effect.as_ref().is_some_and(is_life))
                .collect();
            assert_eq!(waiting, [false, true], "the life ward is on top");

            // Squelcher has its own ward.
            let answer = ward.cast("Lightning Bolt", &red, 0, Some(squelcher));
            let asked = play_until(&mut ward.state, true, |state| {
                state.stack.iter().all(|item| item.source != answer)
            });
            assert_eq!(asked, 1);
            assert_eq!(ward.state.objects.get(squelcher).zone, Zone::Graveyard);
            assert_eq!(ward.state.stack.len(), 3, "the Bolt and both wards");
            pool(&mut ward.state, payer, &[], 4);

            let shown = card_stable(&ward.state, unagi);
            for public_shroud in [true, false] {
                let at = |step| format!("{step}, {payer:?}, public shroud {public_shroud}");
                ward.state.public_shroud_v1 = public_shroud;
                let mut states = [true, false].map(|put_back| ward.after_brainstorm(put_back));
                // The human view has no text for the waterbend options, so the
                // labels are only compared here.
                check_same_answers(&states, payer, &shown, None, &at("life"));
                for state in &mut states {
                    act(state, Action::ChooseEffectBoolean(true));
                    run_until(state, |_, decision| {
                        matches!(decision, Decision::ChooseEffectOption { .. })
                    });
                }
                check_same_answers(&states, payer, &shown, None, &at("waterbend"));
                for state in &mut states {
                    act(state, Action::ChooseEffectOption(1));
                    let decision = next(state);
                    assert!(
                        matches!(decision, Decision::ChooseEffectTargets { .. }),
                        "{decision:?}"
                    );
                }
                check_same_answers(&states, payer, &shown, None, &at("taps"));
            }
        }
    }

    /// Resolves the stack, choosing `picks` in order when asked for a target.
    fn settle_with(state: &mut GameState, picks: &[ObjectId]) {
        let mut picks = picks.iter().map(|&pick| Target::Object(pick));
        for _ in 0..60 {
            let action = match next(state) {
                Decision::CastSpellOrPass { .. } if state.stack.is_empty() => {
                    assert_eq!(picks.next(), None, "a choice was never asked");
                    return;
                }
                Decision::CastSpellOrPass { .. } => Action::Pass,
                Decision::OrderTriggers { pending, .. } => {
                    Action::OrderTriggers((0..pending.len()).collect())
                }
                Decision::ChooseTargets { .. } => Action::ChooseTarget(picks.next().unwrap()),
                Decision::ChooseEffectTargets { .. } => {
                    Action::ChooseEffectTarget(picks.next().unwrap())
                }
                other => panic!("unexpected decision: {other:?}"),
            };
            act(state, action);
        }
        panic!("the stack never emptied");
    }

    /// Phyrexian Metamorph copies the only Squelcher. Assimilation Aegis then
    /// turns that Squelcher into Llanowar Elves, so only Metamorph gives ward,
    /// and it dies while the ward waits. No object is a Squelcher any more.
    #[test]
    fn issue1604_ward_from_a_metamorph_resolves_after_its_squelcher_was_covered() {
        let printing = |state: &GameState, object: ObjectId| state.objects.get(object).card_def;
        for payer in [P0, P1] {
            for pay in [true, false] {
                let at = format!("{payer:?}, pay {pay}");
                let owner = payer.opponent();
                let mut state = game();
                state.active_player = owner;
                state.priority_player = owner;
                let original = put(&mut state, owner, "Hexing Squelcher", Zone::Battlefield);
                let elves = put(&mut state, owner, "Llanowar Elves", Zone::Battlefield);
                let model = put(&mut state, payer, "Llanowar Elves", Zone::Battlefield);

                let metamorph = put(&mut state, owner, "Phyrexian Metamorph", Zone::Hand);
                pool(&mut state, owner, &[ManaColor::U], 3);
                act(&mut state, Action::CastSpell(metamorph));
                settle_with(&mut state, &[original]);
                assert_eq!(printing(&state, metamorph), id("Hexing Squelcher"));

                let aegis = put(&mut state, owner, "Assimilation Aegis", Zone::Hand);
                pool(&mut state, owner, &[ManaColor::W, ManaColor::U], 1);
                act(&mut state, Action::CastSpell(aegis));
                settle_with(&mut state, &[model]);
                assert_eq!(state.objects.get(model).zone, Zone::Exile);
                pool(&mut state, owner, &[ManaColor::W; 2], 0);
                act(&mut state, Action::ActivateAbility(aegis, 0));
                settle_with(&mut state, &[original]);
                assert_eq!(printing(&state, original), id("Llanowar Elves"));

                act(&mut state, Action::Pass);
                let mut ward = SquelcherWard::bolt_elves(state, payer, metamorph, elves, 1);
                let answer = ward.cast("Lightning Bolt", &[ManaColor::R], 0, Some(metamorph));
                // As a Squelcher, Metamorph has the printed ward.
                let asked = play_until(&mut ward.state, true, |state| {
                    state.stack.iter().all(|item| item.source != answer)
                });
                assert_eq!(asked, 1, "{at}");
                assert_eq!(
                    ward.state.objects.get(metamorph).zone,
                    Zone::Graveyard,
                    "{at}"
                );
                let squelcher = id("Hexing Squelcher");
                for (object, live) in ward.state.objects.iter() {
                    assert_ne!(live.card_def, squelcher, "{at}: {object:?}");
                }
                ward.assert_waiting();
                check_payments(ward, pay, &at);
            }
        }
    }

    /// An edited save in which no card ever was a Hexing Squelcher: the ward
    /// can't be real, and the game stops. One Squelcher card anywhere is
    /// enough for this check, even in the other player's hand.
    #[test]
    fn issue1604_a_ward_is_refused_in_a_game_without_any_squelcher() {
        for payer in [P0, P1] {
            for held in [false, true] {
                let ward = SquelcherWard::after(payer, Grantor::Dies);
                let mut state = ward.state.clone();
                let other = id("Llanowar Elves");
                let edited = state.objects.get_mut(ward.squelcher);
                edited.card_def = other;
                edited.name = CARD_DEFS[usize::from(other)].object_name.into();
                edited.v4 = ObjectStateV4::from_card_def(other);
                if held {
                    put(&mut state, payer, "Hexing Squelcher", Zone::Hand);
                }
                for _ in 0..2 {
                    engine::advance_until_decision(&mut state);
                    engine::step(&mut state, Action::Pass).unwrap();
                }
                let decision = engine::advance_until_decision(&mut state);
                if held {
                    assert!(is_ward_boolean(&decision), "{decision:?}");
                } else {
                    assert!(matches!(decision, Decision::Halted { .. }), "{decision:?}");
                }
            }
        }
    }

    #[test]
    fn issue1604_ward_resolves_after_hexing_squelcher_died() {
        check_squelcher_ward(Grantor::Dies);
    }

    #[test]
    fn issue1604_ward_resolves_after_hexing_squelcher_lost_its_abilities() {
        check_squelcher_ward(Grantor::LosesAbilities);
    }

    #[test]
    fn issue1604_wards_resolve_while_a_second_squelcher_stays() {
        check_squelcher_ward(Grantor::LeavesASecond);
    }

    #[test]
    fn issue1604_both_players_see_the_waiting_ward_payment() {
        for payer in [P0, P1] {
            for grantor in [
                Grantor::Dies,
                Grantor::LosesAbilities,
                Grantor::LeavesASecond,
            ] {
                SquelcherWard::after(payer, grantor).assert_both_players_see_payments();
            }
        }
    }

    /// Hexing Squelcher goes back to its owner's hand or library, so only its
    /// owner may know where it is. Both players still see the payment.
    #[test]
    fn issue1604_ward_resolves_after_hexing_squelcher_went_to_a_hidden_zone() {
        for payer in [P0, P1] {
            for zone in [Zone::Hand, Zone::Library] {
                for pay in [true, false] {
                    let at = format!("{zone:?}, {payer:?}, pay {pay}");
                    let mut ward = SquelcherWard::new(payer, 1);
                    propose_and_commit(
                        &mut ward.state,
                        ProposedEvent::zone_change(ward.squelcher, zone),
                    );
                    assert_eq!(ward.state.objects.get(ward.squelcher).zone, zone);
                    ward.assert_waiting();
                    ward.assert_both_players_see_payments();
                    check_payments(ward, pay, &at);
                }
            }
        }
    }

    /// The Elves leave as well. The ward is still theirs, from when they were
    /// on the battlefield.
    #[test]
    fn issue1604_ward_resolves_after_its_creature_left_too() {
        for payer in [P0, P1] {
            let mut ward = SquelcherWard::after(payer, Grantor::Dies);
            let elves = card_stable(&ward.state, ward.elves);
            propose_and_commit(
                &mut ward.state,
                ProposedEvent::zone_change(ward.elves, Zone::Hand),
            );
            run_until(&mut ward.state, |_, decision| is_ward_boolean(decision));
            let (observation, actions) = public_view(&ward.state);
            let pending = &observation["projection"]["ward_payments"]["pending"];
            assert_eq!(pending["ward_source"], elves);
            assert_eq!(pending["cost"], json!({"kind": "life", "amount": 2}));
            assert_eq!(actions.len(), 2, "pay or decline");
            let life = ward.life();
            assert_eq!(
                play_until(&mut ward.state, false, |state| state.stack.is_empty()),
                1
            );
            assert_eq!(ward.life(), life);
            assert_eq!(ward.state.objects.get(ward.bolt).zone, Zone::Graveyard);
        }
    }

    #[test]
    fn issue1604_payment_after_the_squelcher_died_hides_where_the_creature_went() {
        for payer in [P0, P1] {
            let ward = SquelcherWard::after(payer, Grantor::Dies);
            check_answers_hide_the_creature(ward, "Llanowar Elves");
        }
    }

    /// The same for the ward `name` prints. `night` turns a daybound creature
    /// to its back face. The payer can pay every cost.
    fn check_printed_ward(name: &str, night: bool, is_cost: fn(&EffectOp) -> bool) {
        for payer in [P0, P1] {
            let mut state = game();
            state.active_player = payer;
            state.priority_player = payer;
            if night {
                state.day_night_v1 = Some(DayNightV1::Night);
            }
            let creature = put(&mut state, payer.opponent(), name, Zone::Battlefield);
            pool(&mut state, payer, &[], 4);
            put(&mut state, payer, "Island", Zone::Hand);
            put(&mut state, payer, "Myr Enforcer", Zone::Graveyard);
            mtg_kernel::trigger::sba_fixed_point(&mut state);
            let ward = SquelcherWard::bolt_elves(state, payer, creature, creature, 1);
            let face = ward.state.objects.get(creature).v4.face_index;
            assert_eq!(face, u8::from(night), "{name}");
            let effect = ward.triggers[0].inline_effect.as_ref();
            assert!(effect.is_some_and(is_cost), "{name}: {effect:?}");
            check_answers_hide_the_creature(ward, name);
        }
    }

    #[test]
    fn issue1604_a_mana_ward_payment_hides_where_the_creature_went() {
        check_printed_ward("Kappa Cannoneer", false, |effect| {
            matches!(effect, EffectOp::CounterUnlessPaysGeneric { .. })
        });
    }

    #[test]
    fn issue1604_a_life_ward_payment_hides_where_the_creature_went() {
        check_printed_ward("Sedgemoor Witch", false, |effect| {
            matches!(effect, EffectOp::CounterUnlessPaysLifeWithChoice { .. })
        });
    }

    #[test]
    fn issue1604_a_discard_ward_payment_hides_where_the_creature_went() {
        check_printed_ward("Graveyard Trespasser", false, |effect| {
            matches!(effect, EffectOp::CounterUnlessDiscardsCard { .. })
        });
    }

    #[test]
    fn issue1604_an_evidence_ward_payment_hides_where_the_creature_went() {
        check_printed_ward("Axebane Ferox", false, |effect| {
            matches!(effect, EffectOp::CounterUnlessCollectsEvidence { .. })
        });
    }

    /// Only Brutal Cathar's back face, Moonrage Brute, has ward.
    #[test]
    fn issue1604_a_back_face_ward_payment_hides_where_the_creature_went() {
        check_printed_ward("Brutal Cathar", true, |effect| {
            matches!(effect, EffectOp::CounterUnlessPaysLife { .. })
        });
    }

    /// Only the ward that Hexing Squelcher gives is accepted. The game stops
    /// at a trigger with another amount, creature or spell, whether or not a
    /// Squelcher is on the battlefield.
    #[test]
    fn issue1604_an_altered_ward_trigger_is_still_refused() {
        type Change = fn(&mut StackTargetContractV4, &mut StackItemId, &mut u8);
        let changes: [(&str, Change); 5] = [
            ("1 life", |_, _, life| *life = 1),
            ("3 life", |_, _, life| *life = 3),
            ("a later incarnation", |target, _, _| {
                let StackTargetContractV4::Object {
                    zone_change_count, ..
                } = target
                else {
                    panic!("ward is bound to a permanent");
                };
                *zone_change_count += 1;
            }),
            ("another controller", |target, _, _| {
                let StackTargetContractV4::Object { controller, .. } = target else {
                    panic!("ward is bound to a permanent");
                };
                *controller = controller.opponent();
            }),
            ("no spell", |_, spell, _| *spell = StackItemId::default()),
        ];
        for payer in [P0, P1] {
            for ward in [
                SquelcherWard::new(payer, 1),
                SquelcherWard::after(payer, Grantor::Dies),
            ] {
                for (what, change) in changes {
                    let mut state = ward.state.clone();
                    let Some(EffectOp::CounterUnlessPaysLifeWithChoice {
                        ward_target,
                        targeting_stack_item,
                        life,
                    }) = &mut state.stack[1].inline_effect
                    else {
                        panic!("a life payment ward");
                    };
                    change(ward_target, targeting_stack_item, life);
                    for _ in 0..2 {
                        engine::advance_until_decision(&mut state);
                        engine::step(&mut state, Action::Pass).unwrap();
                    }
                    let decision = engine::advance_until_decision(&mut state);
                    assert!(
                        matches!(decision, Decision::Halted { .. }),
                        "{what}: {decision:?}"
                    );
                }
            }
        }
    }

    // ---- The spell was changed while its ward waited (#1346) ----------------------------

    /// `player` casts `changer` at `spell` and turns it to `target`.
    fn change_spell(
        state: &mut GameState,
        player: PlayerId,
        changer: &str,
        spell: ObjectId,
        target: ObjectId,
    ) {
        let colorless = if changer == "Commandeer" { 5 } else { 3 };
        // `resolve` adds the other blue mana.
        pool(state, player, &[ManaColor::U], 0);
        resolve(state, player, changer, colorless, &[spell, target]);
        let row = state.stack.iter().find(|row| row.source == spell).unwrap();
        assert_eq!(row.targets, [Target::Object(target)]);
        assert_eq!(row.controller, player);
    }

    /// The Bolt is turned from the Elves to a creature of `payer`, who did that
    /// with Misdirection, or whose opponent did it with Commandeer. The player
    /// who cast the Bolt is asked to pay (CR 702.21a). `answer` is `None` if
    /// they have too little life and aren't asked.
    fn check_changed_bolt(payer: PlayerId, changer: &str, died: bool, answer: Option<bool>) {
        let at = format!("{payer:?}, {changer}, grantor died: {died}, {answer:?}");
        let mut ward = if died {
            SquelcherWard::after(payer, Grantor::Dies)
        } else {
            SquelcherWard::new(payer, 1)
        };
        let birds = put(
            &mut ward.state,
            payer,
            "Birds of Paradise",
            Zone::Battlefield,
        );
        let stolen = changer == "Commandeer";
        let user = if stolen { payer.opponent() } else { payer };
        change_spell(&mut ward.state, user, changer, ward.bolt, birds);
        if answer.is_none() {
            ward.state.players[payer.index()].life = 1;
        }
        run_until(&mut ward.state, priority_for(payer));
        ward.assert_waiting();
        ward.assert_both_players_see_payments();

        let life = ward.life();
        let pay = answer == Some(true);
        let asked = play_until(&mut ward.state, pay, |state| state.stack.is_empty());
        assert_eq!(asked, usize::from(answer.is_some()), "{at}");
        assert_eq!(ward.life(), life - if pay { 2 } else { 0 }, "{at}");
        // The spells of Hexing Squelcher's controller can't be countered.
        let resolves = pay || (stolen && !died);
        let zone = |object| ward.state.objects.get(object).zone;
        assert_eq!(zone(birds) == Zone::Graveyard, resolves, "{at}");
        assert_eq!(zone(ward.bolt), Zone::Graveyard, "{at}");
        assert_eq!(zone(ward.elves), Zone::Battlefield, "{at}");
    }

    fn check_changed_bolts(changer: &str) {
        for payer in [P0, P1] {
            for died in [false, true] {
                for answer in [Some(true), Some(false), None] {
                    check_changed_bolt(payer, changer, died, answer);
                }
            }
        }
    }

    #[test]
    fn issue1346_ward_asks_for_its_payment_after_misdirection() {
        check_changed_bolts("Misdirection");
    }

    #[test]
    fn issue1346_ward_asks_the_first_controller_after_commandeer() {
        check_changed_bolts("Commandeer");
    }

    /// Two Vintage lists of one stored snapshot can play this. Sink into Stupor
    /// targets Patchwork Automaton (ward {2}), and its caster turns it to the
    /// other player's Sol Ring with Misdirection.
    #[test]
    fn issue1346_a_mana_ward_still_asks_for_a_misdirected_sink_into_stupor() {
        for payer in [P0, P1] {
            for answer in [Some(true), Some(false), None] {
                let at = format!("{payer:?}, {answer:?}");
                let owner = payer.opponent();
                let mut state = game();
                state.active_player = payer;
                state.priority_player = payer;
                let automaton = put(&mut state, owner, "Patchwork Automaton", Zone::Battlefield);
                let ring = put(&mut state, owner, "Sol Ring", Zone::Battlefield);
                let sink = put(&mut state, payer, "Sink into Stupor", Zone::Hand);
                pool(&mut state, payer, &[ManaColor::U; 2], 1);
                act_and_reload(&mut state, Action::CastSpell(sink));
                let aim = Action::ChooseTarget(Target::Object(automaton));
                act_and_reload(&mut state, aim);
                run_until(&mut state, priority_for(payer));
                assert_eq!(state.stack.len(), 2, "{at}: Sink and the ward");
                change_spell(&mut state, payer, "Misdirection", sink, ring);

                if answer.is_some() {
                    pool(&mut state, payer, &[], 2);
                    let mut asked = state.clone();
                    run_until(&mut asked, |_, decision| is_ward_boolean(decision));
                    let (observation, actions) = public_view(&asked);
                    let pending = &observation["projection"]["ward_payments"]["pending"];
                    let source = card_stable(&state, automaton);
                    assert_eq!(pending["ward_source"], source, "{at}");
                    let seat = ["p0", "p1"][payer.index()];
                    assert_eq!(pending["payer"], seat, "{at}");
                    let cost = json!({"kind": "generic", "amount": 2});
                    assert_eq!(pending["cost"], cost, "{at}");
                    assert_eq!(actions.len(), 2, "{at}: pay or decline");
                }
                let pay = answer == Some(true);
                let asked = play_until(&mut state, pay, |state| state.stack.is_empty());
                assert_eq!(asked, usize::from(answer.is_some()), "{at}");
                let left = state.players[payer.index()].mana_pool[ManaColor::C.pool_index()];
                assert_eq!(left, if answer == Some(false) { 2 } else { 0 }, "{at}");
                let zone = |object| state.objects.get(object).zone;
                let expected = if pay { Zone::Hand } else { Zone::Battlefield };
                assert_eq!(zone(ring), expected, "{at}");
                assert_eq!(zone(sink), Zone::Graveyard, "{at}");
                assert_eq!(zone(automaton), Zone::Battlefield, "{at}");
            }
        }
    }

    // ---- Other choices an ability asks for (#1687) ------------------------------------

    /// What the source's owner does after they returned it to their hand and
    /// cast Brainstorm. They put back an Island and, as only they know, either
    /// the source or another Island.
    #[derive(Clone, Copy, Debug)]
    enum Then {
        Nothing,
        /// They exile their hand face down and draw seven cards.
        MemoryJar,
        /// They manifest the top card of their library.
        Manifest,
    }

    /// An ability of `source` waits on the stack, and `chooser` will answer
    /// its choice. Another player owns `source`.
    struct Waiting {
        state: GameState,
        source: ObjectId,
        chooser: PlayerId,
    }

    impl Waiting {
        /// Plays on until an ability of `source` waits and a player has
        /// priority. Any target asked for is `target`.
        fn new(mut state: GameState, source: ObjectId, chooser: PlayerId, target: Target) -> Self {
            for _ in 0..60 {
                let decision = next(&mut state);
                let waits = state.stack.last().is_some_and(|item| {
                    item.source == source && item.kind == StackItemKind::TriggeredAbility
                });
                let action = match decision {
                    Decision::CastSpellOrPass { .. } if waits => {
                        return Self {
                            state,
                            source,
                            chooser,
                        }
                    }
                    Decision::CastSpellOrPass { .. } => Action::Pass,
                    Decision::ChooseTargets { .. } => Action::ChooseTarget(target),
                    Decision::DeclareAttackers { .. } => Action::DeclareAttackers(Vec::new()),
                    other => panic!("unexpected decision: {other:?}"),
                };
                act(&mut state, action);
            }
            panic!("the ability never triggered");
        }

        /// `chooser`'s choice, after the source's owner answered with `bounce`.
        fn choice(&self, bounce: &str, then: Then, put_back: bool) -> GameState {
            let mut state = self.state.clone();
            let source = self.source;
            let owner = state.objects.get(source).owner;
            assert_ne!(owner, self.chooser);
            let jar = put(&mut state, owner, "Memory Jar", Zone::Battlefield);
            resolve(&mut state, owner, bounce, 1, &[source]);
            assert_eq!(state.objects.get(source).zone, Zone::Hand);
            let library = &state.players[owner.index()].library;
            let (first, second) = (library[0], library[1]);
            let last = if put_back { source } else { second };
            resolve(&mut state, owner, "Brainstorm", 0, &[first, last]);
            let mut zones = [Zone::Library, Zone::Hand];
            if let Then::MemoryJar = then {
                run_until(&mut state, priority_for(owner));
                act(&mut state, Action::ActivateAbility(jar, 0));
                run_until(&mut state, |state, decision| {
                    matches!(decision, Decision::CastSpellOrPass { .. })
                        && state.stack.iter().all(|item| item.source != jar)
                });
                // The source is drawn again, or it is face down in exile.
                zones = [Zone::Hand, Zone::Exile];
            }
            if let Then::Manifest = then {
                let top = state.players[owner.index()].library[0];
                let entry = ProposedEvent::zone_change_to_battlefield_under_controller(top, owner);
                let ProposedEvent::ZoneChange(mut entry) = entry else {
                    unreachable!("a card enters by a zone change");
                };
                entry.battlefield_manifested_v1 = true;
                propose_and_commit(&mut state, ProposedEvent::ZoneChange(entry));
                let manifest = state.objects.get(top);
                assert_eq!(manifest.zone, Zone::Battlefield);
                assert!(manifest.v4.face_down_v1.is_some());
                // The source is that card, or it is still in the hand.
                zones = [Zone::Battlefield, Zone::Hand];
            }
            let zone = if put_back { zones[0] } else { zones[1] };
            assert_eq!(state.objects.get(source).zone, zone);
            self.play_to_choice(state)
        }

        /// Plays on to `chooser`'s choice. The other player's own choices,
        /// such as a scry, take the first answer.
        fn play_to_choice(&self, mut state: GameState) -> GameState {
            for _ in 0..60 {
                let action = match next(&mut state) {
                    Decision::ChooseEffectOption { player, .. }
                    | Decision::ChooseEffectTargets { player, .. }
                    | Decision::ChooseEffectBoolean { player, .. }
                        if player == self.chooser =>
                    {
                        return state;
                    }
                    Decision::CastSpellOrPass { .. } => Action::Pass,
                    Decision::ChooseEffectTargets {
                        can_finish: true, ..
                    } => Action::FinishEffectSelection,
                    Decision::ChooseEffectTargets { legal_targets, .. } => {
                        Action::ChooseEffectTarget(legal_targets[0])
                    }
                    other => panic!("unexpected decision: {other:?}"),
                };
                act(&mut state, action);
            }
            panic!("{:?} was never asked", self.chooser);
        }

        /// The answers don't show where the source is. Each names it as it was
        /// when its ability triggered.
        fn check_answers_hide_the_source(self, bounce: &str) {
            self.check_answers_after(bounce, &[Then::Nothing, Then::MemoryJar]);
        }

        fn check_answers_after(mut self, bounce: &str, moves: &[Then]) {
            let shown = card_stable(&self.state, self.source);
            assert_eq!(shown["zone"], json!(Zone::Battlefield));
            for public_shroud in [true, false] {
                self.state.public_shroud_v1 = public_shroud;
                for &then in moves {
                    let at = format!("{:?}, {then:?}, {public_shroud}", self.chooser);
                    let [put_back, kept] = [true, false].map(|put_back| {
                        let state = self.choice(bounce, then, put_back);
                        records_and_reload(&state, self.chooser, &at)
                    });
                    assert_eq!(put_back, kept, "{at}");
                    // Two answers or more, from each of the three functions.
                    assert!(put_back.len() >= 6, "{at}: {put_back:?}");
                    for record in &put_back {
                        assert_eq!(record["semantic"]["source"], shown, "{at}");
                    }
                }
            }
        }
    }

    fn reload(state: &GameState) -> GameState {
        serde_json::from_slice(&serde_json::to_vec(state).unwrap()).unwrap()
    }

    /// `player`'s answers, which are the same in a reload of the game.
    fn records_and_reload(state: &GameState, player: PlayerId, at: &str) -> Vec<Value> {
        let records = payment_records(state, player);
        assert_eq!(payment_records(&reload(state), player), records, "{at}");
        records
    }

    /// `active`'s first main phase. `chooser` has two creatures to choose from.
    fn two_creatures(active: PlayerId, chooser: PlayerId) -> GameState {
        let mut state = game();
        state.active_player = active;
        state.priority_player = active;
        for _ in 0..2 {
            put(&mut state, chooser, "Llanowar Elves", Zone::Battlefield);
        }
        state
    }

    /// `chooser`'s opponent casts `name`, whose trigger makes `chooser`
    /// sacrifice a creature.
    fn enters_and_asks(chooser: PlayerId, name: &str, black: usize, colorless: u8) -> Waiting {
        let owner = chooser.opponent();
        let mut state = two_creatures(owner, chooser);
        let source = put(&mut state, owner, name, Zone::Hand);
        pool(&mut state, owner, &vec![ManaColor::B; black], colorless);
        act(&mut state, Action::CastSpell(source));
        Waiting::new(state, source, chooser, Target::Player(chooser))
    }

    #[test]
    fn issue1687_a_sacrifice_choice_hides_where_accursed_marauder_went() {
        for chooser in [P0, P1] {
            enters_and_asks(chooser, "Accursed Marauder", 1, 1)
                .check_answers_hide_the_source("Snap");
        }
    }

    #[test]
    fn issue1687_a_sacrifice_choice_hides_where_archon_of_cruelty_went() {
        for chooser in [P0, P1] {
            enters_and_asks(chooser, "Archon of Cruelty", 2, 6)
                .check_answers_hide_the_source("Snap");
        }
    }

    /// `chooser` puts their opponent's `name` onto the battlefield with
    /// Reanimate, so they control its ability but don't own the card.
    fn reanimated(chooser: PlayerId, name: &str) -> Waiting {
        let mut state = two_creatures(chooser, chooser);
        let source = put(&mut state, chooser.opponent(), name, Zone::Graveyard);
        let reanimate = put(&mut state, chooser, "Reanimate", Zone::Hand);
        pool(&mut state, chooser, &[ManaColor::B], 0);
        act(&mut state, Action::CastSpell(reanimate));
        let waiting = Waiting::new(state, source, chooser, Target::Object(source));
        assert_eq!(waiting.state.objects.get(source).controller, chooser);
        waiting
    }

    #[test]
    fn issue1687_a_reanimated_marauders_own_controller_cant_see_where_it_went() {
        for chooser in [P0, P1] {
            reanimated(chooser, "Accursed Marauder").check_answers_hide_the_source("Snap");
        }
    }

    /// Delver asks its controller in their upkeep whether they reveal a card.
    /// The variable-cast session doesn't show where Delver went either. The
    /// human view has no text for this question.
    #[test]
    fn issue1687_a_yes_or_no_choice_hides_where_delver_of_secrets_went() {
        for chooser in [P0, P1] {
            let waiting = reanimated(chooser, "Delver of Secrets");
            let shown = card_stable(&waiting.state, waiting.source);
            let [put_back, kept] = [true, false].map(|put_back| {
                let state = waiting.choice("Snap", Then::Nothing, put_back);
                let (observation, answers, _) = session_view(&state, chooser);
                let (again, same_answers, _) = session_view(&reload(&state), chooser);
                assert_eq!((again, &same_answers), (observation.clone(), &answers));
                (observation, answers)
            });
            assert_eq!(put_back, kept, "{chooser:?}");
            let (_, answers) = put_back;
            assert_eq!(answers.len(), 2, "{chooser:?}: {answers:?}");
            for answer in &answers {
                let source = &answer["semantic"]["action"]["source"];
                assert_eq!(source, &shown, "{chooser:?}");
            }
            waiting.check_answers_hide_the_source("Snap");
        }
    }

    /// The source came back face down, or another card did. Nobody but its owner
    /// knows which, and the answers don't tell the other player.
    #[test]
    fn issue1687_a_choice_hides_that_its_source_came_back_face_down() {
        for chooser in [P0, P1] {
            reanimated(chooser, "Delver of Secrets").check_answers_after("Snap", &[Then::Manifest]);
            enters_and_asks(chooser, "Archon of Cruelty", 2, 6)
                .check_answers_after("Snap", &[Then::Manifest]);
        }
    }

    /// Palantir asks whether its controller may draw, an option menu.
    #[test]
    fn issue1687_an_option_choice_hides_where_palantir_of_orthanc_went() {
        for chooser in [P0, P1] {
            let owner = chooser.opponent();
            let mut state = game();
            state.active_player = owner;
            state.priority_player = owner;
            let source = put(&mut state, owner, "Palantir of Orthanc", Zone::Battlefield);
            Waiting::new(state, source, chooser, Target::Player(chooser))
                .check_answers_hide_the_source("Echoing Truth");
        }
    }

    /// Everyone sees where the source is, so its answers name it there.
    #[test]
    fn issue1687_a_source_in_a_public_zone_is_named_where_it_is() {
        for chooser in [P0, P1] {
            for zone in [Zone::Graveyard, Zone::Exile] {
                let mut waiting = enters_and_asks(chooser, "Accursed Marauder", 1, 1);
                let source = waiting.source;
                propose_and_commit(&mut waiting.state, ProposedEvent::zone_change(source, zone));
                let state = waiting.play_to_choice(waiting.state.clone());
                let shown = card_stable(&state, source);
                let records = records_and_reload(&state, chooser, &format!("{zone:?}"));
                assert!(records.len() >= 6, "{zone:?}: {records:?}");
                for record in &records {
                    assert_eq!(record["semantic"]["source"], shown, "{zone:?}");
                }
            }
        }
    }

    /// `owner`'s Metamorphosis Fanatic has the ability of Jace, Vryn's Prodigy
    /// from Agatha's Soul Cauldron: draw a card, then discard a card. The
    /// opponent answers it with Unexpectedly Absent, so it draws the Fanatic.
    /// Stops where `owner` may reveal the Fanatic for its miracle, before the
    /// discard.
    fn fanatic_draws_itself(owner: PlayerId) -> (GameState, ObjectId, ObjectId) {
        let opponent = owner.opponent();
        let mut state = game();
        state.active_player = opponent;
        state.priority_player = opponent;
        let cauldron = put(
            &mut state,
            owner,
            "Agatha's Soul Cauldron",
            Zone::Battlefield,
        );
        let fanatic = put(
            &mut state,
            owner,
            "Metamorphosis Fanatic",
            Zone::Battlefield,
        );
        // Another creature that could get the counter.
        put(&mut state, owner, "Llanowar Elves", Zone::Battlefield);
        let jace = put(&mut state, owner, "Jace, Vryn's Prodigy", Zone::Graveyard);
        let island = put(&mut state, owner, "Island", Zone::Hand);
        run_until(&mut state, priority_for(owner));
        act(&mut state, Action::ActivateAbility(cauldron, 0));
        settle_with(&mut state, &[jace, fanatic]);
        assert_eq!(state.objects.get(jace).zone, Zone::Exile);

        let decision = run_until(&mut state, priority_for(owner));
        let Decision::CastSpellOrPass {
            activatable_abilities,
            ..
        } = decision
        else {
            panic!("expected priority, got {decision:?}");
        };
        let borrowed: Vec<u8> = activatable_abilities
            .iter()
            .filter(|(source, _)| *source == fanatic)
            .map(|&(_, index)| index)
            .collect();
        let [borrowed] = borrowed[..] else {
            panic!("expected Jace's ability: {activatable_abilities:?}");
        };
        act(&mut state, Action::ActivateAbility(fanatic, borrowed));

        // Two white mana pay for X = 0 only.
        run_until(&mut state, priority_for(opponent));
        let absent = put(&mut state, opponent, "Unexpectedly Absent", Zone::Hand);
        pool(&mut state, opponent, &[ManaColor::W; 2], 0);
        act(&mut state, Action::CastSpell(absent));
        let decision = next(&mut state);
        assert!(
            matches!(decision, Decision::ChooseTargets { .. }),
            "{decision:?}"
        );
        act(&mut state, Action::ChooseTarget(Target::Object(fanatic)));
        run_until(&mut state, |state, _| {
            state.objects.get(absent).zone == Zone::Graveyard
        });
        assert_eq!(state.players[owner.index()].library[0], fanatic);

        run_until(&mut state, |_, decision| {
            matches!(decision, Decision::ChooseEffectOption { player, source, option_count: 2 }
                if *player == owner && *source == fanatic)
        });
        let pending = state.engine.pending_effect.as_ref().unwrap();
        assert_eq!(pending.resolving_item.source, fanatic);
        (state, fanatic, island)
    }

    /// The Fanatic's own ability waits for its discard, but the miracle
    /// question is about the card in hand. Both answers name that card.
    #[test]
    fn issue1687_a_miracle_reveal_names_the_card_that_its_own_ability_drew() {
        for owner in [P0, P1] {
            let (state, fanatic, island) = fanatic_draws_itself(owner);
            let shown = card_stable(&state, fanatic);
            assert_eq!(shown["zone"], json!(Zone::Hand));
            assert_eq!(shown["zone_change_count"], 2);
            let records = records_and_reload(&state, owner, &format!("{owner:?}"));
            // Two answers from each of the three functions.
            assert_eq!(records.len(), 6, "{owner:?}: {records:?}");
            for (at, record) in records.iter().enumerate() {
                assert_eq!(record["semantic"]["source"], shown, "{owner:?}");
                assert_eq!(record["semantic"]["option_index"], at % 2, "{owner:?}");
            }

            // Option 1 reveals the card, and its miracle triggers.
            for reveal in [0, 1] {
                let at = format!("{owner:?}, option {reveal}");
                let mut state = state.clone();
                act_and_reload(&mut state, Action::ChooseEffectOption(reveal));
                let decision = next(&mut state);
                let Decision::Discard {
                    player, choices, ..
                } = decision
                else {
                    panic!("{at}: expected the discard, got {decision:?}");
                };
                assert_eq!(player, owner, "{at}");
                assert!(choices.contains(&fanatic), "{at}: {choices:?}");
                act_and_reload(&mut state, Action::Discard(vec![island]));
                assert_eq!(state.objects.get(island).zone, Zone::Graveyard, "{at}");
                assert_eq!(state.objects.get(fanatic).zone, Zone::Hand, "{at}");
                let waiting: Vec<ObjectId> = state.stack.iter().map(|item| item.source).collect();
                let miracle = if reveal == 1 {
                    vec![fanatic]
                } else {
                    Vec::new()
                };
                assert_eq!(waiting, miracle, "{at}");
            }
        }
    }
}
