//! FlatV9 stack-item targets (design `FLAT-V9-ACTION-COVERAGE-DESIGN-v8.md`
//! B14-B20): Tishana's Tidebinder's trigger offers stack entries as targets.
//!
//! The action row is a ChooseTarget with target kind 3. Its TargetObject
//! reference names the targeted entry's own Stack-context historical record
//! (B17), and the captured card identity, which can differ from the entry's
//! public card after a copy reverts (Phyrexian Metamorph), rides in the row
//! itself (B18). No stack-item identifier reaches a tensor (A3 rule 1).

use crate::card_def::TargetSpec;
use crate::engine::Decision;
use crate::ids::{ObjectId, PlayerId};
use crate::rl::{CardStableRefV1, StackItemKindV2, TargetRefV1};
use crate::state::GameState;
use crate::state::Target;

/// The trigger target specs whose menus can offer stack entries (B15).
pub(crate) fn spec_can_yield_stack_items_v1(spec: TargetSpec) -> bool {
    matches!(
        spec,
        TargetSpec::UpToOneStackAbility | TargetSpec::StackAbility | TargetSpec::StackObject
    ) || spec
        == TargetSpec::StandardV1(
            crate::standard_cards_v1::StandardTargetV1::TriggeredAbilityOrColorlessSpellV1,
        )
}

/// Whether `spell` is the leading pending trigger's source and that
/// trigger's spec can yield stack entries: the menus B15's full ordered-offer
/// equality governs.
pub(crate) fn stack_spec_trigger_menu_v1(state: &GameState, spell: ObjectId) -> bool {
    state.engine.pending_triggers.first().is_some_and(|first| {
        first.source == spell && spec_can_yield_stack_items_v1(first.target_spec)
    })
}

/// B15: the origin equals the engine's recomputed decision exactly: targets
/// in order, `remaining` and `can_finish`.
pub(crate) fn origin_is_recomputed_trigger_menu_v1(state: &GameState, origin: &Decision) -> bool {
    crate::engine::current_trigger_target_decision_v1(state).as_ref() == Some(origin)
}

/// The column code of a stack entry's kind (B18): 0 spell, 1 activated, 2
/// triggered.
pub(crate) fn kind_code_v1(kind: StackItemKindV2) -> Option<u8> {
    match kind {
        StackItemKindV2::Spell => Some(0),
        StackItemKindV2::ActivatedAbility => Some(1),
        StackItemKindV2::TriggeredAbility => Some(2),
        StackItemKindV2::MadnessOffer => None,
    }
}

/// The public source of stack entry `index`: the observation's stack row
/// source (`rl.rs` `frozen_stack_source_ref`).
pub(crate) fn public_stack_source_v1(state: &GameState, index: u32) -> Option<CardStableRefV1> {
    let item = state.stack.get(usize::try_from(index).ok()?)?;
    crate::rl::frozen_stack_source_ref(state, item).ok()
}

/// B16: whether a captured source and an entry's public source denote the
/// same physical incarnation. Arena id, owner, controller, zone and zone
/// change count are equal; the card ids are equal or related by the
/// engine's copy-reversion rule (the public projection enforces the same).
pub(crate) fn same_incarnation_v1(
    state: &GameState,
    captured: &CardStableRefV1,
    public: &CardStableRefV1,
) -> bool {
    captured.arena_id == public.arena_id
        && captured.owner == public.owner
        && captured.controller == public.controller
        && captured.zone == public.zone
        && captured.zone_change_count == public.zone_change_count
        && (captured.card_db_id == public.card_db_id
            || (cfg!(feature = "eternal-fixtures")
                && crate::standard_cards_v1::had_card_def(
                    state,
                    ObjectId(captured.arena_id),
                    captured.zone_change_count,
                    captured.card_db_id,
                )))
}

/// B16: a StackItem row's semantic target equals a fresh
/// `stack_item_target_ref` of the targeted entry field for field, its
/// captured source and the entry's public source denote one incarnation, and
/// the row's action targets that entry.
pub(crate) fn stack_item_row_matches_v1(
    state: &GameState,
    semantic: &TargetRefV1,
    target: Target,
) -> bool {
    let TargetRefV1::StackItem {
        stack_item_id,
        stack_index,
        source,
        ..
    } = semantic
    else {
        return false;
    };
    let Target::StackItem(id) = target else {
        return false;
    };
    if *stack_item_id != id.0 {
        return false;
    }
    let Ok(fresh) = crate::rl::stack_item_target_ref(state, id) else {
        return false;
    };
    let Some(index) = *stack_index else {
        return false;
    };
    fresh == *semantic
        && public_stack_source_v1(state, index)
            .is_some_and(|public| same_incarnation_v1(state, source, &public))
}

/// B17: the targeted stack index whose Stack-context historical record a
/// reference of `role` resolves through: a StackItem row's TargetObject
/// reference to a nonspell entry. A spell entry resolves to its own stack
/// row as any spell reference does.
pub(crate) fn stack_target_record_index_v1(
    role: crate::rl_session::FlatActionRefRoleV1,
    semantic: &crate::rl::ActionSemanticV1,
) -> Option<u32> {
    match semantic {
        crate::rl::ActionSemanticV1::ChooseTarget {
            target:
                TargetRefV1::StackItem {
                    stack_index: Some(index),
                    kind,
                    ..
                },
            ..
        } if role == crate::rl_session::FlatActionRefRoleV1::TargetObject
            && *kind != StackItemKindV2::Spell =>
        {
            Some(*index)
        }
        _ => None,
    }
}

/// Whether the decision-local library's search tie rule applies (design v8
/// B20): inside the V9 scope, on a decision only FlatV9 admits that can carry
/// a search, with a life-payment Ward, a stack-item target or a departed
/// hideaway link that R1 drops.
pub(crate) fn search_tie_rule_active_v1(state: &GameState, actor: PlayerId, cube: bool) -> bool {
    super::in_v9_scope_v1()
        && !super::rule_h_v1::search_tie_disabled_v1()
        && (super::additions_v1::life_ward_present_v1(state)
            || state.stack.iter().any(|item| {
                item.targets
                    .iter()
                    .any(|target| matches!(target, Target::StackItem(_)))
            })
            || super::hideaway_v1::search_tie_v1(state, actor, cube))
}
