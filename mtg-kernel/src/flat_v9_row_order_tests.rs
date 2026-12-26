//! B21 and the order of a menu's rows.
//!
//! A menu's rows stand in the order of the engine's legal actions. Three
//! target rules of the engine list their objects by arena id, every other one
//! by seat and place on the battlefield. So a renumbering can give these
//! menus another order. That order carries nothing: the network scores each
//! row by itself, and the state part never reads the menu. B21 therefore
//! puts the rows of such a menu back before it compares the tensors. Another
//! order in any other menu is still a failure, and so is any other
//! difference.

use super::*;
use crate::card_def::{TargetSpec, CARD_DEFS};
use crate::native_flat_tensorizer_v9::encoded_decision_view_v9;
use crate::native_policy_value_net_v1::{
    ForwardActivationModeV1, NativePolicyValueNetV1, NativePolicyValueOutputV1,
    CARD_EMBEDDING_DIM_V1,
};
use std::collections::BTreeMap;

/// The specs of the three rules (`engine::legal_targets_unrestricted_v1`).
const RULES_BY_ARENA_ID_V1: [TargetSpec; 5] = [
    TargetSpec::ControlledCreature,
    TargetSpec::KickerControlledCreatures,
    TargetSpec::AnotherArtifactOrCreature,
    TargetSpec::UpToTwoOtherCreaturesDifferentControllers,
    TargetSpec::AnotherCreatureOrPlaneswalker,
];

/// The spell or permanent whose targets are chosen now, with its target rule.
pub(super) fn open_target_rule_v1(state: &GameState) -> Option<(ObjectId, TargetSpec)> {
    let pending = &state.engine;
    if let Some(cast) = &pending.pending_cast {
        let card = &CARD_DEFS[usize::from(state.objects.get(cast.spell).card_def)];
        let kicked = card
            .kicked_target_spec
            .filter(|_| cast.kicked == Some(true));
        let rule = kicked.or_else(|| engine::spell_form_target_spec(card, cast.mode_chosen?));
        return rule.map(|rule| (cast.spell, rule));
    }
    if let Some(ability) = &pending.pending_activation {
        return Some((ability.source, ability.target_spec));
    }
    let trigger = pending.pending_triggers.first()?;
    Some((trigger.source, trigger.target_spec))
}

/// `row` with the new id of every object and stack item.
fn renumbered_row_v1(
    row: &ActionSemanticV1,
    objects: &[u32],
    stack_items: &BTreeMap<u64, u64>,
) -> serde_json::Value {
    use serde_json::Value;
    fn walk(value: &mut Value, objects: &[u32], stack_items: &BTreeMap<u64, u64>) {
        match value {
            Value::Object(fields) => {
                for (name, field) in fields {
                    match (name.as_str(), field.as_u64()) {
                        ("arena_id", Some(id)) => *field = objects[id as usize].into(),
                        ("stack_item_id", Some(id)) => {
                            *field = stack_items.get(&id).copied().unwrap_or(id).into();
                        }
                        _ => walk(field, objects, stack_items),
                    }
                }
            }
            Value::Array(items) => {
                for item in items {
                    walk(item, objects, stack_items);
                }
            }
            _ => {}
        }
    }
    let mut value = serde_json::to_value(row).unwrap();
    walk(&mut value, objects, stack_items);
    value
}

/// The targets a target menu of `source` offers, in row order. `None`: this
/// is another menu.
fn offered_targets_v1(menu: &[ActionSemanticV1], source: ObjectId) -> Option<Vec<&TargetRefV1>> {
    let mut offered = Vec::new();
    for (index, row) in menu.iter().enumerate() {
        match row {
            ActionSemanticV1::ChooseTarget {
                source: chooser,
                target,
                ..
            } if chooser.arena_id == source.0 => offered.push(target),
            // The row that ends an optional selection stands last.
            ActionSemanticV1::FinishTargetSelection { .. } if index + 1 == menu.len() => {}
            _ => return None,
        }
    }
    Some(offered)
}

/// Whether `targets` are objects that stand by arena id.
fn by_arena_id_v1(targets: &[&TargetRefV1]) -> bool {
    let ids: Option<Vec<_>> = targets
        .iter()
        .map(|target| match target {
            TargetRefV1::Object { object } => Some(object.arena_id),
            _ => None,
        })
        .collect();
    ids.is_some_and(|ids| ids.windows(2).all(|pair| pair[0] < pair[1]))
}

/// The place that each row of the renumbered menu `after` had in `before`,
/// the menu at `state`. `None`: the order is the same. The error names what
/// the three rules don't explain.
pub(super) fn places_before_v1(
    state: &GameState,
    before: &[ActionSemanticV1],
    after: &[ActionSemanticV1],
    objects: &[u32],
    stack_items: &BTreeMap<u64, u64>,
) -> Result<Option<Vec<usize>>, String> {
    let expected: Vec<_> = before
        .iter()
        .map(|row| renumbered_row_v1(row, objects, stack_items))
        .collect();
    let mut places = Vec::new();
    for row in after {
        let row = serde_json::to_value(row).unwrap();
        let place = expected
            .iter()
            .position(|other| *other == row)
            .filter(|place| !places.contains(place));
        places.push(place.ok_or_else(|| format!("the menu got another row: {row}"))?);
    }
    if places.len() != before.len() {
        return Err(format!("{} rows became {}", before.len(), places.len()));
    }
    if places.iter().enumerate().all(|(now, place)| now == *place) {
        return Ok(None);
    }
    let menus = open_target_rule_v1(state).and_then(|(source, rule)| {
        let renumbered = ObjectId(objects[source.0 as usize]);
        let before = offered_targets_v1(before, source)?;
        Some((rule, before, offered_targets_v1(after, renumbered)?))
    });
    let Some((rule, before, after)) = menus else {
        return Err("the rows changed their order outside a target menu".into());
    };
    if !RULES_BY_ARENA_ID_V1.contains(&rule) {
        return Err(format!(
            "the rows of {rule:?} changed their order, and it doesn't list by arena id"
        ));
    }
    if !by_arena_id_v1(&before) || !by_arena_id_v1(&after) {
        return Err(format!("the rows of {rule:?} don't stand by arena id"));
    }
    Ok(Some(places))
}

/// `tensor` with each action row back at its place of `places`
/// (`places_before_v1`). A row keeps its references in their order.
pub(super) fn rows_put_back_v1(
    tensor: &NativeFlatDecisionTensorV2,
    places: &[usize],
) -> NativeFlatDecisionTensorV2 {
    let rows = places.len();
    let references = tensor.action_ref_action_indices.len();
    let width = tensor.action_features.len() / rows;
    let reference_width = tensor
        .action_ref_features
        .len()
        .checked_div(references)
        .unwrap_or(0);
    let mut out = tensor.clone();
    out.action_features.clear();
    out.action_ref_features.clear();
    out.action_ref_card_ids.clear();
    out.action_ref_action_indices.clear();
    out.action_ref_node_indices.clear();
    for place in 0..rows {
        let now = places.iter().position(|old| *old == place).unwrap();
        out.action_features
            .extend_from_slice(&tensor.action_features[now * width..][..width]);
        for at in 0..references {
            if tensor.action_ref_action_indices[at] != now as i64 {
                continue;
            }
            out.action_ref_features.extend_from_slice(
                &tensor.action_ref_features[at * reference_width..][..reference_width],
            );
            out.action_ref_card_ids.push(tensor.action_ref_card_ids[at]);
            out.action_ref_action_indices.push(place as i64);
            out.action_ref_node_indices
                .push(tensor.action_ref_node_indices[at]);
        }
    }
    out
}

/// The digest of `rebuilt`, a renumbering of `session`, with its rows back in
/// `session`'s order. `None`: they stand in that order already.
pub(super) fn digest_with_rows_put_back_v1(
    session: &FastActorSessionV1,
    rebuilt: &FastActorSessionV1,
    objects: &[u32],
    stack_items: &BTreeMap<u64, u64>,
) -> Result<Option<String>, String> {
    let menu = |session: &FastActorSessionV1| {
        session
            .diagnostic_current_action_semantics()
            .ok_or("a decision without a menu")
    };
    let places = places_before_v1(
        session.game_state(),
        &menu(session)?,
        &menu(rebuilt)?,
        objects,
        stack_items,
    )?;
    let Some(places) = places else {
        return Ok(None);
    };
    let (tensor, pairs) = encode_v1(rebuilt).map_err(|outcome| format!("{outcome:?}"))?;
    let back = rows_put_back_v1(&tensor, &places);
    Ok(Some(tensor_digest_v1(&back, &pairs)))
}

/// A FlatV9 network with a small random change on every weight, so every
/// input counts.
fn small_network_v1() -> NativePolicyValueNetV1 {
    let mut network = NativePolicyValueNetV1::v9_cube_template_v1().unwrap();
    let mut random = crate::state::SplitMix64::seed(9);
    let mut weights = network.parameter_snapshot_v1();
    for weight in &mut weights {
        // The embedding of "no card" stays zero.
        let fixed = if weight.name == "card_embedding.weight" {
            CARD_EMBEDDING_DIM_V1
        } else {
            0
        };
        for value in &mut weight.values[fixed..] {
            let unit = (random.next_u64() >> 40) as f32 / (1_u32 << 24) as f32;
            *value += 0.2 * unit - 0.1;
        }
    }
    network.replace_parameter_snapshot_v1(&weights).unwrap();
    network
}

fn scores_v1(
    network: &NativePolicyValueNetV1,
    session: &FastActorSessionV1,
    mode: ForwardActivationModeV1,
) -> NativePolicyValueOutputV1 {
    let (tensor, pairs) = encode_v1(session).unwrap();
    network
        .forward_feature_transfer_v9_mode(encoded_decision_view_v9(&tensor, &pairs), mode)
        .unwrap()
}

/// The opponent's manifest protects itself with Mother of Runes' ability, or
/// its Abhorrent Oculus does: "target creature you control". Seed 3 swaps the
/// two rows. Each row keeps its exact score, and the position its value.
#[test]
fn flat_v9_b21_swapped_target_rows_keep_their_scores() {
    let network = small_network_v1();
    for actor in SEATS {
        let (run, manifested) = cr::cauldron_target_menu_v1(actor, "Lightning Bolt");
        let menu = run.menu();
        assert_eq!(menu.len(), 2, "{}", run.text());
        assert_eq!(
            open_target_rule_v1(run.state()),
            Some((manifested, TargetSpec::ControlledCreature))
        );
        let mut swapped = Vec::new();
        for seed in RENUMBERING_SEEDS_V1 {
            let (objects, stack_items) = renumbering_v1(run.state(), seed);
            let rebuilt = relabeled_session_v1(&run.session, &objects, &stack_items);
            let after = rebuilt.diagnostic_current_action_semantics().unwrap();
            let places = places_before_v1(run.state(), &menu, &after, &objects, &stack_items)
                .unwrap()
                .unwrap_or_else(|| vec![0, 1]);
            if places == [1, 0] {
                swapped.push(seed);
            }
            for mode in [
                ForwardActivationModeV1::LibmTanh,
                ForwardActivationModeV1::KernelDeterministicTanh,
                ForwardActivationModeV1::FastSearchTanh,
            ] {
                let before = scores_v1(&network, &run.session, mode);
                let now = scores_v1(&network, &rebuilt, mode);
                assert_ne!(before.logits[0].to_bits(), before.logits[1].to_bits());
                assert_eq!(now.value.to_bits(), before.value.to_bits(), "seed {seed}");
                for (row, place) in places.iter().enumerate() {
                    assert_eq!(
                        now.logits[row].to_bits(),
                        before.logits[*place].to_bits(),
                        "seed {seed}, row {row}, {mode:?}"
                    );
                }
            }
        }
        assert_eq!(swapped, [3], "{}", run.text());
    }
}

/// B21 holds at that menu, and it still sees a changed value in a row that a
/// renumbering moved.
#[test]
fn flat_v9_b21_compares_the_rows_of_a_reordered_target_menu() {
    /// Changes one input of the first row, but only in the swapped menu,
    /// where that row offers the face-up creature.
    fn spoil(
        session: &FastActorSessionV1,
        tensor: &mut NativeFlatDecisionTensorV2,
    ) -> Result<(), OutcomeV1> {
        let menu = session.diagnostic_current_action_semantics().unwrap();
        if let ActionSemanticV1::ChooseTarget {
            target: TargetRefV1::Object { object },
            ..
        } = &menu[0]
        {
            let first = session.game_state().objects.get(ObjectId(object.arena_id));
            if first.v4.face_down_v1.is_none() {
                tensor.action_features[0] += 1.0;
            }
        }
        Ok(())
    }
    for actor in SEATS {
        let (run, _) = cr::cauldron_target_menu_v1(actor, "Lightning Bolt");
        assert_ne!(predecessor_v1(&run.session), OutcomeV1::Encodes);
        let live = imported_digest_v1(&run.session).unwrap();
        let counts = check_b21_v1(&run.session, Some(&live), false, &[], None).unwrap();
        assert_eq!(counts.reordered_menus, 1, "{counts:?}");
        B21_PROBE_V1.with(|switch| switch.set(Some(spoil)));
        let failure = invariance_breaks_v1(&run.session, Some(&live), false, &[]);
        B21_PROBE_V1.with(|switch| switch.set(None));
        let failure = failure.expect("the changed value");
        assert!(failure.starts_with("renumbered-3: "), "{failure}");
    }
}

/// Only the three rules may change the order. Another target rule, another
/// menu, a missing or another row and an order that isn't by arena id stay
/// failures.
#[test]
fn flat_v9_b21_refuses_every_other_new_order() {
    let same = |state: &GameState| (0..state.objects.len() as u32).collect::<Vec<_>>();
    let none = BTreeMap::new();
    for actor in SEATS {
        // One of the three rules, but nobody renumbered anything.
        let (run, _) = cr::cauldron_target_menu_v1(actor, "Lightning Bolt");
        let (state, menu) = (run.state(), run.menu());
        let ids = same(state);
        assert_eq!(places_before_v1(state, &menu, &menu, &ids, &none), Ok(None));
        let swapped = [menu[1].clone(), menu[0].clone()];
        let failure = places_before_v1(state, &menu, &swapped, &ids, &none).unwrap_err();
        assert!(failure.contains("don't stand by arena id"), "{failure}");
        let failure = places_before_v1(state, &menu, &menu[..1], &ids, &none).unwrap_err();
        assert_eq!(failure, "2 rows became 1");
        let twice = [menu[0].clone(), menu[0].clone()];
        let failure = places_before_v1(state, &menu, &twice, &ids, &none).unwrap_err();
        assert!(failure.contains("another row"), "{failure}");

        // Lightning Bolt's "any target", with ids that swap its two creatures.
        let mut state = ready_v1(actor);
        let bolt = put(&mut state, actor, "Lightning Bolt", Zone::Hand);
        let creatures = ["Llanowar Elves", "Abhorrent Oculus"]
            .map(|name| put(&mut state, actor, name, Zone::Battlefield));
        add_mana_v1(&mut state, actor, &[(ManaColor::R, 1)]);
        let mut run = RunV1::new(label_v1("row-order-bolt", actor), actor, state);
        let priority = run.menu();
        let swapped: Vec<_> = priority.iter().rev().cloned().collect();
        let failure = places_before_v1(run.state(), &priority, &swapped, &same(run.state()), &none)
            .unwrap_err();
        assert!(failure.contains("outside a target menu"), "{failure}");
        run.take("cast Lightning Bolt", cast_v1(bolt));
        let menu = run.menu();
        assert_eq!(
            open_target_rule_v1(run.state()),
            Some((bolt, TargetSpec::AnyTarget))
        );
        let mut ids = same(run.state());
        ids.swap(creatures[0].0 as usize, creatures[1].0 as usize);
        let rebuilt = relabeled_session_v1(&run.session, &ids, &none);
        let after = rebuilt.diagnostic_current_action_semantics().unwrap();
        assert_eq!(
            places_before_v1(run.state(), &menu, &after, &ids, &none),
            Ok(None),
            "this rule lists by place"
        );
        let mut swapped = after.clone();
        let last = swapped.len() - 1;
        swapped.swap(last - 1, last);
        let failure = places_before_v1(run.state(), &menu, &swapped, &ids, &none).unwrap_err();
        assert!(failure.contains("AnyTarget"), "{failure}");
    }
}
