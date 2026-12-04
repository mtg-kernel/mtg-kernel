//! Receipt boundaries in Cube card programs with a held resolving source.
//! Each resolving spell or ability is a stack item, and its context comes
//! from the driver's `engine::resolution_exec_ctx_v1`.

use crate::card_def::card_id_by_name;
use crate::effect::{EffectContinuation, EffectObjectBinding, EffectOp, ExecCtx};
use crate::engine::{self, Action, Decision, UnsupportedMechanic};
use crate::eternal_cards_v1::{self, EternalOpV1};
use crate::event::CommittedEvent;
use crate::ids::{ObjectId, PlayerId};
use crate::mana::ManaColor;
use crate::policy_observation_v6::tests::put;
use crate::state::{
    AbilitySourceContractV4, GameState, ObjectLinkV4, ObservationNoteKindV1, StackItem,
    StackItemKind, StackTargetContractV4, Step, Target, Zone,
};
use crate::step_bound_v1::{
    crossed_terminal_v1, late_charges_v1, late_writes_v1,
    receipt_tests_v1::{around_receipt, start_at},
    steps_since_decision_v1, STEP_BOUND_V1,
};

const P0: PlayerId = PlayerId::P0;
const P1: PlayerId = PlayerId::P1;

fn world() -> GameState {
    let mut state = GameState::new_from_libraries(&[], &[], crate::rl::card_name, 17);
    state.step = Step::Main1;
    put(&mut state, P1, "Island", Zone::Library);
    state
}

/// A resolving spell or ability: its stack item and the context the
/// resolution driver builds for it. It reads as its context.
struct Resolving {
    item: StackItem,
    ctx: ExecCtx,
}

impl std::ops::Deref for Resolving {
    type Target = ExecCtx;

    fn deref(&self) -> &ExecCtx {
        &self.ctx
    }
}

/// `source`'s resolving spell or ability of `kind`, with `targets`. A
/// nonspell item is the production trigger candidate
/// (`pending_trigger_stack_candidate`) of a source-bound trigger, with the
/// ability's kind. A spell item carries no ability source contract and no
/// inline program, as a cast spell does. The context comes from
/// `engine::resolution_exec_ctx_v1` with the driver's two inputs at their
/// defaults, as in the driver for these fixtures: no item program has a
/// native damage op (so no Niv-Mizzet damage origin), and every target
/// still has its chosen copiable values (so no copy-legal slot).
fn context(
    state: &GameState,
    source: ObjectId,
    kind: StackItemKind,
    targets: &[Target],
) -> Resolving {
    assert_ne!(source, ObjectId(0));
    let contract = AbilitySourceContractV4::capture(state, source);
    let trigger = eternal_cards_v1::delayed_trigger(contract, P0, EffectOp::Sequence(vec![]));
    let mut item = engine::pending_trigger_stack_candidate(state, &trigger).unwrap();
    item.kind = kind;
    if kind == StackItemKind::Spell {
        item.inline_effect = None;
        item.v4.ability_source_contract = None;
    }
    item.targets = targets.to_vec();
    item.v4.target_contracts = targets
        .iter()
        .map(|&target| StackTargetContractV4::capture(state, target))
        .collect();
    assert!(crate::event::niv_damage_origin_for_saved_item_v1(state, &item).is_none());
    let legal = vec![true; item.targets.len()];
    assert!(engine::copy_legal_targets_v1(state, &item, &legal).is_empty());
    let ctx = engine::resolution_exec_ctx_v1(state, &item, None, Vec::new());
    Resolving { item, ctx }
}

/// Put the card's real trigger on the stack, then take the item as the
/// resolution driver does before running its effect.
fn live_trigger_context(state: &mut GameState, source: ObjectId) -> Resolving {
    for _ in 0..16 {
        let action = match engine::advance_until_decision(state) {
            Decision::CastSpellOrPass { .. } => {
                if let Some(item) = state.stack.last().filter(|item| {
                    item.source == source && item.kind == StackItemKind::TriggeredAbility
                }) {
                    let niv = crate::event::niv_damage_origin_for_resolving_item_v1(state, item);
                    let legal = vec![true; item.targets.len()];
                    let copy_legal = engine::copy_legal_targets_v1(state, item, &legal);
                    let ctx = engine::resolution_exec_ctx_v1(state, item, niv, copy_legal);
                    return Resolving {
                        item: state.stack.pop().unwrap(),
                        ctx,
                    };
                }
                Action::Pass
            }
            Decision::DeclareBlockers { .. } => Action::DeclareBlockers(Vec::new()),
            Decision::ChooseTargets {
                spell,
                legal_targets,
                ..
            } if spell == source => {
                assert!(legal_targets.contains(&Target::Player(P1)));
                Action::ChooseTarget(Target::Player(P1))
            }
            other => panic!("expected the fixture's trigger, got {other:?}"),
        };
        engine::step(state, action).unwrap();
    }
    panic!("fixture trigger was not put on the stack");
}

fn spell(state: &mut GameState, name: &str) -> ObjectId {
    let source = put(state, P0, name, Zone::Hand);
    assert_eq!(state.players[0].hand.pop(), Some(source));
    state.objects.get_mut(source).zone = Zone::Stack;
    source
}

fn held(resolving: &Resolving) -> EffectContinuation {
    EffectContinuation {
        resolving_item: resolving.item.clone(),
        ctx: resolving.ctx.clone(),
        frames: Vec::new(),
        choice: None,
        answered_choice_guard: None,
    }
}

fn binding(state: &GameState, object: ObjectId) -> EffectObjectBinding {
    let card = state.objects.get(object);
    EffectObjectBinding {
        object,
        expected_zone: card.zone,
        expected_zone_change_count: card.zone_change_count,
    }
}

fn link(state: &GameState, object: ObjectId) -> ObjectLinkV4 {
    ObjectLinkV4 {
        object,
        zone_change_count: state.objects.get(object).zone_change_count,
    }
}

fn moved(object: ObjectId, destination: Zone) -> impl Fn(&CommittedEvent) -> bool {
    move |event| matches!(event, CommittedEvent::ZoneChange { object: id, to, .. } if *id == object && *to == destination)
}

fn hand_reveals(state: &GameState, card: ObjectId) -> usize {
    state.observation_journal.notes().iter().filter(|note|
        matches!(&note.kind, ObservationNoteKindV1::HandCardRevealed { object, .. } if *object == card)
    ).count()
}

/// Run the entire effect at an exact fit, then put the selected receipt on
/// either side of the production limit. Its crossing must be the final receipt.
fn at_receipt<T>(
    state: &GameState,
    source: ObjectId,
    run: impl Fn(&mut GameState) -> T,
    receipt: impl Fn(&CommittedEvent) -> bool,
) -> ((GameState, T), (GameState, T)) {
    let mut pilot = state.clone();
    start_at(&mut pilot, 0);
    run(&mut pilot);
    let cost = steps_since_decision_v1(&pilot);
    let mut fit = state.clone();
    start_at(&mut fit, STEP_BOUND_V1 - cost);
    let completed = run(&mut fit);
    assert_eq!(steps_since_decision_v1(&fit), STEP_BOUND_V1);
    assert_eq!(fit.engine.halted, None);

    let (_, (mut crossed, (stopped, late))) = around_receipt(
        state,
        |state| {
            late_charges_v1::take();
            let result = run(state);
            (result, late_charges_v1::take())
        },
        receipt,
    );
    assert!(late.is_empty(), "charges after the crossing: {late:?}");
    assert_eq!(steps_since_decision_v1(&crossed), STEP_BOUND_V1 + 1);
    assert_eq!(
        crossed.engine.halted,
        Some((UnsupportedMechanic::StepBoundExceeded, source))
    );
    let len = crossed.engine.event_history.len();
    assert_eq!(
        crossed_terminal_v1(&mut crossed),
        Some(Decision::Halted {
            mechanic: UnsupportedMechanic::StepBoundExceeded,
            source,
        })
    );
    assert_eq!(crossed.engine.event_history.len(), len);
    ((fit, completed), (crossed, stopped))
}

#[test]
fn exile_links_and_swords_life_gain_require_the_move() {
    use crate::eternal_cube_c9a_v1::C9aOpV1;
    use crate::eternal_legacy_e5b_v1::E5bOpV1;
    use crate::eternal_lurrus_v1::LurrusOpV1;
    use crate::eternal_premodern_p1b_v1::P1bOpV1;

    for (name, op) in [
        (
            "Aang, Swift Savior",
            EternalOpV1::C9aV1(C9aOpV1::AangAirbendV1),
        ),
        (
            "Phelia, Exuberant Shepherd",
            EternalOpV1::E5bV1(E5bOpV1::PheliaExileV1),
        ),
        ("Parallax Wave", EternalOpV1::P1bV1(P1bOpV1::WaveExileV1)),
        (
            "Swords to Plowshares",
            EternalOpV1::LurrusV1(LurrusOpV1::ExileTargetCreatureGainPowerV1),
        ),
    ] {
        let mut state = world();
        let source = if name == "Swords to Plowshares" {
            spell(&mut state, name)
        } else {
            put(&mut state, P0, name, Zone::Battlefield)
        };
        let victim = put(&mut state, P1, "Llanowar Elves", Zone::Battlefield);
        let kind = match name {
            "Swords to Plowshares" => StackItemKind::Spell,
            "Parallax Wave" => StackItemKind::ActivatedAbility,
            _ => StackItemKind::TriggeredAbility,
        };
        let ctx = context(&state, source, kind, &[Target::Object(victim)]);
        let ((fit, _), (crossed, _)) = at_receipt(
            &state,
            source,
            |state| eternal_cards_v1::execute(&op, &ctx, state),
            moved(victim, Zone::Exile),
        );
        match op {
            EternalOpV1::LurrusV1(_) => {
                assert_eq!(fit.players[1].life, state.players[1].life + 1);
                assert_eq!(crossed.players[1].life, state.players[1].life);
            }
            EternalOpV1::C9aV1(_) => {
                assert_eq!(fit.engine.exile_play_permissions.len(), 1);
                assert!(crossed.engine.exile_play_permissions.is_empty());
                assert!(crossed
                    .eternal_v1
                    .as_ref()
                    .is_none_or(|e| e.c9a.airbent_exiled.is_empty()));
            }
            EternalOpV1::E5bV1(_) => {
                assert_eq!(fit.eternal_v1.as_ref().unwrap().e5b.phelia_returns.len(), 1);
                assert!(crossed
                    .eternal_v1
                    .as_ref()
                    .is_none_or(|e| e.e5b.phelia_returns.is_empty()));
            }
            EternalOpV1::P1bV1(_) => {
                assert_eq!(fit.eternal_v1.as_ref().unwrap().p1b.wave_exiles.len(), 1);
                assert!(crossed
                    .eternal_v1
                    .as_ref()
                    .is_none_or(|e| e.p1b.wave_exiles.is_empty()));
            }
            _ => unreachable!(),
        }
    }
}

#[test]
fn phelia_return_stops_before_adding_a_counter() {
    use crate::eternal_legacy_e5b_v1::{execute, E5bOpV1};
    let mut state = world();
    let source = put(
        &mut state,
        P0,
        "Phelia, Exuberant Shepherd",
        Zone::Battlefield,
    );
    let card = put(&mut state, P0, "Llanowar Elves", Zone::Exile);
    let ctx = context(&state, source, StackItemKind::TriggeredAbility, &[]);
    let op = E5bOpV1::PheliaReturnV1 {
        card: link(&state, card),
    };
    let ((fit, ()), (crossed, ())) = at_receipt(
        &state,
        source,
        |state| execute(&op, &ctx, state),
        moved(card, Zone::Battlefield),
    );
    assert_eq!(fit.objects.get(source).counters.plus1_plus1, 1);
    assert_eq!(crossed.objects.get(source).counters.plus1_plus1, 0);
}

#[test]
fn nadu_stops_before_revealing_the_new_hand_card() {
    use crate::eternal_cube_c9b_v1::{execute, C9bOpV1};
    let mut state = world();
    let source = put(&mut state, P0, "Nadu, Winged Wisdom", Zone::Battlefield);
    let top = put(&mut state, P0, "Lightning Bolt", Zone::Library);
    let ctx = context(&state, source, StackItemKind::TriggeredAbility, &[]);
    let ((fit, ()), (crossed, ())) = at_receipt(
        &state,
        source,
        |state| execute(&C9bOpV1::NaduTriggerV1, &ctx, state),
        moved(top, Zone::Hand),
    );
    assert_eq!(hand_reveals(&fit, top), 1);
    assert_eq!(hand_reveals(&crossed, top), 0);
}

#[test]
fn serra_paragon_stops_before_gaining_life() {
    use crate::eternal_cube_c9b_v1::{execute, C9bOpV1};
    let mut state = world();
    let source = put(&mut state, P0, "Serra Paragon", Zone::Battlefield);
    let dead = put(&mut state, P0, "Llanowar Elves", Zone::Graveyard);
    let ctx = context(&state, source, StackItemKind::TriggeredAbility, &[]);
    let op = C9bOpV1::SerraParagonDiesV1 {
        dead: link(&state, dead),
    };
    let ((fit, ()), (crossed, ())) = at_receipt(
        &state,
        source,
        |state| execute(&op, &ctx, state),
        moved(dead, Zone::Exile),
    );
    assert_eq!(fit.players[0].life, state.players[0].life + 2);
    assert_eq!(crossed.players[0].life, state.players[0].life);
}

#[test]
fn grist_stops_at_token_creation_and_at_the_insect_mill() {
    use crate::eternal_cube_c9c_v1::{execute, C9cOpV1};
    let mut state = world();
    let source = put(&mut state, P0, "Grist, the Hunger Tide", Zone::Hand);
    crate::event::try_propose_and_commit(
        &mut state,
        crate::event::ProposedEvent::zone_change(source, Zone::Battlefield),
    )
    .unwrap();
    let insect = put(&mut state, P0, "Grist, the Hunger Tide", Zone::Library);
    let next = put(&mut state, P0, "Forest", Zone::Library);
    let ctx = context(&state, source, StackItemKind::ActivatedAbility, &[]);
    let run = |state: &mut GameState| execute(&C9cOpV1::GristPlusOneV1, &ctx, state);
    let ((fit, ()), (token_crossed, ())) = at_receipt(&state, source, run, |event| {
        matches!(event, CommittedEvent::CreateToken { .. })
    });
    assert_eq!(fit.objects.get(next).zone, Zone::Graveyard);
    assert_eq!(crate::planeswalker_v1::loyalty(&fit, source), Some(4));
    assert_eq!(token_crossed.objects.get(insect).zone, Zone::Library);
    let (_, (mill_crossed, ())) = at_receipt(&state, source, run, moved(insect, Zone::Graveyard));
    assert_eq!(mill_crossed.objects.get(next).zone, Zone::Library);
    assert_eq!(
        crate::planeswalker_v1::loyalty(&mill_crossed, source),
        crate::planeswalker_v1::loyalty(&state, source)
    );
}

#[test]
fn tamiyo_stops_before_milling_the_other_revealed_cards() {
    use crate::eternal_cube_c9c_v1::{execute, C9cOpV1};
    let mut state = world();
    let source = put(
        &mut state,
        P0,
        "Tamiyo, Collector of Tales",
        Zone::Battlefield,
    );
    let named = put(&mut state, P0, "Lightning Bolt", Zone::Library);
    let other = put(&mut state, P0, "Forest", Zone::Library);
    let ctx = context(&state, source, StackItemKind::ActivatedAbility, &[]);
    let op = C9cOpV1::TamiyoPlusOneNamedV1 {
        named: state.objects.get(named).card_def,
    };
    let ((fit, ()), (crossed, ())) = at_receipt(
        &state,
        source,
        |state| execute(&op, &ctx, state),
        moved(named, Zone::Hand),
    );
    assert_eq!(fit.objects.get(other).zone, Zone::Graveyard);
    assert_eq!(crossed.objects.get(other).zone, Zone::Library);
}

fn run_choice(
    state: &mut GameState,
    ctx: &Resolving,
    kind: crate::eternal_cards_v1::e3::E3ChoiceKindV1,
    selected: ObjectId,
) -> (Result<bool, String>, EffectContinuation) {
    use crate::eternal_cards_v1::e3::{finish_selection, E3ChoiceV1};
    let mut pending = held(ctx);
    let targets = [Target::Object(selected)];
    let choice = E3ChoiceV1 {
        kind,
        player: P0,
        candidates: targets.to_vec(),
        bindings: vec![binding(state, selected)],
        min: 0,
        max: 1,
        ordered: false,
        path: vec![],
        remaining: vec![],
    };
    let result = finish_selection(state, &mut pending, &choice, &targets);
    (result, pending)
}

fn shuffle_count(state: &GameState) -> usize {
    state.observation_journal.notes().iter().filter(|note|
        matches!(note.kind, ObservationNoteKindV1::LibraryRandomized { owner } if owner == P0)
    ).count()
}

#[test]
fn spellbinder_stops_before_permission_and_the_surcharge_link() {
    use crate::eternal_cards_v1::e3::E3ChoiceKindV1;
    use crate::eternal_cube_c8c_v1::C8cChoiceV1;
    let mut state = world();
    let source = put(&mut state, P0, "Elite Spellbinder", Zone::Battlefield);
    let card = put(&mut state, P1, "Lightning Bolt", Zone::Hand);
    let ctx = context(&state, source, StackItemKind::TriggeredAbility, &[]);
    let kind = E3ChoiceKindV1::C8cV1(C8cChoiceV1::SpellbinderExileV1);
    let ((fit, (done, _)), (crossed, (stopped, _))) = at_receipt(
        &state,
        source,
        |s| run_choice(s, &ctx, kind.clone(), card),
        moved(card, Zone::Exile),
    );
    assert_eq!(done, Ok(false));
    assert!(stopped.is_err());
    assert_eq!(fit.engine.exile_play_permissions.len(), 1);
    assert_eq!(
        fit.eternal_v1
            .as_ref()
            .unwrap()
            .c8c
            .spellbinder_exiled
            .len(),
        1
    );
    assert!(crossed.engine.exile_play_permissions.is_empty());
    assert!(crossed
        .eternal_v1
        .as_ref()
        .is_none_or(|e| e.c8c.spellbinder_exiled.is_empty()));
}

#[test]
fn grist_sacrifice_stops_before_the_reflexive_trigger() {
    use crate::eternal_cards_v1::e3::E3ChoiceKindV1;
    use crate::eternal_cube_c9c_v1::C9cChoiceV1;
    let mut state = world();
    let source = put(&mut state, P0, "Grist, the Hunger Tide", Zone::Battlefield);
    let victim = put(&mut state, P0, "Llanowar Elves", Zone::Battlefield);
    let ctx = context(&state, source, StackItemKind::ActivatedAbility, &[]);
    let kind = E3ChoiceKindV1::C9cV1(C9cChoiceV1::GristSacrificeV1);
    let run = |s: &mut GameState| run_choice(s, &ctx, kind.clone(), victim);
    let ((fit, (done, _)), (crossed, (stopped, _))) =
        at_receipt(&state, source, run, moved(victim, Zone::Graveyard));
    assert_eq!(done, Ok(false));
    assert!(stopped.is_err());
    assert_eq!(fit.engine.pending_triggers.len(), 1);
    assert!(crossed.engine.pending_triggers.is_empty());
    let (_, (marked, _)) = at_receipt(
        &state,
        source,
        run,
        |ev| matches!(ev, CommittedEvent::Sacrificed { object, .. } if *object == victim),
    );
    assert_eq!(marked.objects.get(victim).zone, Zone::Battlefield);
}

#[test]
fn nissa_and_ugin_searches_stop_before_the_shuffle() {
    use crate::eternal_cards_v1::e3::E3ChoiceKindV1;
    use crate::eternal_cube_c9c_v1::C9cChoiceV1;
    use crate::eternal_e5a_v1::E5aChoiceV1;
    for (name, selected, destination, kind) in [
        (
            "Nissa, Who Shakes the World",
            "Forest",
            Zone::Battlefield,
            E3ChoiceKindV1::C9cV1(C9cChoiceV1::NissaSearchForestsV1),
        ),
        (
            "Ugin, Eye of the Storms",
            "Sol Ring",
            Zone::Exile,
            E3ChoiceKindV1::E5aV1(E5aChoiceV1::UginSearchV1),
        ),
    ] {
        let mut state = world();
        let source = put(&mut state, P0, name, Zone::Battlefield);
        let card = put(&mut state, P0, selected, Zone::Library);
        put(&mut state, P0, "Island", Zone::Library);
        let ctx = context(&state, source, StackItemKind::ActivatedAbility, &[]);
        let ((fit, (done, _)), (crossed, (stopped, _))) = at_receipt(
            &state,
            source,
            |s| run_choice(s, &ctx, kind.clone(), card),
            moved(card, destination),
        );
        assert_eq!(done, Ok(false));
        assert!(stopped.is_err());
        assert_eq!(shuffle_count(&fit), 1);
        assert_eq!(shuffle_count(&crossed), 0);
        if destination == Zone::Exile {
            assert_eq!(fit.engine.exile_play_permissions.len(), 1);
            assert!(crossed.engine.exile_play_permissions.is_empty());
        }
    }
}

#[test]
fn rumble_stops_before_moving_the_remaining_cards() {
    use crate::eternal_cards_v1::e3::E3ChoiceKindV1;
    use crate::eternal_pauper_e6b_v1::E6bChoiceV1;
    let mut state = world();
    let source = spell(&mut state, "Malevolent Rumble");
    let chosen = put(&mut state, P0, "Llanowar Elves", Zone::Library);
    let other = put(&mut state, P0, "Island", Zone::Library);
    let ctx = context(&state, source, StackItemKind::Spell, &[]);
    let kind = E3ChoiceKindV1::E6bV1(E6bChoiceV1::RumblePickV1 {
        revealed: vec![binding(&state, chosen), binding(&state, other)],
    });
    let ((fit, (done, _)), (crossed, (stopped, _))) = at_receipt(
        &state,
        source,
        |s| run_choice(s, &ctx, kind.clone(), chosen),
        moved(chosen, Zone::Hand),
    );
    assert_eq!(done, Ok(false));
    assert!(stopped.is_err());
    assert_eq!(fit.objects.get(other).zone, Zone::Graveyard);
    assert_eq!(crossed.objects.get(other).zone, Zone::Library);
}

fn run_frame(
    state: &mut GameState,
    ctx: &Resolving,
    op: &EternalOpV1,
) -> (Result<bool, String>, EffectContinuation) {
    let mut pending = held(ctx);
    let result = crate::eternal_cards_v1::e3::drive(state, &mut pending, op, Vec::new());
    (result, pending)
}

#[test]
fn boomerang_stops_before_staging_a_draw() {
    use crate::eternal_e9b_v1::E9bOpV1;
    let mut state = world();
    let source = spell(&mut state, "Boomerang Basics");
    let target = put(&mut state, P0, "Island", Zone::Battlefield);
    let ctx = context(
        &state,
        source,
        StackItemKind::Spell,
        &[Target::Object(target)],
    );
    let op = EternalOpV1::E9bV1(E9bOpV1::BoomerangBasicsV1);
    let ((_, (done, fit)), (_, (stopped, crossed))) = at_receipt(
        &state,
        source,
        |s| run_frame(s, &ctx, &op),
        moved(target, Zone::Hand),
    );
    assert_eq!(done, Ok(false));
    assert!(stopped.is_err());
    assert_eq!(fit.frames.len(), 1);
    assert!(crossed.frames.is_empty());
}

#[test]
fn barrowgoyf_and_crabomination_stop_before_offering_a_choice() {
    use crate::eternal_cube_c9a_v1::C9aOpV1;
    use crate::eternal_e9b_v1::E9bOpV1;
    for (name, op, destination) in [
        (
            "Barrowgoyf",
            EternalOpV1::E9bV1(E9bOpV1::BarrowgoyfMillV1 { amount: 1 }),
            Zone::Graveyard,
        ),
        (
            "Crabomination",
            EternalOpV1::C9aV1(C9aOpV1::CrabominationEtbV1),
            Zone::Exile,
        ),
    ] {
        let mut state = world();
        let (source, card) = if destination == Zone::Exile {
            let source = put(&mut state, P0, name, Zone::Hand);
            let card = put(&mut state, P1, "Sol Ring", Zone::Hand);
            state.players[0].mana_pool[ManaColor::B.pool_index()] = 2;
            state.players[0].mana_pool[ManaColor::C.pool_index()] = 4;
            engine::issue_and_step_for_test(&mut state, Action::CastSpell(source)).unwrap();
            (source, card)
        } else {
            let source = put(&mut state, P0, name, Zone::Battlefield);
            let card = put(&mut state, P0, "Llanowar Elves", Zone::Library);
            put(&mut state, P1, "Lightning Bolt", Zone::Graveyard);
            state.step = Step::DeclareAttackers;
            engine::issue_and_step_for_test(&mut state, Action::DeclareAttackers(vec![source]))
                .unwrap();
            (source, card)
        };
        let ctx = live_trigger_context(&mut state, source);
        let ((_, (done, fit, _)), (_, (stopped, crossed, work))) = at_receipt(
            &state,
            source,
            |state| {
                late_writes_v1::take();
                let (result, pending) = run_frame(state, &ctx, &op);
                (result, pending, late_writes_v1::take())
            },
            moved(card, destination),
        );
        if destination == Zone::Exile {
            assert!(!work.contains(&"Crabomination castable roster"), "{work:?}");
        }
        assert_eq!(done, Ok(true));
        assert!(stopped.is_err());
        assert!(fit.choice.is_some());
        assert!(crossed.choice.is_none());
    }
}

#[test]
fn companion_and_foretell_stop_at_the_special_action_source() {
    use crate::eternal_lurrus_v1::{add_companions, put_companion_into_hand};
    use crate::eternal_pauper_e6a_v1::foretell;
    use crate::mana::ManaColor;
    let mut state = world();
    state.players[0].mana_pool[ManaColor::C.pool_index()] = 3;
    add_companions(
        &mut state,
        [card_id_by_name("Lutri, the Spellchaser"), None],
    );
    let companion = state.exile[0];
    let ((fit, done), (crossed, stopped)) = at_receipt(
        &state,
        companion,
        |s| put_companion_into_hand(s, P0, companion),
        moved(companion, Zone::Hand),
    );
    done.unwrap();
    assert!(stopped.is_err());
    // The public move itself reveals the arrival. Only success records the extra companion reveal.
    assert_eq!(
        hand_reveals(&fit, companion),
        hand_reveals(&crossed, companion) + 1
    );

    let card = put(&mut state, P0, "Delayed Blast Fireball", Zone::Hand);
    let ((fit, done), (crossed, stopped)) = at_receipt(
        &state,
        card,
        |s| foretell(s, P0, card),
        moved(card, Zone::Exile),
    );
    done.unwrap();
    assert!(stopped.is_err());
    assert!(fit.objects.get(card).v4.face_down_v1.is_some());
    assert!(crossed.objects.get(card).v4.face_down_v1.is_none());
    assert!(crossed.engine.exile_play_permissions.is_empty());
}

#[test]
fn endurance_stops_before_randomizing_the_bottom_segment() {
    use crate::eternal_legacy_e9a_v1::{execute, E9aOpV1};
    let mut state = world();
    let source = put(&mut state, P0, "Endurance", Zone::Battlefield);
    let first = put(&mut state, P1, "Island", Zone::Graveyard);
    let second = put(&mut state, P1, "Mountain", Zone::Graveyard);
    let ctx = context(
        &state,
        source,
        StackItemKind::TriggeredAbility,
        &[Target::Player(P1)],
    );
    let ((fit, ()), (crossed, ())) = at_receipt(
        &state,
        source,
        |s| execute(&E9aOpV1::EnduranceV1, &ctx, s),
        moved(second, Zone::Library),
    );
    assert_eq!(fit.objects.get(first).zone, Zone::Library);
    assert_ne!(fit.legacy_rng(), state.legacy_rng());
    assert_eq!(crossed.legacy_rng(), state.legacy_rng());
}

#[test]
fn vaultborn_stops_before_clearing_modifiers_or_recording_provenance() {
    use crate::copy_entry_v1::ProvenanceV1;
    use crate::eternal_cube_c8b_v1::{execute, C8bOpV1};
    use crate::event::{self, ProposedEvent};
    let mut state = world();
    let source = put(&mut state, P0, "Vaultborn Tyrant", Zone::Battlefield);
    let ctx = context(&state, source, StackItemKind::TriggeredAbility, &[]);
    event::try_propose_and_commit(
        &mut state,
        ProposedEvent::zone_change(source, Zone::Graveyard),
    )
    .unwrap();
    let ((fit, ()), (crossed, ())) = at_receipt(
        &state,
        source,
        |s| execute(&C8bOpV1::VaultbornDeathCopyV1, &ctx, s),
        |ev| matches!(ev, CommittedEvent::CreateToken { .. }),
    );
    assert!(fit
        .eternal_v1
        .as_ref()
        .unwrap()
        .c8b
        .pending_token_mods
        .is_none());
    assert!(crossed
        .eternal_v1
        .as_ref()
        .unwrap()
        .c8b
        .pending_token_mods
        .is_some());
    let has_provenance = |s: &GameState| {
        s.engine.event_history.iter().any(|ev| {
            matches!(ev, CommittedEvent::CopyEntryProvenanceV1 { journal }
            if matches!(journal.as_ref(), ProvenanceV1::TokenCopyCreated { .. }))
        })
    };
    assert!(has_provenance(&fit));
    assert!(!has_provenance(&crossed));
}

#[test]
fn springheart_propagates_a_copy_crossing_before_the_fallback_insect() {
    use crate::eternal_cube_c8b_v1::C8bOpV1;
    use crate::mana::ManaColor;
    let mut state = world();
    let source = put(&mut state, P0, "Springheart Nantuko", Zone::Battlefield);
    let host = put(&mut state, P0, "Llanowar Elves", Zone::Battlefield);
    state.objects.get_mut(source).v4.attached_to = Some(link(&state, host));
    state.objects.get_mut(host).attachments.push(source);
    state.players[0].mana_pool[ManaColor::G.pool_index()] = 2;
    let ctx = context(&state, source, StackItemKind::TriggeredAbility, &[]);
    let op = EternalOpV1::C8bV1(C8bOpV1::SpringheartPayAndCopyV1 {
        host: link(&state, host),
    });
    let ((fit, (done, _)), (crossed, (stopped, _))) = at_receipt(
        &state,
        source,
        |s| run_frame(s, &ctx, &op),
        |ev| matches!(ev, CommittedEvent::CreateToken { .. }),
    );
    assert_eq!(done, Ok(false));
    assert!(stopped.is_err());
    for scene in [&fit, &crossed] {
        assert_eq!(
            scene.players[0]
                .battlefield
                .iter()
                .filter(|&&id| scene.objects.get(id).v4.is_token)
                .count(),
            1
        );
    }
}

#[test]
fn outcome_stops_before_counting_arrivals_and_drawing_in_both_interpreters() {
    use crate::eternal_vintage_v1::{self, VintageOpV1};
    use crate::state::{CastMethodV4, StackSourceContractV4};
    let mut state = world();
    let source = spell(&mut state, "Paradoxical Outcome");
    let permanent = put(&mut state, P0, "Sol Ring", Zone::Battlefield);
    let draw = put(&mut state, P0, "Forest", Zone::Library);
    let ctx = context(
        &state,
        source,
        StackItemKind::Spell,
        &[Target::Object(permanent)],
    );
    let op = VintageOpV1::ParadoxicalOutcomeV1;
    for resumable in [false, true] {
        let run =
            |s: &mut GameState| {
                if resumable {
                    let mut pending = held(&ctx);
                    pending.resolving_item.v4.source_contract = Some(
                        StackSourceContractV4::capture(s, source, CastMethodV4::Normal),
                    );
                    eternal_vintage_v1::paradoxical_outcome_v1::begin(s, &mut pending, &[])
                } else {
                    eternal_vintage_v1::execute(&op, &ctx, s);
                    Ok(())
                }
            };
        let ((fit, done), (crossed, stopped)) =
            at_receipt(&state, source, run, moved(permanent, Zone::Hand));
        done.unwrap();
        if resumable {
            assert!(stopped.is_err());
        }
        assert_eq!(fit.objects.get(draw).zone, Zone::Hand);
        assert_eq!(crossed.objects.get(draw).zone, Zone::Library);
        assert!(crossed.eternal_owned_draw_progress_v1.is_none());
    }
}

#[test]
fn paid_swords_keeps_its_source_when_it_exposes_a_lower_spell() {
    use crate::engine::{self, Action};
    use crate::mana::ManaColor;

    let mut state = world();
    let lower_spell = put(&mut state, P0, "Sol Ring", Zone::Hand);
    let swords = put(&mut state, P0, "Swords to Plowshares", Zone::Hand);
    let victim = put(&mut state, P1, "Llanowar Elves", Zone::Battlefield);
    put(&mut state, P1, "Llanowar Elves", Zone::Battlefield);
    state.players[0].mana_pool[ManaColor::W.pool_index()] = 2;
    for action in [
        Action::CastSpell(lower_spell),
        Action::CastSpell(swords),
        Action::ChooseTarget(Target::Object(victim)),
        Action::Pass,
        Action::Pass,
    ] {
        engine::issue_and_step_for_test(&mut state, action).unwrap();
    }
    assert_eq!(state.stack.len(), 2);
    assert_eq!(state.stack[0].source, lower_spell);
    assert_eq!(state.stack[1].source, swords);
    let ((fit, next), (mut crossed, halted)) = at_receipt(
        &state,
        swords,
        engine::advance_until_decision_in_driver_v1,
        moved(victim, Zone::Exile),
    );
    assert!(matches!(next, Decision::CastSpellOrPass { .. }));
    assert_eq!(fit.players[1].life, state.players[1].life + 1);
    assert_eq!(crossed.players[1].life, state.players[1].life);
    assert_eq!(crossed.stack.last().unwrap().source, lower_spell);
    let terminal = Decision::Halted {
        mechanic: UnsupportedMechanic::StepBoundExceeded,
        source: swords,
    };
    assert_eq!(halted, terminal);
    let history = crossed.engine.event_history.clone();
    assert_eq!(engine::advance_until_decision(&mut crossed), terminal);
    assert_eq!(crossed.engine.event_history, history);
}

#[test]
fn flash_and_breach_stop_at_an_ordinary_creature_entry() {
    use crate::eternal_cards_v1::e3::E3ChoiceKindV1;
    use crate::eternal_cube_c9c_v1::C9cChoiceV1;
    use crate::eternal_e5a_v1::E5aChoiceV1;

    for (name, kind) in [
        ("Flash", E3ChoiceKindV1::E5aV1(E5aChoiceV1::FlashPutV1)),
        (
            "Through the Breach",
            E3ChoiceKindV1::C9cV1(C9cChoiceV1::ThroughTheBreachV1),
        ),
    ] {
        let mut state = world();
        let source = spell(&mut state, name);
        let creature = put(&mut state, P0, "Llanowar Elves", Zone::Hand);
        let ctx = context(&state, source, StackItemKind::Spell, &[]);
        let ((fit, (done, fit_pending)), (crossed, (stopped, crossed_pending))) = at_receipt(
            &state,
            source,
            |s| run_choice(s, &ctx, kind.clone(), creature),
            moved(creature, Zone::Battlefield),
        );
        assert_eq!(done, Ok(false));
        assert!(stopped.is_err());
        assert!(crossed_pending.frames.is_empty());
        if name == "Flash" {
            assert_eq!(fit_pending.frames.len(), 1);
        } else {
            let c9c = &fit.eternal_v1.as_ref().unwrap().c9c;
            assert_eq!(c9c.breach_haste.len(), 1);
            assert_eq!(c9c.breach_sacrifices.len(), 1);
            assert!(crossed.eternal_v1.as_ref().is_none_or(
                |e| e.c9c.breach_haste.is_empty() && e.c9c.breach_sacrifices.is_empty()
            ));
        }
    }
}

#[test]
fn oath_stops_at_an_ordinary_creature_entry_before_milling_the_prefix() {
    use crate::eternal_e5a_v1::E5aOpV1;
    let mut state = world();
    let source = put(&mut state, P0, "Oath of Druids", Zone::Battlefield);
    put(&mut state, P1, "Jackal Pup", Zone::Battlefield);
    let prefix = put(&mut state, P0, "Island", Zone::Library);
    let creature = put(&mut state, P0, "Llanowar Elves", Zone::Library);
    state.step = Step::Untap;
    let ctx = live_trigger_context(&mut state, source);
    let op = EternalOpV1::E5aV1(E5aOpV1::OathRevealV1 { player: P0 });
    let ((fit, (done, _)), (crossed, (stopped, work))) = at_receipt(
        &state,
        source,
        |state| {
            late_writes_v1::take();
            let (result, _) = run_frame(state, &ctx, &op);
            (result, late_writes_v1::take())
        },
        moved(creature, Zone::Battlefield),
    );
    assert!(!work.contains(&"Oath revealed prefix"), "{work:?}");
    assert_eq!(done, Ok(false));
    assert!(stopped.is_err());
    assert_eq!(fit.objects.get(prefix).zone, Zone::Graveyard);
    assert_eq!(crossed.objects.get(prefix).zone, Zone::Library);
}
