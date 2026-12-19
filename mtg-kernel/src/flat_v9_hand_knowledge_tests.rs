//! By-name hand knowledge on the Cube EngineWindowsV1 scoring path.
//! The initial zones, incarnation counts, prior reveal and mana are synthetic.
//! The draw, Miracle reveal, stack, menus and answers use the engine. These
//! duplicate copies make no claim about reachability from a dealt Cube deck.

use super::*;
use crate::flat_policy_v2::{
    FlatDecisionBuffersV2, FlatDecisionEncoderV2, FlatDecisionV2, FlatObjectCoreV2,
    FlatObjectGroupV2 as Group, FlatObjectSourceKindV2 as Kind, FlatRelationPayloadV2 as Payload,
    FlatRelationRoleV2 as Role, FlatRelationV2, FlatRelativePlayerV2::Opponent,
    FlatScorerActionCoreV2, FlatScorerActionKindV2 as ActionKind, FlatScorerActionRefV2,
    FlatZoneV2,
};
use crate::flat_policy_v6::{FlatDecisionV9, FlatV9EdgeV1};
use crate::native_flat_tensorizer_v2::{edge_row_v9, object_node_to_raw_v9};
use crate::native_policy_value_net_v1::v8_inclusion_v1::V8_ACTION_FEATURE_DIM_V1;
use crate::policy_observation_v6::ObservationV6;
use crate::policy_observation_v7::HistoricalSourceContextV7;
use crate::policy_surface_v5::PolicyActionV5;
use crate::rl::{card_ref, CardStableRefV1, CorePolicyActionCandidateV1, StackItemKindV2};
use crate::state::Target;
use crate::surface::SurfaceAction;

const FANATIC: &str = "Metamorphosis Fanatic";
const TIDEBINDER: &str = "Tishana's Tidebinder";

fn token(name: &str) -> u32 {
    u32::from(crate::card_def::card_id_by_name(name).unwrap()) + 1
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum World {
    First,
    Second,
    RevealForest,
    Phased,
}

struct Miracle {
    game: FastActorSessionV1,
    observer: PlayerId,
    supplier: ObjectId,
    shown: ObjectId,
    tidebinder: ObjectId,
}

fn answer(game: &mut FastActorSessionV1, index: u32) {
    let d = decision_v1(game);
    game.step(d.episode_id, d.step, index).unwrap();
}

// Keep this out of RunV1's recorder, predecessor checks and parity exports.
fn pass_until(game: &mut FastActorSessionV1, ready: impl Fn(&[ActionSemanticV1]) -> bool) {
    for _ in 0..8 {
        let menu = game.diagnostic_current_action_semantics().unwrap();
        if ready(&menu) {
            return;
        }
        let pass = menu.iter().position(is_pass_v1).expect("expected priority");
        answer(game, pass as u32);
    }
    panic!("did not reach the expected Miracle decision");
}

fn miracle(observer: PlayerId, world: World) -> Miracle {
    let owner = observer.opponent();
    let mut state = ready_state_for(owner);
    state.enable_hand_knowledge_by_name_v2();
    assert!(state.hand_knowledge_by_name_v2);
    assert!(!state.hand_departures_by_name_v1);
    state.starting_player = observer;
    for seat in SEATS {
        put(&mut state, seat, "Forest", Zone::Library);
    }
    let zones = if world == World::Second {
        [Zone::Hand, Zone::Library]
    } else {
        [Zone::Library, Zone::Hand]
    };
    let [x, y] = zones.map(|zone| put(&mut state, owner, FANATIC, zone));
    let (supplier, other) = if world == World::Second {
        (y, x)
    } else {
        (x, y)
    };
    // The draw increments only the supplier. Both final hands must have
    // X at incarnation 1 and Y at 3, whichever one supplied the trigger.
    state.objects.get_mut(y).zone_change_count = 2;
    state.objects.get_mut(other).zone_change_count += 1;
    let forest = put(&mut state, owner, "Forest", Zone::Hand);
    let tidebinder = put(&mut state, observer, TIDEBINDER, Zone::Hand);
    if world == World::Phased {
        let elf = put(&mut state, owner, "Llanowar Elves", Zone::Battlefield);
        crate::eternal_e5a_v1::phasing::phase_out(&mut state, elf);
    }
    crate::flat_v9_history_v1::enable_v1(&mut state);
    let shown = if world == World::RevealForest {
        forest
    } else {
        other
    };
    state
        .reveal_distinct_hand_card(observer, owner, shown)
        .unwrap();
    draw_step_miracle_v1(&mut state, owner, supplier);
    add_mana_v1(
        &mut state,
        observer,
        &[(ManaColor::U, 1), (ManaColor::C, 2)],
    );
    let mut game = FastActorSessionV1::from_cube_v1_engine_windows_fixture_state(state);
    pass_until(&mut game, |menu| menu.iter().any(cast_v1(tidebinder)));
    Miracle {
        game,
        observer,
        supplier,
        shown,
        tidebinder,
    }
}

#[derive(Default)]
struct Scorer {
    encoder: FlatDecisionEncoderV4,
    tensorizer: NativeFlatTensorizerV9,
    input: NativeFlatDecisionTensorV2,
    pairs: Vec<i64>,
}

struct Reading {
    decision: FlatDecisionV9,
    rows: OwnedV1,
    input: NativeFlatDecisionTensorV2,
    pairs: Vec<i64>,
}

impl Scorer {
    fn read(&mut self, game: &FastActorSessionV1) -> Reading {
        let mut rows = OwnedV1::default();
        let decision = game
            .encode_current_flat_scoring_decision_owned_v9(
                decision_v1(game),
                &mut self.encoder,
                &mut rows.buffers(),
            )
            .expect("live by-name observation must score");
        self.tensorizer
            .fill(
                FlatScoringDecisionViewV9 {
                    v4: rows.view(&decision.v4),
                    columns: &decision.columns,
                },
                &mut self.input,
                &mut self.pairs,
            )
            .expect("live by-name observation must tensorize");
        Reading {
            decision,
            rows,
            input: self.input.clone(),
            pairs: self.pairs.clone(),
        }
    }
}

fn bits(values: &[f32]) -> Vec<u32> {
    values.iter().map(|x| x.to_bits()).collect()
}

impl Reading {
    fn check_edge(&self, i: usize, from: usize, to: usize, features: &[f32]) {
        assert_eq!(self.input.edge_source_indices[i], from as i64);
        assert_eq!(self.input.edge_target_indices[i], to as i64);
        let start = i * features.len();
        let row = &self.input.edge_features[start..start + features.len()];
        assert_eq!(bits(row), bits(features));
    }
}

// The operational binding can carry the private zone-change count. Compare
// everything the scorer gets, including signed zero in every float array.
fn assert_same(a: &Reading, b: &Reading) {
    assert_eq!(a.decision.v4.globals, b.decision.v4.globals);
    assert_eq!(a.decision.v4.extensions, b.decision.v4.extensions);
    assert_eq!(a.decision.columns, b.decision.columns);
    assert_eq!(a.rows.objects, b.rows.objects);
    assert_eq!(a.rows.relations, b.rows.relations);
    assert_eq!(a.rows.object_subtypes, b.rows.object_subtypes);
    assert_eq!(a.rows.ability_uses, b.rows.ability_uses);
    assert_eq!(a.rows.goads, b.rows.goads);
    assert_eq!(a.rows.completed_dungeons, b.rows.completed_dungeons);
    assert_eq!(a.rows.effect_subtype_changes, b.rows.effect_subtype_changes);
    assert_eq!(a.rows.context_path_elements, b.rows.context_path_elements);
    assert_eq!(a.rows.actions, b.rows.actions);
    assert_eq!(a.rows.action_refs, b.rows.action_refs);
    assert_eq!(a.pairs, b.pairs);
    let (a, b) = (&a.input, &b.input);
    assert_eq!(a.object_card_ids, b.object_card_ids);
    assert_eq!(a.object_groups, b.object_groups);
    assert_eq!(a.object_node_ids, b.object_node_ids);
    assert_eq!(a.edge_source_indices, b.edge_source_indices);
    assert_eq!(a.edge_target_indices, b.edge_target_indices);
    assert_eq!(a.action_ref_card_ids, b.action_ref_card_ids);
    assert_eq!(a.action_ref_action_indices, b.action_ref_action_indices);
    assert_eq!(a.action_ref_node_indices, b.action_ref_node_indices);
    assert_eq!(bits(&a.state), bits(&b.state));
    assert_eq!(bits(&a.object_features), bits(&b.object_features));
    assert_eq!(bits(&a.edge_features), bits(&b.edge_features));
    assert_eq!(bits(&a.action_features), bits(&b.action_features));
    assert_eq!(bits(&a.action_ref_features), bits(&b.action_ref_features));
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Window {
    // No stack target yet. This exercises by-name detachment before the
    // V9 stack-target rewrite can repair a link to a known hand row.
    Response,
    // The two uses of the occurrence are an action reference, then an edge.
    Target,
    Placed,
}

fn hand_row(
    card_token: u32,
    group: Group,
    source_kind: Kind,
    visible_ordinal: u32,
) -> FlatObjectCoreV2 {
    FlatObjectCoreV2 {
        card_token,
        group,
        source_kind,
        visible_ordinal,
        owner: Opponent,
        controller: Opponent,
        zone: Some(FlatZoneV2::Hand),
        ..FlatObjectCoreV2::default()
    }
}

impl Miracle {
    fn check_source(&self, game: &FastActorSessionV1) -> ObservationV6 {
        let state = game.game_state();
        assert!(state.hand_knowledge_by_name_v2);
        assert!(!state.hand_departures_by_name_v1);
        let owner = self.observer.opponent();
        let d = decision_v1(game);
        assert_eq!(d.acting_player, PlayerSeatV1::from(self.observer));
        let _scope = crate::flat_policy_v6::v9_scope_v1();
        let raw = game.flat_policy_observation_raw_v4(d).unwrap();
        let known = &raw.known_hand_cards[owner.index()];
        assert_eq!(known.len(), 2);
        for id in [self.shown, self.supplier] {
            let live = card_ref(state, id).unwrap();
            assert_eq!(live.zone, Zone::Hand);
            assert!(known.iter().any(|card| card.stable == live));
        }
        let source = &raw.projection.surface.stack[0];
        assert_eq!(source.stack_item_kind, StackItemKindV2::TriggeredAbility);
        assert_eq!(source.source, card_ref(state, self.supplier).unwrap());
        assert_eq!(u32::from(source.source.card_db_id) + 1, token(FANATIC));
        let history = state.flat_v9_history_v1.as_ref().unwrap();
        assert_eq!(history.draws[owner.index()], 1);
        assert_eq!(history.draws[self.observer.index()], 0);
        let extension = crate::flat_policy_v6::extension_v1(state, &raw).unwrap();
        assert_eq!(
            extension.history,
            crate::flat_v9_history_v1::FlatV9HistoryFactsV1 {
                turn_sequence: 2,
                turns_begun: [1, 1],
                ..Default::default()
            }
        );
        raw
    }

    fn check_nodes(&self, window: Window, read: &Reading) {
        let (rows, input) = (&read.rows, &read.input);
        let decision = &read.decision;
        assert!(decision.v4.extensions.cube_flat_action_v9);
        assert_eq!(
            &decision.columns.state[28..31],
            &[2.0 / 32.0, 1.0 / 16.0, 1.0 / 16.0]
        );
        assert!(input.state.ends_with(&decision.columns.state));
        let raw = object_node_to_raw_v9(rows.view(&decision.v4)).unwrap();
        // The two known cards precede battlefields but follow the actor's hand.
        // The one detached occurrence must follow all three ordinary nodes.
        // At selection, raw row 1 holds the pending trigger context and
        // has no node. Do not derive expected raw references from the scorer.
        let (tide, first, group, order) = match window {
            Window::Response => (0, 1, Group::SelfHand, [0, 1, 2, 3]),
            Window::Target => (2, 0, Group::SelfBattlefield, [2, 3, 0, 4]),
            Window::Placed => (2, 0, Group::SelfBattlefield, [1, 2, 0, 3]),
        };
        let shown = self.game.game_state().objects.get(self.shown).card_def;
        let mut names = [token(FANATIC), u32::from(shown) + 1];
        names.sort_by_key(|&id| (id - 1).to_string());
        assert_eq!(input.object_node_ids, [0, 1, 2, 3]);
        assert_eq!(raw, order);
        assert_eq!(rows.objects.len(), order[3] + 1);
        assert_eq!(rows.objects[raw[tide]].card_token, token(TIDEBINDER));
        assert_eq!(rows.objects[raw[tide]].group, group);
        let known: Vec<_> = rows
            .relations
            .iter()
            .filter(|r| r.role == Role::KnownHand)
            .collect();
        assert_eq!(known.len(), 2);
        for (i, name) in names.into_iter().enumerate() {
            let index = raw[first + i];
            assert_eq!(
                rows.objects[index],
                hand_row(name, Group::KnownOpponentHand, Kind::KnownHand, i as u32)
            );
            assert_eq!(
                *known[i],
                FlatRelationV2 {
                    role: Role::KnownHand,
                    source_object: Some(index as u32),
                    target_object: Some(index as u32),
                    primary_order: 1,
                    secondary_order: i as u32,
                    associated_order: 0,
                    payload: Payload::Known { owner: Opponent },
                }
            );
            let edge = edge_row_v9(Role::KnownHand, 1, i as u32, 0, &[0.0, 1.0, 0.0]).unwrap();
            read.check_edge(i, first + i, first + i, &edge);
        }
        for (node, &index) in raw.iter().enumerate() {
            let object = &rows.objects[index];
            assert_eq!(input.object_card_ids[node], i64::from(object.card_token));
            assert_eq!(input.object_groups[node], object.group as i64);
        }
        Self::check_links(window, read, &raw);
        self.check_actions(window, read, &raw);
    }

    fn check_links(window: Window, read: &Reading, raw: &[usize]) {
        let rows = &read.rows;
        let ext = &read.decision.v4.extensions;
        let detached = raw[3] as u32;
        assert_eq!(ext.appended_object_indices, [detached]);
        assert_eq!(
            rows.objects[raw[3]],
            hand_row(token(FANATIC), Group::PendingContext, Kind::Pending, 0)
        );
        let placed = window == Window::Placed;
        let records = &ext.historical_public_sources;
        assert_eq!(records.len(), if placed { 2 } else { 1 });
        // After the two known-card edges, only the target menu has a
        // pending trigger. Its source is the public Tidebinder on node 2.
        let offset = if window == Window::Target {
            let edge = edge_row_v9(Role::PendingContext, 0, 19, 0, &[]).unwrap();
            read.check_edge(2, 2, 2, &edge);
            3
        } else {
            2
        };
        let edge_count = offset + records.len() + usize::from(placed);
        assert_eq!(read.input.edge_source_indices.len(), edge_count);
        assert_eq!(read.input.edge_target_indices.len(), edge_count);
        let mut links = rows
            .relations
            .iter()
            .filter(|r| r.role == Role::StackTarget);
        for (i, record) in records.iter().enumerate() {
            // Only the placed window has a second stack source, Tidebinder.
            let node = if i == 0 { 3 } else { 2 };
            let index = raw[node] as u32;
            assert_eq!(
                record.context,
                HistoricalSourceContextV7::Stack {
                    stack_index: i as u32,
                }
            );
            assert_eq!(record.stack_item_kind, StackItemKindV2::TriggeredAbility);
            assert_eq!(record.model_object_index, index);
            let link = links.next().unwrap();
            assert_eq!(link.source_object, Some(index));
            assert_eq!(link.target_object, Some(index));
            assert_eq!(link.primary_order, i as u32);
            assert_eq!(link.secondary_order, 0);
            assert_eq!(link.associated_order, 0);
            let edge = edge_row_v9(Role::PendingContext, i as u32, 35, 0, &[]).unwrap();
            read.check_edge(offset + i, node, node, &edge);
        }
        assert!(links.next().is_none());
        if placed {
            let extra = vec![1.0, 1.0, 0.0, 0.0, 1.0, 0.0, 1.0, 0.0];
            let edge = edge_row_v9(Role::StackTarget, 1, 0, 1, &extra).unwrap();
            read.check_edge(offset + 2, 2, 3, &edge);
            assert_eq!(
                read.decision.columns.edges,
                [FlatV9EdgeV1 {
                    source_object: raw[2] as u32,
                    target_object: detached,
                    role: Role::StackTarget,
                    primary: 1,
                    secondary: 0,
                    associated: 1,
                    extra,
                }]
            );
        } else {
            assert!(read.decision.columns.edges.is_empty());
        }
    }

    fn check_actions(&self, window: Window, read: &Reading, raw: &[usize]) {
        let state = self.game.game_state();
        let actor = PlayerSeatV1::from(self.observer);
        let source = card_ref(state, self.tidebinder).unwrap();
        let id = state.stack[0].v4.stack_item_id;
        let candidate = |semantic, action| CorePolicyActionCandidateV1 {
            semantic,
            policy_action: PolicyActionV5::Surface(SurfaceAction::Action(action)),
        };
        let pass = candidate(ActionSemanticV1::Pass { actor }, Action::Pass);
        let expected = match window {
            Window::Response => vec![
                candidate(
                    ActionSemanticV1::CastSpell { actor, source },
                    Action::CastSpell(self.tidebinder),
                ),
                pass,
            ],
            Window::Target => vec![
                candidate(
                    ActionSemanticV1::ChooseTarget {
                        actor,
                        source: source.clone(),
                        remaining: 1,
                        target: TargetRefV1::StackItem {
                            stack_item_id: id.0,
                            stack_index: Some(0),
                            source: card_ref(state, self.supplier).unwrap(),
                            controller: self.observer.opponent().into(),
                            kind: StackItemKindV2::TriggeredAbility,
                        },
                    },
                    Action::ChooseTarget(Target::StackItem(id)),
                ),
                candidate(
                    ActionSemanticV1::FinishTargetSelection {
                        actor,
                        source,
                        selected_count: 0,
                    },
                    Action::FinishEffectSelection,
                ),
            ],
            Window::Placed => {
                assert_eq!(state.stack[1].source, self.tidebinder);
                assert_eq!(state.stack[1].targets, [Target::StackItem(id)]);
                vec![pass]
            }
        };
        let (_, candidates) = self.game.current_origin_and_candidates_v9().unwrap();
        assert_eq!(candidates, expected.as_slice());
        let semantics: Vec<_> = expected.iter().map(|row| row.semantic.clone()).collect();
        assert_eq!(self.game.actor_visible_semantics_v9().unwrap(), semantics);

        // Check the correspondence at each policy index, including the
        // source-only finish row. The blocker pairing vector is empty here.
        let (rows, input) = (&read.rows, &read.input);
        assert!(read.pairs.is_empty());
        assert_eq!(rows.actions.len(), expected.len());
        assert_eq!(
            input.action_features.len(),
            expected.len() * V8_ACTION_FEATURE_DIM_V1
        );
        let mut refs = Vec::new();
        let mut nodes = Vec::new();
        for (i, candidate) in expected.iter().enumerate() {
            let mut core = FlatScorerActionCoreV2 {
                ref_start: refs.len() as u32,
                ..Default::default()
            };
            let mut reference = |projection_role_id, node: usize| {
                let index = raw[node];
                refs.push(FlatScorerActionRefV2 {
                    action_index: i as u32,
                    projection_role_id,
                    model_object_index: index as u32,
                    card_token: rows.objects[index].card_token,
                    ..Default::default()
                });
                nodes.push(node as i64);
            };
            match candidate.semantic {
                ActionSemanticV1::CastSpell { .. } => {
                    core.kind = ActionKind::CastSpell;
                    reference(0, 0);
                }
                ActionSemanticV1::ChooseTarget { .. } => {
                    core.kind = ActionKind::ChooseTarget;
                    core.remaining = 1;
                    core.target_kind = 3;
                    core.mode_index = 2;
                    core.mode_count = 3;
                    reference(0, 2);
                    reference(5, 3);
                }
                ActionSemanticV1::FinishTargetSelection { .. } => {
                    core.kind = ActionKind::FinishTargetSelection;
                    reference(0, 2);
                }
                ActionSemanticV1::Pass { .. } => core.kind = ActionKind::Pass,
                _ => unreachable!(),
            }
            core.ref_len = (refs.len() - core.ref_start as usize) as u16;
            assert_eq!(rows.actions[i], core);
            let start = i * V8_ACTION_FEATURE_DIM_V1;
            let mut kinds = [0.0; 27];
            kinds[core.kind as usize] = 1.0;
            assert_eq!(&input.action_features[start..start + kinds.len()], &kinds);
        }
        assert_eq!(rows.action_refs, refs);
        assert_eq!(input.action_ref_node_indices, nodes);
        let indices: Vec<_> = refs.iter().map(|r| i64::from(r.action_index)).collect();
        let cards: Vec<_> = refs.iter().map(|r| i64::from(r.card_token)).collect();
        assert_eq!(input.action_ref_action_indices, indices);
        assert_eq!(input.action_ref_card_ids, cards);
    }

    fn at_window(&self, window: Window, reused: &mut Scorer) -> (Reading, ObservationV6) {
        let raw = self.check_source(&self.game);
        let fresh = Scorer::default().read(&self.game);
        self.check_nodes(window, &fresh);

        // Serialize the game, then rebuild the surface from the saved bytes.
        // The fixture importer gives the new environment its own revision.
        let bytes = serde_json::to_vec(self.game.game_state()).unwrap();
        let saved = serde_json::from_slice(&bytes).unwrap();
        let loaded = rebuilt_at_v1(&self.game, saved, &[], &[]).unwrap();
        let mut d = decision_v1(&self.game);
        d.environment_revision = decision_v1(&loaded).environment_revision;
        assert_eq!(decision_v1(&loaded), d);
        assert_eq!(
            self.game.current_origin_and_candidates_v9(),
            loaded.current_origin_and_candidates_v9()
        );
        assert_eq!(
            self.game.game_state().flat_v9_history_v1,
            loaded.game_state().flat_v9_history_v1
        );
        assert_eq!(self.check_source(&loaded), raw);
        let after = reused.read(&loaded);
        let mut binding = fresh.decision.v4.binding;
        binding.0.environment_revision = d.environment_revision;
        assert_eq!(binding, after.decision.v4.binding);
        assert_same(&fresh, &after);
        assert_same(&after, &Scorer::default().read(&loaded));
        (fresh, raw)
    }

    fn answers(&self) -> Vec<PolicyActionV5> {
        let (_, rows) = self.game.current_origin_and_candidates_v9().unwrap();
        rows.iter().map(|r| r.policy_action.clone()).collect()
    }

    fn cast(&mut self) {
        answer(&mut self.game, 0);
        let supplier = self.supplier;
        pass_until(&mut self.game, |menu| {
            menu.iter().any(stack_target_v1(supplier))
        });
    }

    fn target(&mut self) {
        let mut decline = self.game.clone();
        answer(&mut decline, 1);
        let stack = &decline.game_state().stack;
        assert_eq!(stack.len(), 2);
        assert_eq!(stack[1].source, self.tidebinder);
        assert_eq!(
            stack[0].v4.stack_item_id,
            self.game.game_state().stack[0].v4.stack_item_id
        );
        assert!(stack[1].targets.is_empty());
        answer(&mut self.game, 0);
        let menu = self.game.diagnostic_current_action_semantics().unwrap();
        if matches!(menu.as_slice(), [row] if is_finish_v1(row)) {
            answer(&mut self.game, 0);
        }
        if player_of_v1(decision_v1(&self.game).acting_player) != self.observer {
            let menu = self.game.diagnostic_current_action_semantics().unwrap();
            assert!(matches!(menu.as_slice(), [row] if is_pass_v1(row)));
            answer(&mut self.game, 0);
        }
    }
}

// Only on the raw comparison copies, account for the identifier change at
// the three uses of the captured source and the hash of the transport data.
// The two known-hand records must match as-is. No scorer input is edited.
fn check_substitution(mut x: ObservationV6, y: ObservationV6) {
    let stack = &mut x.projection.surface.stack;
    let from = stack[0].source.clone();
    let to = &y.projection.surface.stack[0].source;
    assert_ne!(from.arena_id, to.arena_id);
    assert_ne!(from.zone_change_count, to.zone_change_count);
    let substitute = |reference: &mut CardStableRefV1| {
        assert_eq!(*reference, from);
        reference.arena_id = to.arena_id;
        reference.zone_change_count = to.zone_change_count;
    };
    substitute(&mut stack[0].source);
    substitute(&mut x.extensions.historical_public_sources[0].source);
    if let Some(tidebinder) = stack.get_mut(1) {
        let [TargetRefV1::StackItem { source, .. }] = tidebinder.targets.as_mut_slice() else {
            panic!("expected the placed trigger to target the Miracle");
        };
        substitute(source);
    }
    x.visible_projection_hash = y.visible_projection_hash;
    assert_eq!(x, y);
}

#[test]
fn flat_v9_by_name_miracle_tracks_the_occurrence_across_answers_and_reload() {
    for observer in SEATS {
        let mut x = miracle(observer, World::First);
        let mut y = miracle(observer, World::Second);
        let mut visible = miracle(observer, World::RevealForest);
        let mut reused = Scorer::default();
        for window in [Window::Response, Window::Target, Window::Placed] {
            // Same hands and menu, different prior reveal. For both the
            // reloads and the live reads, feed X, the control and Y through
            // one scorer in sequence. Returning the previous rows must fail.
            let (first, raw_x) = x.at_window(window, &mut reused);
            let (control, _) = visible.at_window(window, &mut reused);
            let (second, raw_y) = y.at_window(window, &mut reused);
            check_substitution(raw_x, raw_y);
            assert_eq!(
                x.game.game_state().flat_v9_history_v1,
                y.game.game_state().flat_v9_history_v1
            );
            assert_eq!(x.answers(), y.answers());
            assert_same(&first, &second);
            assert_eq!(
                x.game.current_origin_and_candidates_v9(),
                visible.game.current_origin_and_candidates_v9()
            );
            assert_eq!(first.decision.v4.binding, control.decision.v4.binding);
            assert_ne!(first.input.object_card_ids, control.input.object_card_ids);
            let live = [
                (&mut x, &first),
                (&mut visible, &control),
                (&mut y, &second),
            ];
            for (fixture, fresh) in live {
                let warm = reused.read(&fixture.game);
                assert_eq!(fresh.decision.v4.binding, warm.decision.v4.binding);
                assert_same(fresh, &warm);
                match window {
                    Window::Response => fixture.cast(),
                    Window::Target => fixture.target(),
                    Window::Placed => (),
                }
            }
        }
    }
}

#[test]
fn flat_v9_by_name_visible_phasing_refuses_even_after_a_supported_hand_source() {
    for observer in SEATS {
        let clean = miracle(observer, World::First);
        let phased = miracle(observer, World::Phased);
        let d = decision_v1(&phased.game);
        assert_eq!(d, decision_v1(&clean.game));
        let raw = phased.check_source(&phased.game);
        let visible = raw.projection.phased_out.unwrap();
        assert_eq!(visible.len(), 1);
        assert_eq!(
            u32::from(visible[0].card.stable.card_db_id) + 1,
            token("Llanowar Elves")
        );

        let mut reused = Scorer::default();
        let before = reused.read(&clean.game);
        for encoder in [&mut reused.encoder, &mut FlatDecisionEncoderV4::default()] {
            let mut rows = OwnedV1::default();
            let error = phased
                .game
                .encode_current_flat_scoring_decision_owned_v9(d, encoder, &mut rows.buffers())
                .unwrap_err();
            assert_eq!(error, FlatDecisionErrorV2::Action(A::UnsupportedPhasing));
            assert!(rows.objects.is_empty());
            assert!(rows.actions.is_empty());
            assert!(rows.action_refs.is_empty());
        }
        assert_same(&before, &reused.read(&clean.game));
    }
}

// V9 rebuilds the V4 tables on every read. Exercise the shared encoder's
// actual V2 cache separately. The copying API retains its binding, whereas
// the owned V2 API invalidates it when transferring the tables.
fn repeat_reveal(observer: PlayerId, by_name: bool) -> FastActorSessionV1 {
    let mut state = ready_v1(observer);
    if by_name {
        state.enable_hand_knowledge_by_name_v2();
    }
    assert!(!state.hand_departures_by_name_v1);
    let owner = observer.opponent();
    put(&mut state, observer, "Forest", Zone::Hand);
    let copies = [0, 1].map(|_| put(&mut state, owner, FANATIC, Zone::Hand));
    for card in copies {
        // A generic reveal could have shown the same card twice.
        state.reveal_hand_card(observer, owner, card).unwrap();
    }
    let game = FastActorSessionV1::from_v2_fixture_state(state);
    assert_eq!(game.game_state().hand_knowledge_by_name_v2, by_name);
    assert!(!game.game_state().hand_departures_by_name_v1);
    assert_eq!(player_of_v1(decision_v1(&game).acting_player), observer);
    game
}

fn cached_rows(
    game: &FastActorSessionV1,
    encoder: &mut FlatDecisionEncoderV2,
) -> (FlatDecisionV2, Vec<FlatObjectCoreV2>, Vec<FlatRelationV2>) {
    let mut objects = [FlatObjectCoreV2::default(); 4];
    let mut relations = [FlatRelationV2::default(); 4];
    let decision = game
        .encode_current_flat_decision_v2(
            decision_v1(game),
            encoder,
            &mut FlatDecisionBuffersV2 {
                objects: &mut objects,
                relations: &mut relations,
                object_subtypes: &mut [],
                ability_uses: &mut [],
                goads: &mut [],
                completed_dungeons: &mut [],
                effect_subtype_changes: &mut [],
                context_path_elements: &mut [],
                actions: &mut [Default::default(); 4],
                action_refs: &mut [Default::default(); 4],
                action_objects: &mut [Default::default(); 4],
            },
        )
        .unwrap();
    (
        decision,
        objects[..decision.active_object_count as usize].to_vec(),
        relations[..decision.active_relation_count as usize].to_vec(),
    )
}

#[test]
fn flat_v9_by_name_shared_cache_rechecks_mode_on_an_identical_action_binding() {
    for observer in SEATS {
        let legacy = repeat_reveal(observer, false);
        let by_name = repeat_reveal(observer, true);
        assert_eq!(decision_v1(&legacy), decision_v1(&by_name));
        let old = cached_rows(&legacy, &mut FlatDecisionEncoderV2::default());
        let new = cached_rows(&by_name, &mut FlatDecisionEncoderV2::default());
        // Even the candidate commitments match. Omitting the mode check
        // would pass session validation and return the other game's rows.
        assert_eq!(old.0.binding, new.0.binding);
        let known = |i| hand_row(token(FANATIC), Group::KnownOpponentHand, Kind::KnownHand, i);
        assert_eq!(&old.1[1..], &[known(0), known(1)]);
        assert_eq!(&new.1[1..], &[known(0)]);
        let mut reused = FlatDecisionEncoderV2::default();
        assert_eq!(cached_rows(&legacy, &mut reused), old);
        assert_eq!(cached_rows(&by_name, &mut reused), new);
        assert_eq!(cached_rows(&by_name, &mut reused), new);
        assert_eq!(cached_rows(&legacy, &mut reused), old);
    }
}
