//! FlatV9's six former refusals (issue 1606,
//! `flat_policy_v6/former_refusals_v1.rs`): real engine play to at least one
//! decision of each kind, for both seats. FlatV9 encodes it, every earlier
//! scorer keeps refusing it, the rows carry what the contract says, and the
//! decisions that follow encode too. None of the cards that show a kind is on
//! the Cube list. Every position joins the Python export
//! (`parity_sessions_v1`).

use super::*;
use crate::effect::{EffectOp, ExecCtx, ObjectRef};
use crate::engine::{CostKind, OptionalCostChoice};
use crate::standard_creature_choices_v1::CounterKindV1;
use crate::state::{AbilitySourceContractV4, StackTargetContractV4, Target};

/// The explicit action columns this module reads: `number` over 16, the
/// eleven cost kinds and the three optional cost choices.
const NUMBER_COLUMN_V1: usize = 66;
const COST_COLUMNS_V1: std::ops::Range<usize> = 85..96;
const CHOICE_COLUMNS_V1: std::ops::Range<usize> = 96..99;

/// One fixture: its export label without the seat, and its run, which stands
/// at the decision under test.
pub(super) type FormerRefusalV1 = (&'static str, RunV1);

/// Every fixture of `actor`.
pub(super) fn former_refusal_runs_v1(actor: PlayerId) -> Vec<FormerRefusalV1> {
    vec![
        ("p-toxic-keyword", toxic_keyword_v1(actor)),
        ("p-oil-counters", oil_counters_v1(actor, 3)),
        ("p-return-permanent", return_permanent_v1(actor, None)),
        (
            "p-return-permanent-stolen",
            return_permanent_v1(actor, Some("Dominate")),
        ),
        (
            "p-return-permanent-killed",
            return_permanent_v1(actor, Some("Cast Down")),
        ),
        (
            "p-return-permanent-returned",
            return_permanent_v1(actor, Some("Stern Dismissal")),
        ),
        ("p-loyalty-x", loyalty_x_v1(actor, 2)),
        ("p-loyalty-x-up-to-two", loyalty_x_up_to_two_v1(actor)),
        (
            "p-loyalty-x-second-target",
            loyalty_x_second_target_v1(actor),
        ),
        ("p-craft-material", craft_material_v1(actor)),
        ("p-creature-choice-green", green_payment_v1(actor)),
        ("p-creature-choice-counter", counter_removal_v1(actor)),
        ("p-creature-choice-life", life_payment_v1(actor)),
        ("p-creature-choice-copy", exiled_copy_v1(actor)),
    ]
}

/// A Lightning Bolt with its mana, so both seats decide while the fixture's
/// permanent is in play.
fn give_bolt_v1(state: &mut GameState, actor: PlayerId) -> ObjectId {
    add_mana_v1(state, actor, &[(ManaColor::R, 1)]);
    put(state, actor, "Lightning Bolt", Zone::Hand)
}

/// Kind 1: Skrelv, Defector Mite is in play, with toxic 1 from its keyword.
fn toxic_keyword_v1(actor: PlayerId) -> RunV1 {
    let mut state = ready_v1(actor);
    put(
        &mut state,
        actor,
        "Skrelv, Defector Mite",
        Zone::Battlefield,
    );
    give_bolt_v1(&mut state, actor);
    RunV1::new(label_v1("toxic-keyword", actor), actor, state)
}

/// Kind 2: Evolving Adaptive is in play with `oil` oil counters.
fn oil_counters_v1(actor: PlayerId, oil: i16) -> RunV1 {
    let mut state = ready_v1(actor);
    let adaptive = put(&mut state, actor, "Evolving Adaptive", Zone::Battlefield);
    state.objects.get_mut(adaptive).counters.oil = oil;
    give_bolt_v1(&mut state, actor);
    RunV1::new(label_v1("oil-counters", actor), actor, state)
}

/// Kind 3: Glint Hawk has entered and asks for an artifact to return. With
/// `answer`, the opponent has cast that instant on it while its ability was
/// on the stack, so it has another controller or has left when it asks. The
/// question still belongs to `actor`.
fn return_permanent_v1(actor: PlayerId, answer: Option<&str>) -> RunV1 {
    let opponent = actor.opponent();
    let mut state = ready_v1(actor);
    put(&mut state, actor, "Ichor Wellspring", Zone::Battlefield);
    let hawk = put(&mut state, actor, "Glint Hawk", Zone::Hand);
    add_mana_v1(&mut state, actor, &[(ManaColor::W, 1)]);
    // The exact mana, so Dominate's X can only be Glint Hawk's mana value.
    // Each answer targets creatures only, so it waits for Glint Hawk.
    let answer = answer.map(|name| {
        let mana: &[_] = match name {
            "Dominate" => &[(ManaColor::U, 2), (ManaColor::C, 2)],
            "Cast Down" => &[(ManaColor::B, 1), (ManaColor::C, 1)],
            _ => &[(ManaColor::U, 1)],
        };
        add_mana_v1(&mut state, opponent, mana);
        put(&mut state, opponent, name, Zone::Hand)
    });
    let mut run = RunV1::new(label_v1("return-permanent", actor), actor, state);
    run.take("cast Glint Hawk", cast_v1(hawk));
    if let Some(answer) = answer {
        run.pass_until("the opponent's answer", |menu| {
            menu.iter().any(cast_v1(answer))
        });
        run.take("cast the answer", cast_v1(answer));
        run.take("target Glint Hawk", object_target_v1(hawk));
    }
    run.pass_until("return an artifact or not", |menu| {
        matches!(
            menu,
            [
                ActionSemanticV1::ChooseOptionalCostWhich {
                    choice: OptionalCostChoice::Decline,
                    ..
                },
                ActionSemanticV1::ChooseOptionalCostWhich {
                    choice: OptionalCostChoice::ReturnPermanent,
                    ..
                },
            ]
        )
    });
    run
}

fn option_v1(index: u16) -> impl Fn(&ActionSemanticV1) -> bool {
    move |row| {
        matches!(row, ActionSemanticV1::ChooseEffectOption { option_index, .. }
            if *option_index == index)
    }
}

/// `name` on `actor`'s battlefield with its starting loyalty.
fn planeswalker_v1(state: &mut GameState, actor: PlayerId, name: &str) -> ObjectId {
    let card = put(state, actor, name, Zone::Battlefield);
    crate::planeswalker_v1::after_zone_change(state, card, None);
    card
}

/// Kind 4: Chandra, Chill of Compliance's -X with the chosen `x` asks for its
/// target.
fn loyalty_x_v1(actor: PlayerId, x: u8) -> RunV1 {
    let mut state = ready_v1(actor);
    let chandra = planeswalker_v1(&mut state, actor, "Chandra, Chill of Compliance");
    put(&mut state, actor, "Myr Enforcer", Zone::Battlefield);
    put(
        &mut state,
        actor.opponent(),
        "Gurmag Angler",
        Zone::Battlefield,
    );
    let mut run = RunV1::new(label_v1("loyalty-x", actor), actor, state);
    run.take("activate -X", activate_v1(chandra, Some(2)));
    run.take("choose X", option_v1(u16::from(x)));
    let menu = run.menu();
    assert!(
        menu.len() == 2
            && menu
                .iter()
                .all(|row| matches!(row, ActionSemanticV1::ChooseTarget { remaining: 1, .. })),
        "{menu:#?}\n{}",
        run.text()
    );
    run
}

/// Kind 4: Chandra, Hope's Beacon's -X with X = 3 takes up to two of the
/// players, Chandra herself and the creature, so its rows are effect targets
/// with a finish row.
fn loyalty_x_up_to_two_v1(actor: PlayerId) -> RunV1 {
    let mut state = ready_v1(actor);
    let chandra = planeswalker_v1(&mut state, actor, "Chandra, Hope's Beacon");
    put(
        &mut state,
        actor.opponent(),
        "Gurmag Angler",
        Zone::Battlefield,
    );
    let mut run = RunV1::new(label_v1("loyalty-x-up-to-two", actor), actor, state);
    run.take("activate -X", activate_v1(chandra, Some(2)));
    run.take("choose X", option_v1(3));
    assert_effect_targets_v1(&run, 4, 0);
    run
}

/// The same choice after its first target, the opponent.
fn loyalty_x_second_target_v1(actor: PlayerId) -> RunV1 {
    let mut run = loyalty_x_up_to_two_v1(actor);
    run.take("target the opponent", |row| {
        matches!(row, ActionSemanticV1::ChooseEffectTarget { target: TargetRefV1::Player { player }, .. }
            if *player == PlayerSeatV1::from(actor.opponent()))
    });
    assert_effect_targets_v1(&run, 3, 1);
    run
}

/// The menu has `targets` rows for up to two targets, `selected` of them
/// chosen before, and a finish row.
fn assert_effect_targets_v1(run: &RunV1, targets: usize, selected: u16) {
    let menu = run.menu();
    let (finish, rows) = menu.split_last().unwrap();
    assert!(
        rows.len() == targets
            && rows.iter().all(|row| matches!(row,
                ActionSemanticV1::ChooseEffectTarget {
                    selected_count, min_targets: 0, max_targets: 2, ..
                } if *selected_count == selected))
            && matches!(finish,
                ActionSemanticV1::FinishEffectSelection { selected_count, .. }
                if *selected_count == selected),
        "{menu:#?}\n{}",
        run.text()
    );
}

/// Kind 5: Spring-Loaded Sawblades crafts with a permanent or a graveyard
/// card.
fn craft_material_v1(actor: PlayerId) -> RunV1 {
    let mut state = ready_v1(actor);
    let sawblades = put(
        &mut state,
        actor,
        "Spring-Loaded Sawblades",
        Zone::Battlefield,
    );
    put(&mut state, actor, "Myr Enforcer", Zone::Battlefield);
    put(&mut state, actor, "Ichor Wellspring", Zone::Graveyard);
    add_mana_v1(&mut state, actor, &[(ManaColor::W, 1), (ManaColor::C, 3)]);
    let mut run = RunV1::new(label_v1("craft-material", actor), actor, state);
    run.take("craft", activate_v1(sawblades, None));
    let menu = run.menu();
    let zones: Vec<_> = menu
        .iter()
        .filter_map(|row| match row {
            ActionSemanticV1::ChooseCostTarget {
                cost_kind: CostKind::ExileCraftMaterial,
                candidate,
                ..
            } => Some(candidate.zone),
            _ => None,
        })
        .collect();
    assert_eq!(
        (menu.len(), zones),
        (2, vec![Zone::Battlefield, Zone::Graveyard]),
        "{menu:#?}\n{}",
        run.text()
    );
    run
}

/// Kind 6: Tranquil Frillback has entered and asks to pay {G} up to three
/// times.
fn green_payment_v1(actor: PlayerId) -> RunV1 {
    let mut state = ready_v1(actor);
    let frillback = put(&mut state, actor, "Tranquil Frillback", Zone::Hand);
    for _ in 0..3 {
        put(&mut state, actor, "Forest", Zone::Battlefield);
    }
    add_mana_v1(&mut state, actor, &[(ManaColor::G, 1), (ManaColor::C, 2)]);
    let mut run = RunV1::new(label_v1("green-payment", actor), actor, state);
    run.take("cast Tranquil Frillback", cast_v1(frillback));
    run.pass_until("how much to pay", |menu| options_of_v1(menu, frillback, 4));
    run
}

/// Kind 6: Glissa Sunslayer has dealt combat damage and removes up to three
/// counters from a permanent with +1/+1, stun and charge counters.
fn counter_removal_v1(actor: PlayerId) -> RunV1 {
    let mut state = ready_v1(actor);
    let glissa = put(&mut state, actor, "Glissa Sunslayer", Zone::Battlefield);
    let enforcer = put(
        &mut state,
        actor.opponent(),
        "Myr Enforcer",
        Zone::Battlefield,
    );
    let live = state.objects.get_mut(enforcer);
    live.tapped = true;
    live.counters.plus1_plus1 = 2;
    live.counters.stun = 1;
    live.counters.charge = 1;
    let mut run = RunV1::new(label_v1("counter-removal", actor), actor, state);
    run.pass_until("declare the attacker", |menu| {
        matches!(
            menu.first(),
            Some(ActionSemanticV1::ChooseAttackerInclusion { .. })
        )
    });
    run.take("attack with Glissa", |row| {
        matches!(row, ActionSemanticV1::ChooseAttackerInclusion { attacker, include: true, .. }
            if attacker.arena_id == glissa.0)
    });
    run.pass_until("Glissa's mode", |menu| {
        matches!(menu.first(), Some(ActionSemanticV1::ChooseSpellMode { source, .. })
            if source.arena_id == glissa.0)
    });
    run.take("remove counters", |row| {
        matches!(row, ActionSemanticV1::ChooseSpellMode { mode_index: 2, .. })
    });
    run.take("target the counters", object_target_v1(enforcer));
    run.pass_until("a counter to remove", |menu| options_of_v1(menu, glissa, 4));
    run
}

/// Kind 6: Zoraline, Cosmos Caller has entered and asks to pay {W}{B} and 2
/// life.
fn life_payment_v1(actor: PlayerId) -> RunV1 {
    let mut state = ready_v1(actor);
    let zoraline = put(&mut state, actor, "Zoraline, Cosmos Caller", Zone::Hand);
    for name in ["Plains", "Swamp"] {
        put(&mut state, actor, name, Zone::Battlefield);
    }
    put(&mut state, actor, "Elvish Mystic", Zone::Graveyard);
    add_mana_v1(
        &mut state,
        actor,
        &[(ManaColor::W, 1), (ManaColor::B, 1), (ManaColor::C, 1)],
    );
    let mut run = RunV1::new(label_v1("life-payment", actor), actor, state);
    run.take("cast Zoraline", cast_v1(zoraline));
    run.pass_until("pay or not", |menu| options_of_v1(menu, zoraline, 2));
    run
}

/// Kind 6: Assimilation Aegis, which exiled two creature cards, is attached to
/// Myr Enforcer and asks which of the two it becomes a copy of.
fn exiled_copy_v1(actor: PlayerId) -> RunV1 {
    let mut state = ready_v1(actor);
    let enforcer = put(&mut state, actor, "Myr Enforcer", Zone::Battlefield);
    let aegis = put(&mut state, actor, "Assimilation Aegis", Zone::Battlefield);
    for name in ["Elvish Mystic", "Essence Channeler"] {
        let card = put(&mut state, actor.opponent(), name, Zone::Battlefield);
        let mut ctx = ExecCtx::no_targets(aegis, actor);
        ctx.ability_source_contract = Some(AbilitySourceContractV4::capture(&state, aegis));
        ctx.targets = vec![Target::Object(card)];
        ctx.target_contracts = vec![StackTargetContractV4::capture(&state, Target::Object(card))];
        crate::effect::execute(
            &EffectOp::ExileTargetLinkedToSource {
                object: ObjectRef::Target(0),
            },
            &ctx,
            &mut state,
        );
        assert_eq!(state.objects.get(card).zone, Zone::Exile, "{name}");
    }
    add_mana_v1(&mut state, actor, &[(ManaColor::C, 2)]);
    let mut run = RunV1::new(label_v1("exiled-copy", actor), actor, state);
    run.take("equip", activate_v1(aegis, Some(0)));
    run.take("equip Myr Enforcer", object_target_v1(enforcer));
    run.pass_until("the card to copy", |menu| options_of_v1(menu, aegis, 2));
    run
}

/// The live decision's explicit action columns, one row per action.
fn rows_v1(run: &RunV1) -> Vec<Vec<f32>> {
    let (tensor, _) = encode_v1(&run.session)
        .unwrap_or_else(|error| panic!("{}: {error:?}\n{}", run.label, run.text()));
    let actions = run.menu().len();
    assert_eq!(tensor.action_features.len() % actions, 0);
    tensor
        .action_features
        .chunks_exact(tensor.action_features.len() / actions)
        .map(<[f32]>::to_vec)
        .collect()
}

/// The `number` of every row.
fn numbers_v1(run: &RunV1) -> Vec<f32> {
    rows_v1(run)
        .iter()
        .map(|row| row[NUMBER_COLUMN_V1] * 16.0)
        .collect()
}

/// The live decision encodes, B21 included, no earlier scorer takes it, and
/// every decision of the run encodes, those `rest` answers after it too.
fn assert_former_refusal_v1(mut run: RunV1, rest: impl FnOnce(&mut RunV1)) {
    assert_encodes_v1(&run.label, &run.session);
    let digest = encode_v1(&run.session)
        .map(|(tensor, pairs)| tensor_digest_v1(&tensor, &pairs))
        .unwrap();
    // The tensorizers of the older contracts refuse the third and the fifth
    // kind, so `assert_encodes_v1` takes those for decisions they encode.
    assert_eq!(
        invariance_breaks_v1(
            &run.session,
            Some(&digest),
            parity_s_v1(&run.session),
            &substeps_v1(&run)
        ),
        None,
        "{}",
        run.text()
    );
    let [_, v4, v7, v8, _] = scorers_v1(&run.session);
    assert!(
        [v4, v7, v8]
            .iter()
            .all(|outcome| *outcome != OutcomeV1::Encodes),
        "{}: {v4:?} {v7:?} {v8:?}\n{}",
        run.label,
        run.text()
    );
    rest(&mut run);
    run.settle(|_, _| None);
    assert_eq!(run.refusals(), Vec::new(), "{}", run.text());
    assert!(
        run.invariance.is_empty(),
        "{:?}\n{}",
        run.invariance,
        run.text()
    );
}

/// The answers given earlier within the live physical decision.
fn substeps_v1(run: &RunV1) -> Vec<u32> {
    let physical = decision_v1(&run.session).physical_decision_id;
    run.answers
        .iter()
        .filter(|(decision, _)| *decision == physical)
        .map(|(_, index)| *index)
        .collect()
}

#[test]
fn flat_v9_former_refusal_toxic_keyword_encodes() {
    for actor in SEATS {
        assert_former_refusal_v1(toxic_keyword_v1(actor), |run| {
            run.take("cast Lightning Bolt", |row| {
                matches!(row, ActionSemanticV1::CastSpell { .. })
            });
            run.take("target the opponent", player_target_v1(actor.opponent()));
        });
    }
}

/// Skrelv's grant names a color no column shows, and Katilda, Dawnhart
/// Prime's protection has none either: both stay refused, beside the keyword
/// or without it. Net counters stay refused beside oil counters.
#[test]
fn flat_v9_former_refusal_keeps_the_values_without_a_column() {
    for actor in SEATS {
        for (what, session) in refused_neighbors_v1(actor) {
            assert_eq!(
                encode_v1(&session).map(|_| ()),
                Err(OBSERVATION_V1),
                "{what}"
            );
        }
    }
}

/// Positions beside the six kinds that no column carries.
fn refused_neighbors_v1(actor: PlayerId) -> Vec<(&'static str, FastActorSessionV1)> {
    let grant = |name: &str| {
        let mut state = ready_v1(actor);
        let card = put(&mut state, actor, name, Zone::Battlefield);
        let timestamp = crate::engine::next_timestamp(&mut state);
        state.objects.get_mut(card).v4.skrelv_grants_v1 =
            Some(vec![crate::standard_legends_v1::SkrelvGrantV1 {
                color: ManaColor::U,
                timestamp,
            }]);
        give_bolt_v1(&mut state, actor);
        state
    };
    let mut katilda = ready_v1(actor);
    put(
        &mut katilda,
        actor,
        "Katilda, Dawnhart Prime",
        Zone::Battlefield,
    );
    give_bolt_v1(&mut katilda, actor);
    let mut net = ready_v1(actor);
    let adaptive = put(&mut net, actor, "Evolving Adaptive", Zone::Battlefield);
    let counters = &mut net.objects.get_mut(adaptive).counters;
    counters.oil = 2;
    counters.net = 1;
    give_bolt_v1(&mut net, actor);
    [
        ("skrelv-grant", grant("Myr Enforcer")),
        ("skrelv-grant-beside-toxic", grant("Skrelv, Defector Mite")),
        ("katilda", katilda),
        ("net-beside-oil", net),
    ]
    .into_iter()
    .map(|(what, state)| {
        (
            what,
            FastActorSessionV1::from_cube_v1_engine_windows_fixture_state(state),
        )
    })
    .collect()
}

/// The export of [`refused_neighbors_v1`]: the Python reference must refuse
/// each one too.
pub(super) fn refused_neighbor_exports_v1(actor: PlayerId) -> Vec<serde_json::Value> {
    refused_neighbors_v1(actor)
        .into_iter()
        .map(|(what, session)| {
            let menu = session.diagnostic_current_action_semantics().unwrap();
            let (observation, legal_actions) = python_input_v1(&session);
            serde_json::json!({
                "label": format!("{}/actor/step-0", label_v1(&format!("p-refused-{what}"), actor)),
                "rust": format!("{:?}", encode_v1(&session).err()),
                "menu": menu_label_v1(&menu),
                "observation": observation,
                "legal_actions": legal_actions,
            })
        })
        .collect()
}

#[test]
fn flat_v9_former_refusal_oil_counters_encode_as_power_and_toughness() {
    for actor in SEATS {
        let digest = |oil| {
            let run = oil_counters_v1(actor, oil);
            let (tensor, pairs) = encode_v1(&run.session).unwrap();
            tensor_digest_v1(&tensor, &pairs)
        };
        assert_ne!(digest(2), digest(3));
        assert_former_refusal_v1(oil_counters_v1(actor, 3), |run| {
            run.take("cast Lightning Bolt", |row| {
                matches!(row, ActionSemanticV1::CastSpell { .. })
            });
            run.take("target the opponent", player_target_v1(actor.opponent()));
        });
    }
}

/// The question stays `actor`'s when Glint Hawk is the opponent's, in the
/// graveyard or in its owner's hand by then.
#[test]
fn flat_v9_former_refusal_return_permanent_encodes() {
    for actor in SEATS {
        for (answer, controller, zone) in [
            (None, actor, Zone::Battlefield),
            (Some("Dominate"), actor.opponent(), Zone::Battlefield),
            (Some("Cast Down"), actor, Zone::Graveyard),
            (Some("Stern Dismissal"), actor, Zone::Hand),
        ] {
            for pay in [false, true] {
                let run = return_permanent_v1(actor, answer);
                let state = run.state();
                let pending = state.engine.pending_optional_cost.as_ref().unwrap();
                let hawk = state.objects.get(pending.source);
                assert_eq!(
                    (pending.player, hawk.controller, hawk.zone),
                    (actor, controller, zone),
                    "{}",
                    run.text()
                );
                let rows = rows_v1(&run);
                assert_eq!(rows[0][CHOICE_COLUMNS_V1], [1.0, 0.0, 0.0]);
                assert_eq!(rows[1][CHOICE_COLUMNS_V1], [0.0; 3]);
                assert_former_refusal_v1(run, |run| run.answer(usize::from(pay)));
            }
        }
    }
}

#[test]
fn flat_v9_former_refusal_loyalty_x_encodes() {
    for actor in SEATS {
        for x in 0..=3_u8 {
            let run = loyalty_x_v1(actor, x);
            assert_eq!(numbers_v1(&run), [f32::from(x); 2]);
            assert_former_refusal_v1(run, |run| run.answer(1));
        }
    }
}

/// The X stands on every row, also after the first target. The ability goes on
/// with no target, with one and with two.
#[test]
fn flat_v9_former_refusal_loyalty_x_with_up_to_two_targets_encodes() {
    for actor in SEATS {
        let first = loyalty_x_up_to_two_v1(actor);
        assert_eq!(numbers_v1(&first), [3.0; 5]);
        assert_former_refusal_v1(first, |run| {
            run.take("finish without a target", is_finish_v1);
        });
        let second = loyalty_x_second_target_v1(actor);
        assert_eq!(numbers_v1(&second), [3.0; 4]);
        assert_former_refusal_v1(second, |run| {
            run.take("finish with one target", is_finish_v1);
        });
        assert_former_refusal_v1(loyalty_x_second_target_v1(actor), |run| run.answer(0));
    }
}

/// The observation loses the X, so a row that would not carry it refuses.
/// Without an X no row changes.
#[test]
fn flat_v9_former_refusal_loyalty_x_refuses_every_other_row() {
    use crate::flat_policy_v6::loyalty_x_row_v1;
    for actor in SEATS {
        let seat = PlayerSeatV1::from(actor);
        for (run, x) in [
            (loyalty_x_v1(actor, 0), 0),
            (loyalty_x_v1(actor, 2), 2),
            (loyalty_x_up_to_two_v1(actor), 3),
        ] {
            let menu = run.menu();
            for row in &menu {
                assert_eq!(loyalty_x_row_v1(run.state(), row), Ok(Some(x)), "{row:?}");
            }
            let (ActionSemanticV1::ChooseTarget { source, .. }
            | ActionSemanticV1::ChooseEffectTarget { source, .. }) = &menu[0]
            else {
                panic!("{menu:#?}")
            };
            let source = source.clone();
            let mut without = run.state().clone();
            without
                .engine
                .pending_activation
                .as_mut()
                .unwrap()
                .loyalty_x = None;
            for row in [
                ActionSemanticV1::Pass { actor: seat },
                ActionSemanticV1::FinishTargetSelection {
                    actor: seat,
                    source: source.clone(),
                    selected_count: 1,
                },
                ActionSemanticV1::ChooseTarget {
                    actor: seat,
                    source: source.clone(),
                    remaining: 1,
                    target: TargetRefV1::StackItem {
                        stack_item_id: 1,
                        stack_index: Some(0),
                        source: source.clone(),
                        controller: seat,
                        kind: crate::rl::StackItemKindV2::ActivatedAbility,
                    },
                },
            ] {
                assert_eq!(loyalty_x_row_v1(run.state(), &row), Err(()), "{row:?}");
                assert_eq!(loyalty_x_row_v1(&without, &row), Ok(None), "{row:?}");
            }
        }
    }
}

#[test]
fn flat_v9_former_refusal_craft_material_encodes() {
    for actor in SEATS {
        for material in [0, 1] {
            let run = craft_material_v1(actor);
            for row in rows_v1(&run) {
                assert_eq!(row[COST_COLUMNS_V1], [0.0; 11]);
            }
            assert_former_refusal_v1(run, |run| run.answer(material));
        }
    }
}

#[test]
fn flat_v9_former_refusal_creature_choices_encode() {
    let counter = |wanted| {
        let position = CounterKindV1::ALL.iter().position(|kind| *kind == wanted);
        f32::from(u8::try_from(position.unwrap() + 1).unwrap())
    };
    for actor in SEATS {
        for green in [0, 1, 3] {
            let run = green_payment_v1(actor);
            assert_eq!(numbers_v1(&run), [0.0, 1.0, 2.0, 3.0]);
            assert_former_refusal_v1(run, |run| run.answer(green));
        }
        let run = counter_removal_v1(actor);
        let counters = [
            CounterKindV1::PlusOne,
            CounterKindV1::Stun,
            CounterKindV1::Charge,
        ]
        .map(counter);
        assert_eq!(
            numbers_v1(&run),
            [0.0, counters[0], counters[1], counters[2]]
        );
        assert_former_refusal_v1(run, |run| {
            run.answer(2);
            assert_eq!(numbers_v1(run), [0.0, counters[0], counters[2]]);
            run.answer(2);
            assert_eq!(numbers_v1(run), [0.0, counters[0]]);
            run.answer(0);
        });
        for pay in [0, 1] {
            let run = life_payment_v1(actor);
            assert_eq!(numbers_v1(&run), [0.0, 1.0]);
            assert_former_refusal_v1(run, |run| run.answer(pay));
        }
    }
}

/// Each option names the exiled card it copies, so the two options read
/// differently, and the copy follows the option.
#[test]
fn flat_v9_former_refusal_exiled_copy_encodes() {
    for actor in SEATS {
        for (option, name) in ["Elvish Mystic", "Essence Channeler"]
            .into_iter()
            .enumerate()
        {
            let run = exiled_copy_v1(actor);
            assert_eq!(numbers_v1(&run), [0.0; 2]);
            let (tensor, _) = encode_v1(&run.session).unwrap();
            // Two references per row: the Aegis, then the card.
            assert_eq!(tensor.action_ref_action_indices, [0, 0, 1, 1]);
            let card = crate::card_def::card_id_by_name(name).unwrap();
            assert_eq!(
                tensor.action_ref_card_ids[2 * option + 1],
                i64::from(card) + 1
            );
            assert_former_refusal_v1(run, |run| {
                run.answer(option);
                let copies = run.state().players[actor.index()]
                    .battlefield
                    .iter()
                    .filter(|&&id| run.state().objects.get(id).card_def == card)
                    .count();
                assert_eq!(copies, 1, "{}", run.text());
            });
        }
    }
}
