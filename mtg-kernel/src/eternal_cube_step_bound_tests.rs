//! Receipt-boundary tests for the Cube card dispatchers. The resolving stack
//! item is held outside the world, above a different spell still on the stack,
//! and its context comes from the driver's `engine::resolution_exec_ctx_v1`.

use crate::effect::{EffectContinuation, EffectObjectBinding, EffectOp, ExecCtx};
use crate::engine::{self, Action, Decision, UnsupportedMechanic};
use crate::eternal_cards_v1::{
    self,
    e3::{self, E3ChoiceKindV1, E3ChoiceV1},
    EternalOpV1,
};
use crate::eternal_cube_c1a_v1::C1aOpV1;
use crate::eternal_cube_c1c_v1::C1cChoiceV1;
use crate::eternal_cube_c3c_v1::C3cOpV1;
use crate::eternal_cube_c4a_v1::C4aOpV1;
use crate::eternal_cube_c4c_v1::C4cOpV1;
use crate::eternal_cube_c5a_v1::C5aOpV1;
use crate::eternal_cube_c5b_v1::{C5bChoiceV1, C5bOpV1};
use crate::eternal_cube_c5c_v1::C5cOpV1;
use crate::eternal_cube_c5d_v1::C5dOpV1;
use crate::eternal_cube_c6a_v1::C6aOpV1;
use crate::eternal_cube_c6c_v1::C6cOpV1;
use crate::eternal_cube_c7a_v1::{C7aChoiceV1, C7aOpV1};
use crate::eternal_cube_c7b_v1::C7bOpV1;
use crate::eternal_cube_c7c_v1::C7cOpV1;
use crate::eternal_cube_c8a_v1::{C8aChoiceV1, C8aOpV1};
use crate::event::CommittedEvent;
use crate::ids::{ObjectId, PlayerId};
use crate::mana::ManaColor;
use crate::policy_observation_v6::tests::{put, ready_state};
use crate::state::{
    AbilitySourceContractV4, GameState, ObjectLinkV4, StackItem, StackItemKind,
    StackTargetContractV4, Target, Zone,
};
use crate::step_bound_v1::{
    late_charges_v1, late_writes_v1,
    receipt_tests_v1::{around_receipt, start_at},
    steps_since_decision_v1, RECONSTRUCTION_CROSSED_V1, STEP_BOUND_V1,
};

const P0: PlayerId = PlayerId::P0;
const P1: PlayerId = PlayerId::P1;

struct Case {
    state: GameState,
    /// The resolving spell or ability.
    item: StackItem,
}

struct Outcome {
    state: GameState,
    held: EffectContinuation,
    late_work: Vec<&'static str>,
}

enum Operation {
    Leaf(EternalOpV1),
    Answer(E3ChoiceV1, Vec<Target>),
}

impl From<EternalOpV1> for Operation {
    fn from(op: EternalOpV1) -> Self {
        Self::Leaf(op)
    }
}

impl Operation {
    fn run(&self, state: &mut GameState, held: &mut EffectContinuation) -> Result<bool, String> {
        match self {
            Self::Leaf(op) if op.drives_in_resumable() => e3::drive(state, held, op, vec![]),
            Self::Leaf(op) => {
                // The crossing signal stays latched for the test's checks.
                let _ = eternal_cards_v1::execute(op, &held.ctx, state);
                Ok(false)
            }
            Self::Answer(choice, selected) => e3::finish_selection(state, held, choice, selected),
        }
    }
}

/// A free spell that stays on the stack under the resolving item.
fn spell_underneath(name: &str) -> (GameState, ObjectId) {
    let mut state = ready_state();
    put(&mut state, P1, "Island", Zone::Graveyard);
    let underneath = put(&mut state, P0, name, Zone::Hand);
    engine::issue_and_step_for_test(&mut state, Action::CastSpell(underneath)).unwrap();
    assert!(matches!(
        engine::advance_until_decision(&mut state),
        Decision::CastSpellOrPass { .. }
    ));
    assert!(state.engine.pending_cast.is_none());
    assert_eq!(state.stack.last().unwrap().source, underneath);
    (state, underneath)
}

/// The stack item of `source`'s resolving spell or ability. A nonspell item
/// is the production trigger candidate (`pending_trigger_stack_candidate`)
/// of a source-bound trigger, with the ability's kind. A spell item carries
/// no ability source contract and no inline program, as a cast spell does.
fn resolving_item(state: &GameState, source: ObjectId, kind: StackItemKind) -> StackItem {
    let contract = AbilitySourceContractV4::capture(state, source);
    let trigger = eternal_cards_v1::delayed_trigger(contract, P0, EffectOp::Sequence(vec![]));
    let mut item = engine::pending_trigger_stack_candidate(state, &trigger).unwrap();
    item.kind = kind;
    if kind == StackItemKind::Spell {
        item.inline_effect = None;
        item.v4.ability_source_contract = None;
    }
    item
}

/// The context the resolution driver builds for `item`. Its two driver
/// inputs have their defaults here, as in the driver for these fixtures: no
/// item program has a native damage op (so no Niv-Mizzet damage origin),
/// and every target still has its chosen copiable values (so no copy-legal
/// slot).
fn resolution_context(state: &GameState, item: &StackItem) -> ExecCtx {
    assert!(crate::event::niv_damage_origin_for_saved_item_v1(state, item).is_none());
    let legal = vec![true; item.targets.len()];
    assert!(engine::copy_legal_targets_v1(state, item, &legal).is_empty());
    engine::resolution_exec_ctx_v1(state, item, None, Vec::new())
}

impl Case {
    /// A spell for `Zone::Stack`, otherwise a triggered ability.
    fn new(name: &str, zone: Zone) -> Self {
        let kind = if zone == Zone::Stack {
            StackItemKind::Spell
        } else {
            StackItemKind::TriggeredAbility
        };
        Self::of_kind(name, zone, kind)
    }

    /// An activated (or loyalty) ability of a source in `zone`.
    fn activated(name: &str, zone: Zone) -> Self {
        Self::of_kind(name, zone, StackItemKind::ActivatedAbility)
    }

    fn of_kind(name: &str, zone: Zone, kind: StackItemKind) -> Self {
        // These cases call a dispatcher without the driver's resolving scope,
        // so the dispatcher itself must name its source. Over a Mox Diamond
        // each event is replayed, and the replay settles the crossing first:
        // only the driver's scope names the source there. The paid test below
        // covers that with the real driver.
        let (mut state, underneath) = spell_underneath("Mox Ruby");
        let source = if zone == Zone::Stack {
            let spell = put(&mut state, P0, name, Zone::Hand);
            assert_eq!(state.players[0].hand.pop(), Some(spell));
            state.objects.get_mut(spell).zone = Zone::Stack;
            spell
        } else {
            put(&mut state, P0, name, zone)
        };
        assert_ne!(source, ObjectId(0));
        assert_ne!(source, underneath);
        let item = resolving_item(&state, source, kind);
        Self { state, item }
    }

    fn source(&self) -> ObjectId {
        self.item.source
    }

    fn ctx(&self) -> ExecCtx {
        resolution_context(&self.state, &self.item)
    }

    fn target(&mut self, target: Target) {
        self.item.targets.push(target);
        self.item
            .v4
            .target_contracts
            .push(StackTargetContractV4::capture(&self.state, target));
    }

    fn held(&self) -> EffectContinuation {
        EffectContinuation {
            resolving_item: self.item.clone(),
            ctx: self.ctx(),
            frames: vec![],
            choice: None,
            answered_choice_guard: None,
        }
    }

    fn answer(
        &self,
        kind: E3ChoiceKindV1,
        candidates: &[ObjectId],
        selected: &[ObjectId],
    ) -> Operation {
        let selected: Vec<_> = selected.iter().copied().map(Target::Object).collect();
        let (min, max) = match &kind {
            E3ChoiceKindV1::C1cV1(_) => (1, 1),
            E3ChoiceKindV1::C5bV1(_) => (0, u16::try_from(candidates.len()).unwrap()),
            E3ChoiceKindV1::C6aGutSacrificeV1 | E3ChoiceKindV1::C7aV1(_) => (0, 1),
            E3ChoiceKindV1::C8aV1(C8aChoiceV1::EmeritusIdeationExileEightV1) => (8, 8),
            other => panic!("missing choice cardinality for {other:?}"),
        };
        let choice = E3ChoiceV1 {
            kind,
            player: P0,
            candidates: candidates.iter().copied().map(Target::Object).collect(),
            bindings: candidates
                .iter()
                .map(|&id| binding(&self.state, id))
                .collect(),
            min,
            max,
            ordered: false,
            path: vec![],
            remaining: vec![],
        };
        Operation::Answer(choice, selected)
    }

    fn boundary(
        &self,
        op: impl Into<Operation>,
        receipt: impl Fn(&CommittedEvent) -> bool,
    ) -> (Outcome, Outcome) {
        let op = op.into();
        let initial = self.held();
        let run = |state: &mut GameState| {
            late_writes_v1::take();
            let mut held = initial.clone();
            let result = op.run(state, &mut held);
            (held, result, late_writes_v1::take())
        };
        let mut control = self.state.clone();
        start_at(&mut control, 0);
        let (control_held, control_result, _) = run(&mut control);
        assert!(control_result.is_ok(), "{control_result:?}");
        assert_eq!(control.engine.halted, None);
        let cost = steps_since_decision_v1(&control);

        let mut fit = self.state.clone();
        start_at(&mut fit, STEP_BOUND_V1 - cost);
        let (fit_held, fit_result, fit_work) = run(&mut fit);
        assert_eq!(steps_since_decision_v1(&fit), STEP_BOUND_V1);
        assert_eq!(fit_result, control_result);
        assert_eq!(fit_held, control_held);
        assert_eq!(fit, control);

        let (_, (stopped, ((held, result, late_work), late))) = around_receipt(
            &self.state,
            |state| {
                late_charges_v1::take();
                let outcome = run(state);
                (outcome, late_charges_v1::take())
            },
            receipt,
        );
        assert!(late.is_empty(), "{late:?}");
        if !matches!(&op, Operation::Leaf(leaf) if !leaf.drives_in_resumable()) {
            assert_eq!(result.unwrap_err(), RECONSTRUCTION_CROSSED_V1);
        }
        assert_source(&stopped, self.source());
        (
            Outcome {
                state: fit,
                held: fit_held,
                late_work: fit_work,
            },
            Outcome {
                state: stopped,
                held,
                late_work,
            },
        )
    }
}

fn assert_source(state: &GameState, source: ObjectId) {
    assert_eq!(steps_since_decision_v1(state), STEP_BOUND_V1 + 1);
    assert_eq!(
        state.engine.halted,
        Some((UnsupportedMechanic::StepBoundExceeded, source))
    );
    let mut again = state.clone();
    assert_eq!(
        engine::advance_until_decision(&mut again),
        Decision::Halted {
            mechanic: UnsupportedMechanic::StepBoundExceeded,
            source
        }
    );
    assert_eq!(
        again.engine.event_history.len(),
        state.engine.event_history.len()
    );
}

fn binding(state: &GameState, object: ObjectId) -> EffectObjectBinding {
    let live = state.objects.get(object);
    EffectObjectBinding {
        object,
        expected_zone: live.zone,
        expected_zone_change_count: live.zone_change_count,
    }
}

fn link(state: &GameState, object: ObjectId) -> ObjectLinkV4 {
    ObjectLinkV4 {
        object,
        zone_change_count: state.objects.get(object).zone_change_count,
    }
}

fn moved(object: ObjectId, from: Zone, to: Zone) -> impl Fn(&CommittedEvent) -> bool {
    move |receipt| {
        matches!(receipt, CommittedEvent::ZoneChange {
        object: id, from: old, to: new, ..
    } if *id == object && *old == from && *new == to)
    }
}

fn tapped(object: ObjectId) -> impl Fn(&CommittedEvent) -> bool {
    move |receipt| matches!(receipt, CommittedEvent::Tap { object: id } if *id == object)
}

fn has_permission(state: &GameState, object: ObjectId) -> bool {
    state
        .engine
        .exile_play_permissions
        .iter()
        .any(|permission| permission.object == object)
}

#[test]
fn path_and_winds_stop_before_searching() {
    for (name, op, overload) in [
        ("Path to Exile", C1aOpV1::PathToExileV1, false),
        ("Winds of Abandon", C1aOpV1::WindsOfAbandonV1, false),
        ("Winds of Abandon", C1aOpV1::WindsOfAbandonOverloadV1, true),
    ] {
        let mut case = Case::new(name, Zone::Stack);
        let first = put(&mut case.state, P1, "Llanowar Elves", Zone::Battlefield);
        let second = put(&mut case.state, P1, "Llanowar Elves", Zone::Battlefield);
        if !overload {
            case.target(Target::Object(first));
        }
        let (fit, stopped) = case.boundary(
            EternalOpV1::C1aV1(op),
            moved(first, Zone::Battlefield, Zone::Exile),
        );
        assert_eq!(fit.held.frames.len(), 1);
        assert!(stopped.held.frames.is_empty());
        assert_eq!(stopped.state.objects.get(second).zone, Zone::Battlefield);
        if overload {
            assert_eq!(fit.state.objects.get(second).zone, Zone::Exile);
        }
    }
}

#[test]
fn iteration_hand_stops_before_offering_the_bottom_choice() {
    let mut case = Case::new("Expressive Iteration", Zone::Stack);
    let cards =
        ["Forest", "Island", "Swamp"].map(|name| put(&mut case.state, P0, name, Zone::Library));
    let looked = cards.iter().map(|&id| binding(&case.state, id)).collect();
    let op = case.answer(
        E3ChoiceKindV1::C1cV1(C1cChoiceV1::IterationHandV1 { looked }),
        &cards,
        &cards[..1],
    );
    let (fit, stopped) = case.boundary(op, moved(cards[0], Zone::Library, Zone::Hand));
    assert!(fit.held.choice.is_some());
    assert!(stopped.held.choice.is_none());
}

#[test]
fn iteration_exile_stops_before_permission_and_bottom_placement() {
    let mut case = Case::new("Expressive Iteration", Zone::Stack);
    let cards =
        ["Forest", "Island", "Swamp"].map(|name| put(&mut case.state, P0, name, Zone::Library));
    let looked = cards[..2]
        .iter()
        .map(|&id| binding(&case.state, id))
        .collect();
    let op = case.answer(
        E3ChoiceKindV1::C1cV1(C1cChoiceV1::IterationBottomV1 { looked }),
        &cards[..2],
        &cards[..1],
    );
    let (fit, stopped) = case.boundary(op, moved(cards[1], Zone::Library, Zone::Exile));
    assert!(has_permission(&fit.state, cards[1]));
    assert!(!has_permission(&stopped.state, cards[1]));
    assert_eq!(fit.state.players[0].library, [cards[2], cards[0]]);
    assert_eq!(stopped.state.players[0].library, [cards[0], cards[2]]);
}

#[test]
fn converter_stops_before_linking_or_creating_a_token() {
    let mut case = Case::new("Currency Converter", Zone::Battlefield);
    let card = put(&mut case.state, P0, "Forest", Zone::Graveyard);
    let exile = EternalOpV1::C3cV1(C3cOpV1::ConverterExileV1 {
        card,
        zone_change_count: 0,
    });
    let (fit, stopped) = case.boundary(exile, moved(card, Zone::Graveyard, Zone::Exile));
    assert_eq!(
        fit.state
            .eternal_v1
            .as_ref()
            .unwrap()
            .c3c
            .converter_exiled
            .len(),
        1
    );
    assert!(stopped
        .state
        .eternal_v1
        .as_ref()
        .is_none_or(|s| s.c3c.converter_exiled.is_empty()));

    case.state = fit.state;
    // The release is the Converter's activated ability.
    case.item = resolving_item(&case.state, case.source(), StackItemKind::ActivatedAbility);
    let before = case.state.players[0].battlefield.len();
    let release = EternalOpV1::C3cV1(C3cOpV1::ConverterReleaseV1);
    let (fit, stopped) = case.boundary(release, moved(card, Zone::Exile, Zone::Graveyard));
    assert_eq!(fit.state.players[0].battlefield.len(), before + 1);
    assert_eq!(stopped.state.players[0].battlefield.len(), before);
}

#[test]
fn kitten_stops_before_returning_the_card_from_exile() {
    let mut case = Case::new("Displacer Kitten", Zone::Battlefield);
    let ring = put(&mut case.state, P0, "Sol Ring", Zone::Battlefield);
    case.target(Target::Object(ring));
    let (fit, stopped) = case.boundary(
        EternalOpV1::C4aV1(C4aOpV1::KittenFlickerV1),
        moved(ring, Zone::Battlefield, Zone::Exile),
    );
    assert_eq!(fit.state.objects.get(ring).zone, Zone::Battlefield);
    assert_eq!(stopped.state.objects.get(ring).zone, Zone::Exile);
}

#[test]
fn bronco_stops_before_revealing_and_life_loss() {
    let mut case = Case::new("Caustic Bronco", Zone::Battlefield);
    let card = put(&mut case.state, P0, "Sol Ring", Zone::Library);
    let life = case.state.players[0].life;
    let (fit, stopped) = case.boundary(
        EternalOpV1::C4aV1(C4aOpV1::BroncoRevealV1),
        moved(card, Zone::Library, Zone::Hand),
    );
    assert_eq!(fit.state.players[0].life, life - 1);
    assert_eq!(stopped.state.players[0].life, life);
    assert!(fit
        .state
        .known_hand_cards(P1, P0)
        .iter()
        .any(|known| known.object == card));
    assert!(!stopped
        .state
        .known_hand_cards(P1, P0)
        .iter()
        .any(|known| known.object == card));
}

#[test]
fn sword_stops_before_attachment() {
    let mut case = Case::new("Sword of the Meek", Zone::Graveyard);
    let host = put(&mut case.state, P0, "Llanowar Elves", Zone::Battlefield);
    let sword = case.source();
    let (fit, stopped) = case.boundary(
        EternalOpV1::C4cV1(C4cOpV1::SwordReturnV1 {
            creature: host,
            zone_change_count: 0,
        }),
        moved(sword, Zone::Graveyard, Zone::Battlefield),
    );
    assert_eq!(
        fit.state.objects.get(sword).v4.attached_to,
        Some(link(&case.state, host))
    );
    assert!(stopped.state.objects.get(sword).v4.attached_to.is_none());
}

#[test]
fn curator_stops_before_linking_exile() {
    let mut case = Case::activated("Keen-Eyed Curator", Zone::Battlefield);
    let victim = put(&mut case.state, P1, "Lightning Bolt", Zone::Graveyard);
    case.target(Target::Object(victim));
    let (fit, stopped) = case.boundary(
        EternalOpV1::C5aV1(C5aOpV1::CuratorExileV1),
        moved(victim, Zone::Graveyard, Zone::Exile),
    );
    assert_eq!(
        fit.state
            .eternal_v1
            .as_ref()
            .unwrap()
            .c5a
            .curator_exiles
            .len(),
        1
    );
    assert!(stopped
        .state
        .eternal_v1
        .as_ref()
        .is_none_or(|s| s.c5a.curator_exiles.is_empty()));
}

#[test]
fn worldspine_carries_staged_work_without_installing_the_shuffle() {
    let mut case = Case::new("Worldspine Wurm", Zone::Graveyard);
    let source = case.source();
    for card in ["Plains", "Forest"] {
        put(&mut case.state, P0, card, Zone::Library);
    }
    let op = EternalOpV1::C5bV1(C5bOpV1::ShuffleSourceIntoLibraryV1);
    let ctx = case.ctx();
    let run = |state: &mut GameState| eternal_cards_v1::execute(&op, &ctx, state);
    let mut fit = case.state.clone();
    start_at(&mut fit, 0);
    let _ = run(&mut fit);
    let cost = steps_since_decision_v1(&fit);
    assert!((1..=128).contains(&cost));
    let receipt = moved(source, Zone::Graveyard, Zone::Library);
    // A crossed transaction discards its proposed receipts. Locate the charge
    // on a separate copy using the same public library insertion.
    let remaining = (0..cost)
        .find(|&remaining| {
            let mut staged = case.state.clone();
            start_at(&mut staged, STEP_BOUND_V1 - remaining);
            crate::event::try_propose_and_commit(
                &mut staged,
                crate::event::ProposedEvent::public_library_insert(
                    source,
                    crate::event::LibraryPlacement::Top,
                ),
            )
            .is_err()
                && staged.engine.event_history.last().is_some_and(&receipt)
        })
        .expect("the staged move crosses on its graveyard-to-library receipt");
    let mut exact = case.state.clone();
    start_at(&mut exact, STEP_BOUND_V1 - cost);
    let _ = run(&mut exact);
    assert_eq!(steps_since_decision_v1(&exact), STEP_BOUND_V1);
    assert_eq!(exact, fit);
    assert_eq!(exact.engine.halted, None);
    assert_ne!(exact.legacy_rng(), case.state.legacy_rng());

    let mut stopped = case.state.clone();
    start_at(&mut stopped, STEP_BOUND_V1 - remaining);
    late_charges_v1::take();
    let _ = run(&mut stopped);
    assert!(late_charges_v1::take().is_empty());
    assert_source(&stopped, source);
    assert_eq!(stopped.objects.get(source).zone, Zone::Graveyard);
    assert_eq!(stopped.players[0].library, case.state.players[0].library);
    assert_eq!(stopped.legacy_rng(), case.state.legacy_rng());
    assert_eq!(
        stopped.engine.event_history.len(),
        case.state.engine.event_history.len()
    );
}

#[test]
fn battlesphere_stops_before_the_next_myr_and_the_boost() {
    let mut case = Case::new("Myr Battlesphere", Zone::Battlefield);
    let cards = [0, 1].map(|_| put(&mut case.state, P0, "Myr Token", Zone::Battlefield));
    let op = case.answer(
        E3ChoiceKindV1::C5bV1(C5bChoiceV1::BattlesphereTapV1),
        &cards,
        &cards,
    );
    let (fit, stopped) = case.boundary(op, tapped(cards[0]));
    assert!(fit.state.objects.get(cards[1]).tapped);
    assert!(!stopped.state.objects.get(cards[1]).tapped);
    assert!(
        fit.state.engine.until_end_of_turn.len() > stopped.state.engine.until_end_of_turn.len()
    );
    assert_eq!(
        stopped.state.engine.until_end_of_turn,
        case.state.engine.until_end_of_turn
    );
}

#[test]
fn torsten_stops_before_bottoming_the_unselected_card() {
    let mut case = Case::new("Torsten, Founder of Benalia", Zone::Battlefield);
    let cards =
        ["Forest", "Swamp", "Island"].map(|name| put(&mut case.state, P0, name, Zone::Library));
    let revealed = cards[..2]
        .iter()
        .map(|&id| binding(&case.state, id))
        .collect();
    let op = case.answer(
        E3ChoiceKindV1::C5bV1(C5bChoiceV1::TorstenPickV1 { revealed }),
        &cards[..2],
        &cards[..1],
    );
    let (fit, stopped) = case.boundary(op, moved(cards[0], Zone::Library, Zone::Hand));
    assert_eq!(fit.state.players[0].library, [cards[2], cards[1]]);
    assert_eq!(stopped.state.players[0].library, [cards[1], cards[2]]);
}

#[test]
fn sunfall_stops_before_incubating() {
    let mut state = ready_state();
    let elf = put(&mut state, P1, "Llanowar Elves", Zone::Battlefield);
    let sunfall = put(&mut state, P0, "Sunfall", Zone::Hand);
    state.players[0].mana_pool[ManaColor::W.pool_index()] = 2;
    state.players[0].mana_pool[ManaColor::C.pool_index()] = 3;
    engine::issue_and_step_for_test(&mut state, Action::CastSpell(sunfall)).unwrap();
    assert!(matches!(
        engine::advance_until_decision(&mut state),
        Decision::CastSpellOrPass { .. }
    ));
    let item = state.stack.last().unwrap().clone();
    assert_eq!((item.source, item.kind), (sunfall, StackItemKind::Spell));
    let case = Case { state, item };
    let (fit, stopped) = case.boundary(
        EternalOpV1::C5cV1(C5cOpV1::SunfallV1),
        moved(elf, Zone::Battlefield, Zone::Exile),
    );
    let work = stopped.late_work;
    assert!(!work.contains(&"Sunfall exile tally"), "{work:?}");
    assert!(fit.late_work.is_empty(), "{:?}", fit.late_work);
    assert_eq!(fit.state.players[0].battlefield.len(), 1);
    assert!(stopped.state.players[0].battlefield.is_empty());
}

#[test]
fn fractured_identity_stops_before_copying_the_permanent() {
    let mut case = Case::new("Fractured Identity", Zone::Stack);
    let ring = put(&mut case.state, P1, "Sol Ring", Zone::Battlefield);
    case.target(Target::Object(ring));
    let (fit, stopped) = case.boundary(
        EternalOpV1::C5dV1(C5dOpV1::FracturedIdentityV1),
        moved(ring, Zone::Battlefield, Zone::Exile),
    );
    assert_eq!(fit.state.players[0].battlefield.len(), 1);
    assert!(stopped.state.players[0].battlefield.is_empty());
    assert!(stopped.held.choice.is_none());
}

#[test]
fn jar_exile_stops_before_revealing_or_marking_the_cards_face_down() {
    let mut case = Case::activated("Memory Jar", Zone::Graveyard);
    let first = put(&mut case.state, P0, "Island", Zone::Hand);
    let second = put(&mut case.state, P1, "Swamp", Zone::Hand);
    let (fit, stopped) = case.boundary(
        EternalOpV1::C5dV1(C5dOpV1::JarExileV1),
        moved(first, Zone::Hand, Zone::Exile),
    );
    assert!(fit.state.objects.get(first).v4.face_down_v1.is_some());
    assert!(stopped.state.objects.get(first).v4.face_down_v1.is_none());
    assert_eq!(stopped.state.objects.get(second).zone, Zone::Hand);
    assert_eq!(fit.state.eternal_v1.as_ref().unwrap().c5d.jars.len(), 1);
    assert!(stopped
        .state
        .eternal_v1
        .as_ref()
        .is_none_or(|s| s.c5d.jars.is_empty()));

    // The transient concealment marker also survives the crossing.
    let departure_is_named = |state: &GameState| {
        state
            .reveal_meaning_v3
            .clone()
            .departure(first, P0, "Island", Zone::Exile, true)
    };
    assert!(departure_is_named(&fit.state));
    assert!(!departure_is_named(&stopped.state));
}

#[test]
fn jar_return_stops_before_rewriting_receipt_visibility() {
    let mut case = Case::activated("Memory Jar", Zone::Graveyard);
    let card = put(&mut case.state, P0, "Forest", Zone::Hand);
    eternal_cards_v1::execute(
        &EternalOpV1::C5dV1(C5dOpV1::JarExileV1),
        &case.ctx(),
        &mut case.state,
    )
    .unwrap();
    // The return is the Jar's delayed triggered ability.
    case.item = resolving_item(&case.state, case.source(), StackItemKind::TriggeredAbility);
    let serial = case.state.eternal_v1.as_ref().unwrap().c5d.jars[0].serial;
    // Both players can see the card at departure. The Jar's return tail
    // ordinarily restricts the receipt to the owner after the batch.
    case.state
        .objects
        .get_mut(card)
        .v4
        .face_down_v1
        .as_mut()
        .unwrap()
        .lookers = 3;
    let (fit, stopped) = case.boundary(
        EternalOpV1::C5dV1(C5dOpV1::JarReturnV1 { serial }),
        moved(card, Zone::Exile, Zone::Hand),
    );
    let receipt = stopped.state.engine.event_history.len() - 1;
    assert_eq!(
        fit.state.observation_journal.visibility_v2(receipt, card),
        Some(1)
    );
    assert_eq!(
        stopped
            .state
            .observation_journal
            .visibility_v2(receipt, card),
        Some(3)
    );
}

#[test]
fn gut_stops_before_the_move_or_the_skeleton_frame() {
    let mut case = Case::new("Gut, True Soul Zealot", Zone::Battlefield);
    let ring = put(&mut case.state, P0, "Sol Ring", Zone::Battlefield);
    let answer = || case.answer(E3ChoiceKindV1::C6aGutSacrificeV1, &[ring], &[ring]);
    let (_, at_sacrifice) = case.boundary(
        answer(),
        |event| matches!(event, CommittedEvent::Sacrificed { object, .. } if *object == ring),
    );
    assert_eq!(at_sacrifice.state.objects.get(ring).zone, Zone::Battlefield);
    assert!(at_sacrifice.held.frames.is_empty());
    let (fit, at_move) = case.boundary(answer(), moved(ring, Zone::Battlefield, Zone::Graveyard));
    assert_eq!(fit.held.frames.len(), 1);
    assert!(at_move.held.frames.is_empty());
}

#[test]
fn fallen_shinobi_stops_before_granting_free_play() {
    let mut case = Case::new("Fallen Shinobi", Zone::Battlefield);
    let cards =
        ["Island", "Lightning Bolt"].map(|name| put(&mut case.state, P1, name, Zone::Library));
    let (fit, stopped) = case.boundary(
        EternalOpV1::C6aV1(C6aOpV1::FallenShinobiHitV1),
        moved(cards[1], Zone::Library, Zone::Exile),
    );
    for card in cards {
        assert!(has_permission(&fit.state, card));
        assert!(!has_permission(&stopped.state, card));
    }
}

#[test]
fn karn_stops_before_exiling_or_recording_silver() {
    let mut case = Case::activated("Karn, Scion of Urza", Zone::Battlefield);
    let hand = put(&mut case.state, P0, "Plains", Zone::Library);
    let other = put(&mut case.state, P0, "Island", Zone::Library);
    let op = EternalOpV1::C6cV1(C6cOpV1::KarnPartitionV1 {
        hand: link(&case.state, hand),
        exile: Some(link(&case.state, other)),
    });
    let (_, first) = case.boundary(op.clone(), moved(hand, Zone::Library, Zone::Hand));
    assert_eq!(first.state.objects.get(other).zone, Zone::Library);
    let (fit, second) = case.boundary(op, moved(other, Zone::Library, Zone::Exile));
    assert!(fit
        .state
        .eternal_v1
        .as_ref()
        .unwrap()
        .c6c_silver_cards
        .contains(&link(&fit.state, other)));
    assert!(second
        .state
        .eternal_v1
        .as_ref()
        .is_none_or(|s| s.c6c_silver_cards.is_empty()));
}

#[test]
fn jace_ultimate_stops_before_the_hand_batch_or_shuffle_frame() {
    let mut case = Case::activated("Jace, the Mind Sculptor", Zone::Battlefield);
    let library = put(&mut case.state, P1, "Plains", Zone::Library);
    let hand = put(&mut case.state, P1, "Island", Zone::Hand);
    case.target(Target::Player(P1));
    let op = EternalOpV1::C6cV1(C6cOpV1::ExileLibraryShuffleHandV1);
    let (_, first) = case.boundary(op.clone(), moved(library, Zone::Library, Zone::Exile));
    assert_eq!(first.state.objects.get(hand).zone, Zone::Hand);
    assert!(first.held.frames.is_empty());
    let (fit, second) = case.boundary(op, moved(hand, Zone::Hand, Zone::Library));
    assert_eq!(fit.held.frames.len(), 1);
    assert!(second.held.frames.is_empty());
}

#[test]
fn fanatic_stops_before_clearing_replaced_entry_markers() {
    for copy in [false, true] {
        let mut case = Case::new("Metamorphosis Fanatic", Zone::Battlefield);
        let priest = put(&mut case.state, P1, "Containment Priest", Zone::Battlefield);
        let name = if copy {
            "Phyrexian Metamorph"
        } else {
            "Llanowar Elves"
        };
        let card = put(&mut case.state, P0, name, Zone::Graveyard);
        case.target(Target::Object(card));
        let op = if copy {
            case.answer(
                E3ChoiceKindV1::C7aV1(C7aChoiceV1::FanaticMetamorphCopyV1 {
                    card: binding(&case.state, card),
                }),
                &[priest],
                &[priest],
            )
        } else {
            EternalOpV1::C7aV1(C7aOpV1::FanaticEntryV1).into()
        };
        let (fit, stopped) = case.boundary(op, moved(card, Zone::Graveyard, Zone::Exile));
        let before_cleanup = &stopped.state.eternal_v1.as_ref().unwrap().c7a;
        assert_eq!(
            before_cleanup.pending_lifelink_entry,
            Some(link(&case.state, card))
        );
        assert_eq!(before_cleanup.pending_metamorph_copy.is_some(), copy);
        let complete = &fit.state.eternal_v1.as_ref().unwrap().c7a;
        assert!(complete.pending_lifelink_entry.is_none());
        assert!(complete.pending_metamorph_copy.is_none());
    }
}

#[test]
fn chandra_stops_before_burning_the_opponent() {
    let mut case = Case::activated("Chandra, Torch of Defiance", Zone::Battlefield);
    let land = put(&mut case.state, P0, "Mountain", Zone::Library);
    // A stale paid-cast marker (Chandra is on the battlefield, not in exile
    // or on the stack): the ability prunes the markers after its exile.
    let stale = link(&case.state, case.source());
    case.state
        .eternal_v1
        .get_or_insert_with(Default::default)
        .c7a
        .chandra_paid_casts
        .push(stale);
    let life = case.state.players[1].life;
    let (fit, stopped) = case.boundary(
        EternalOpV1::C7aV1(C7aOpV1::ChandraExileCastOrBurnV1),
        moved(land, Zone::Library, Zone::Exile),
    );
    assert_eq!(fit.state.players[1].life, life - 2);
    assert_eq!(stopped.state.players[1].life, life);
    assert!(stopped.held.choice.is_none());
    assert!(fit
        .state
        .eternal_v1
        .as_ref()
        .unwrap()
        .c7a
        .chandra_paid_casts
        .is_empty());
    assert_eq!(
        stopped
            .state
            .eternal_v1
            .as_ref()
            .unwrap()
            .c7a
            .chandra_paid_casts,
        [stale]
    );
}

#[test]
fn scarlett_and_flameshape_stop_before_concealment_and_permission() {
    for (name, op, count, zone) in [
        (
            "Headliner Scarlett",
            C7aOpV1::ScarlettUpkeepExileV1,
            1,
            Zone::Battlefield,
        ),
        (
            "Gandalf, Goblins' Bane",
            C7aOpV1::FlameshapeV1,
            2,
            Zone::Stack,
        ),
    ] {
        let mut case = Case::new(name, zone);
        let cards =
            ["Mountain", "Forest"].map(|name| put(&mut case.state, P0, name, Zone::Library));
        let (fit, stopped) = case.boundary(
            EternalOpV1::C7aV1(op),
            moved(cards[count - 1], Zone::Library, Zone::Exile),
        );
        for &card in &cards[..count] {
            assert!(fit.state.objects.get(card).v4.face_down_v1.is_some());
            assert!(has_permission(&fit.state, card));
            assert!(stopped.state.objects.get(card).v4.face_down_v1.is_none());
            assert!(!has_permission(&stopped.state, card));
        }
    }
}

#[test]
fn urza_stops_before_granting_free_play() {
    let mut case = Case::activated("Urza, Lord High Artificer", Zone::Battlefield);
    let card = put(&mut case.state, P0, "Island", Zone::Library);
    let (fit, stopped) = case.boundary(
        EternalOpV1::C7bV1(C7bOpV1::UrzaShuffleExileTopPlayFreeV1),
        moved(card, Zone::Library, Zone::Exile),
    );
    assert!(has_permission(&fit.state, card));
    assert!(!has_permission(&stopped.state, card));
}

#[test]
fn jailer_stops_before_recording_the_exiled_incarnation() {
    let mut case = Case::new("Palace Jailer", Zone::Battlefield);
    let creature = put(&mut case.state, P1, "Llanowar Elves", Zone::Battlefield);
    case.target(Target::Object(creature));
    let (fit, stopped) = case.boundary(
        EternalOpV1::C7bV1(C7bOpV1::PalaceJailerExileV1),
        moved(creature, Zone::Battlefield, Zone::Exile),
    );
    assert_eq!(
        fit.state
            .eternal_v1
            .as_ref()
            .unwrap()
            .c7b
            .jailer_exiles
            .len(),
        1
    );
    assert!(stopped
        .state
        .eternal_v1
        .as_ref()
        .is_none_or(|s| s.c7b.jailer_exiles.is_empty()));
}

#[test]
fn black_widow_stops_before_the_next_card_and_cast_choice() {
    let mut case = Case::new("Black Widow, Super Spy", Zone::Battlefield);
    let cards =
        ["Island", "Lightning Bolt"].map(|name| put(&mut case.state, P1, name, Zone::Library));
    let (fit, stopped) = case.boundary(
        EternalOpV1::C7bV1(C7bOpV1::BlackWidowTriggerV1),
        moved(cards[0], Zone::Library, Zone::Exile),
    );
    assert_eq!(fit.state.objects.get(cards[1]).zone, Zone::Exile);
    assert_eq!(stopped.state.objects.get(cards[1]).zone, Zone::Library);
    assert_eq!(fit.held.frames.len(), 1);
    assert!(stopped.held.frames.is_empty());
}

#[test]
fn wasp_stops_before_the_ability_loss_effect() {
    let mut case = Case::new("The Wondrous Wasp", Zone::Battlefield);
    let creature = put(&mut case.state, P1, "Llanowar Elves", Zone::Battlefield);
    case.target(Target::Object(creature));
    let (fit, stopped) = case.boundary(EternalOpV1::C7cV1(C7cOpV1::WaspStingV1), tapped(creature));
    assert!(stopped.state.objects.get(creature).tapped);
    assert_eq!(
        fit.state.eternal_v1.as_ref().unwrap().c7c.wasp_stings.len(),
        1
    );
    assert!(stopped
        .state
        .eternal_v1
        .as_ref()
        .is_none_or(|s| s.c7c.wasp_stings.is_empty()));
}

#[test]
fn persist_stops_before_clearing_the_replaced_entry_marker() {
    let mut case = Case::new("Woodfall Primus", Zone::Battlefield);
    let primus = case.source();
    put(&mut case.state, P1, "Containment Priest", Zone::Battlefield);
    crate::event::try_propose_and_commit(
        &mut case.state,
        crate::event::ProposedEvent::zone_change(primus, Zone::Graveyard),
    )
    .unwrap();
    let (fit, stopped) = case.boundary(
        EternalOpV1::C7cV1(C7cOpV1::PersistReturnV1),
        moved(primus, Zone::Graveyard, Zone::Exile),
    );
    assert!(fit
        .state
        .eternal_v1
        .as_ref()
        .unwrap()
        .c7c
        .pending_persist_minus1
        .is_empty());
    assert_eq!(
        stopped
            .state
            .eternal_v1
            .as_ref()
            .unwrap()
            .c7c
            .pending_persist_minus1,
        [link(&case.state, primus)]
    );
}

#[test]
fn jace_stops_before_returning_transformed() {
    let mut case = Case::activated("Jace, Vryn's Prodigy", Zone::Battlefield);
    for _ in 0..5 {
        put(&mut case.state, P0, "Island", Zone::Graveyard);
    }
    let jace = case.source();
    let (fit, stopped) = case.boundary(
        EternalOpV1::C8aV1(C8aOpV1::JaceMaybeTransformV1),
        moved(jace, Zone::Battlefield, Zone::Exile),
    );
    assert_eq!(fit.state.objects.get(jace).zone, Zone::Battlefield);
    assert_eq!(fit.state.objects.get(jace).v4.face_index, 1);
    assert_eq!(stopped.state.objects.get(jace).zone, Zone::Exile);
}

#[test]
fn emeritus_stops_before_preparing_for_both_eight_card_routes() {
    for choose in [false, true] {
        let mut case = Case::new("Emeritus of Ideation", Zone::Battlefield);
        let count = if choose { 9 } else { 8 };
        let cards: Vec<_> = (0..count)
            .map(|_| put(&mut case.state, P0, "Island", Zone::Graveyard))
            .collect();
        let op = if choose {
            case.answer(
                E3ChoiceKindV1::C8aV1(C8aChoiceV1::EmeritusIdeationExileEightV1),
                &cards,
                &cards[..8],
            )
        } else {
            EternalOpV1::C8aV1(C8aOpV1::EmeritusIdeationExileEightV1).into()
        };
        let (fit, stopped) = case.boundary(op, moved(cards[7], Zone::Graveyard, Zone::Exile));
        assert_eq!(fit.state.eternal_v1.as_ref().unwrap().e7b.prepared.len(), 1);
        assert!(stopped
            .state
            .eternal_v1
            .as_ref()
            .is_none_or(|s| s.e7b.prepared.is_empty()));
        assert!(cards[..8]
            .iter()
            .all(|&card| stopped.state.objects.get(card).zone == Zone::Exile));
    }
}

/// Enter the actual resolution interval after both players have passed on a
/// paid spell. Each branch runs the normal automatic driver to its next decision.
fn paid_boundary(
    mut origin: GameState,
    spell: ObjectId,
    receipt: impl Fn(&CommittedEvent) -> bool,
) -> (GameState, Decision, GameState, Vec<&'static str>) {
    assert!(matches!(
        engine::advance_until_decision(&mut origin),
        Decision::CastSpellOrPass { .. }
    ));
    assert_eq!(origin.stack.last().unwrap().source, spell);
    engine::issue_and_step_for_test(&mut origin, Action::Pass).unwrap();
    engine::issue_and_step_for_test(&mut origin, Action::Pass).unwrap();
    assert_eq!(origin.engine.priority_passes, [true, true]);
    let advance = |state: &mut GameState| {
        late_charges_v1::take();
        late_writes_v1::take();
        let decision = engine::advance_until_decision_in_driver_v1(state);
        (decision, late_charges_v1::take(), late_writes_v1::take())
    };
    let mut control = origin.clone();
    start_at(&mut control, 0);
    let (expected, _, _) = advance(&mut control);
    assert!(control.engine.halted.is_none());
    let cost = steps_since_decision_v1(&control);
    let mut fit = origin.clone();
    start_at(&mut fit, STEP_BOUND_V1 - cost);
    assert_eq!(advance(&mut fit).0, expected);
    assert_eq!(steps_since_decision_v1(&fit), STEP_BOUND_V1);
    assert_eq!(fit, control);
    let (_, (stopped, (decision, late, writes))) = around_receipt(&origin, advance, receipt);
    assert!(late.is_empty(), "{late:?}");
    assert_eq!(
        decision,
        Decision::Halted {
            mechanic: UnsupportedMechanic::StepBoundExceeded,
            source: spell
        }
    );
    assert_source(&stopped, spell);
    (fit, expected, stopped, writes)
}

#[test]
fn paid_path_reports_the_instant_above_another_spell() {
    let (mut state, underneath) = spell_underneath("Mox Diamond");
    let caster = state.priority_player;
    let owner = caster.opponent();
    let forest = put(&mut state, owner, "Forest", Zone::Library);
    let elf = put(&mut state, owner, "Llanowar Elves", Zone::Battlefield);
    let path = put(&mut state, caster, "Path to Exile", Zone::Hand);
    state.players[caster.index()].mana_pool[ManaColor::W.pool_index()] = 1;
    engine::issue_and_step_for_test(&mut state, Action::CastSpell(path)).unwrap();
    engine::issue_and_step_for_test(&mut state, Action::ChooseTarget(Target::Object(elf))).unwrap();
    let (fit, decision, stopped, _) =
        paid_boundary(state, path, moved(elf, Zone::Battlefield, Zone::Exile));
    assert!(
        matches!(decision, Decision::ChooseEffectOption { player, option_count: 2, .. }
        | Decision::ChooseEffectTargets { player, .. } if player == owner)
    );
    assert!(fit.engine.pending_effect.is_some());
    assert!(stopped.engine.pending_effect.is_none());
    assert_eq!(stopped.objects.get(forest).zone, Zone::Library);
    assert_eq!(stopped.stack.last().unwrap().source, underneath);
}

#[test]
fn paid_pest_infestation_stops_during_the_two_target_batch() {
    let mut state = ready_state();
    let first = put(&mut state, P0, "Sol Ring", Zone::Battlefield);
    let second = put(&mut state, P1, "Mox Ruby", Zone::Battlefield);
    let spell = put(&mut state, P0, "Pest Infestation", Zone::Hand);
    state.players[0].mana_pool[ManaColor::G.pool_index()] = 1;
    state.players[0].mana_pool[ManaColor::C.pool_index()] = 4;
    // Targets come before X ("up to X" needs a payable X); then X equal to
    // the number of targets.
    engine::issue_and_step_for_test(&mut state, Action::CastSpell(spell)).unwrap();
    let targets = [first, second];
    let mut picked = 0;
    for _ in 0..16 {
        // The driver finishes the cast once its last choice is answered.
        let decision = engine::advance_until_decision(&mut state);
        if state.engine.pending_cast.is_none() {
            break;
        }
        let action = match &decision {
            Decision::ChooseTargets { legal_targets, .. } if picked < targets.len() => {
                let target = Target::Object(targets[picked]);
                assert!(legal_targets.contains(&target), "{decision:?}");
                picked += 1;
                Action::ChooseTarget(target)
            }
            Decision::ChooseTargets {
                can_finish: true, ..
            } => Action::FinishEffectSelection,
            // Option i announces X = minimum + i, and the minimum is the
            // number of chosen targets: option 0 is X equal to it.
            Decision::ChooseEffectOption { source, .. } if *source == spell => {
                Action::ChooseEffectOption(0)
            }
            _ => panic!(
                "unexpected decision casting Pest Infestation after {picked} targets: {decision:?}"
            ),
        };
        engine::step(&mut state, action).unwrap();
    }
    assert!(state.engine.pending_cast.is_none());
    assert_eq!(state.stack.last().map(|item| item.source), Some(spell));
    assert_eq!(state.stack.last().unwrap().v4.x_value, 2);
    let (fit, _, stopped, writes) = paid_boundary(
        state,
        spell,
        moved(first, Zone::Battlefield, Zone::Graveyard),
    );
    assert!(
        !writes.contains(&"Pest Infestation token setup"),
        "{writes:?}"
    );
    let token = crate::card_def::card_id_by_name("Pest Token").unwrap();
    let pests = |state: &GameState| {
        state
            .objects
            .iter()
            .filter(|(_, object)| object.card_def == token && object.zone == Zone::Battlefield)
            .count()
    };
    assert_eq!(pests(&fit), 4);
    assert_eq!(pests(&stopped), 0);
    assert_eq!(fit.objects.get(second).zone, Zone::Graveyard);
    assert_eq!(stopped.objects.get(first).zone, Zone::Graveyard);
    assert_eq!(stopped.objects.get(second).zone, Zone::Battlefield);
}
