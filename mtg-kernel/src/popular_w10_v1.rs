//! "Whenever you attack this turn" grants and temporary attacking tokens.
//! The grant belongs to the resolving ability's controller. Neither it nor
//! its delayed sacrifice needs the original permanent to remain in play.

use crate::card_def::{card_id_by_name, TargetSpec};
use crate::doubling_season_v48::{ReplacementInputV48, TokenEntryV48};
use crate::effect::{EffectContinuation, EffectObjectBinding, EffectOp, ExecCtx};
use crate::eternal_cards_v1::e3::{self, E3ChoiceKindV1, E3ChoiceV1};
use crate::eternal_cards_v1::{delayed_trigger, EternalOpV1};
use crate::eternal_e5a_v1::bind;
use crate::eternal_legacy_e5b_v1::{E5bOpV1, MobilizedV1};
use crate::event::{self, CommittedEvent, ProposedEvent};
use crate::ids::{ObjectId, PlayerId};
use crate::standard_cards_v1::StandardOpV1;
use crate::state::{AbilitySourceContractV4, GameState, ObjectLinkV4, Step, Target};
use crate::step_bound_v1::{self, BoundCrossedV1};
use crate::trigger::PendingTrigger;
use serde::{Deserialize, Serialize};

#[cfg(test)]
mod tests;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum AttackTokensV1 {
    TwoRedWarriors,
}

impl AttackTokensV1 {
    fn batch(self, controller: PlayerId) -> Vec<ProposedEvent> {
        let (name, count) = match self {
            Self::TwoRedWarriors => ("Warrior Token", 2),
        };
        let mut entry = ProposedEvent::create_token(
            card_id_by_name(name).expect("registered attacking token"),
            controller,
        );
        if let ProposedEvent::CreateToken(token) = &mut entry {
            token.entry_tapped = true;
            token.initialization_v48 = Some(TokenEntryV48 {
                attacking: true,
                ..Default::default()
            });
        }
        vec![entry; count]
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct GrantV1 {
    source: AbilitySourceContractV4,
    controller: PlayerId,
    tokens: AttackTokensV1,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StateV1 {
    grants: Vec<GrantV1>,
}

impl StateV1 {
    pub(crate) fn is_empty(&self) -> bool {
        self.grants.is_empty()
    }
}

impl std::hash::Hash for StateV1 {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        if !self.is_empty() {
            b"popular-w10/v1".hash(state);
            self.grants.hash(state);
        }
    }
}

/// Install one independent grant per resolution, including repeated
/// activations of a single permanent. The source contract is its LKI.
pub(crate) fn arm_attack_tokens(ctx: &ExecCtx, state: &mut GameState, tokens: AttackTokensV1) {
    let Some(source) = ctx.ability_source_contract else {
        return;
    };
    state
        .eternal_v1
        .get_or_insert_with(Default::default)
        .popular_w10
        .grants
        .push(GrantV1 {
            source,
            controller: ctx.controller,
            tokens,
        });
}

/// Actual turn entry also covers extra turns and turns ended before their
/// end step. The separate sacrifice records wait for an actual end step.
pub(crate) fn begin_turn(state: &mut GameState, _player: PlayerId) {
    if let Some(eternal) = state.eternal_v1.as_mut() {
        eternal.popular_w10.grants.clear();
    }
}

fn active_grants(state: &GameState) -> impl Iterator<Item = &GrantV1> {
    state
        .eternal_v1
        .iter()
        .flat_map(|eternal| &eternal.popular_w10.grants)
        .filter(move |grant| grant.controller == state.active_player)
}

/// Request declaration events even for a lone vigilant attacker with no
/// printed attack triggers. Empty declarations still emit none.
pub(crate) fn observes_attacks(state: &GameState) -> bool {
    active_grants(state).next().is_some()
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum OpV1 {
    CreateAttackTokens(AttackTokensV1),
}

impl OpV1 {
    pub(crate) fn contains_player_choice(&self) -> bool {
        matches!(self, Self::CreateAttackTokens(_))
    }
}

/// The engine collects each declaration in one batch. This fires once per
/// grant for that whole batch and fires again for each extra combat. Tokens
/// entering attacking never generate DeclaredAttacker events.
pub(crate) fn delayed_triggers(
    state: &mut GameState,
    events: &[CommittedEvent],
) -> Vec<PendingTrigger> {
    if !observes_attacks(state)
        || !events.iter().any(|event| {
            matches!(event, CommittedEvent::DeclaredAttacker { controller, .. }
                if *controller == state.active_player)
        })
    {
        return Vec::new();
    }
    active_grants(state)
        .map(|grant| {
            delayed_trigger(
                grant.source,
                grant.controller,
                EffectOp::StandardV1(StandardOpV1::EternalV1(EternalOpV1::PopularW10V1(
                    OpV1::CreateAttackTokens(grant.tokens),
                ))),
            )
        })
        .collect()
}

pub(crate) fn delayed_effect_matches(name: &str, effect: &EffectOp) -> bool {
    name == "Dalkovan Encampment"
        && matches!(
            effect,
            EffectOp::StandardV1(StandardOpV1::EternalV1(
                EternalOpV1::PopularW10V1(OpV1::CreateAttackTokens(AttackTokensV1::TwoRedWarriors))
                    | EternalOpV1::E5bV1(E5bOpV1::SacrificeMobilizedV1 { .. })
            ))
        )
}

pub(crate) fn trigger_target_spec(name: &str, effect: &EffectOp) -> Option<TargetSpec> {
    delayed_effect_matches(name, effect).then_some(TargetSpec::None)
}

/// CR 508.4. Choose separately for each entrant, including replacement
/// copies. None denotes the defending player. Each planeswalker is also in
/// the prompt's exact battlefield bindings throughout the selection.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChoiceV1 {
    tokens: AttackTokensV1,
    count: usize,
    defenders: Vec<Option<ObjectLinkV4>>,
}

impl ChoiceV1 {
    pub(crate) fn chooser_private(&self) -> bool {
        false
    }

    pub(crate) fn public_purpose(&self) -> crate::rl::TargetSelectionPurposeV4 {
        crate::rl::TargetSelectionPurposeV4::EffectTargets
    }
}

fn defending_walkers(state: &GameState, player: PlayerId) -> Vec<ObjectId> {
    if state.active_player == player
        && state.engine.combat.attackers_declared
        && matches!(
            state.step,
            Step::DeclareAttackers | Step::DeclareBlockers | Step::CombatDamage
        )
    {
        crate::attack_target_v1::defending_planeswalkers(state, player.opponent())
    } else {
        Vec::new()
    }
}

/// A synchronous caller can only resolve the unambiguous case.
pub(crate) fn execute(op: &OpV1, ctx: &ExecCtx, state: &mut GameState) {
    let OpV1::CreateAttackTokens(tokens) = *op;
    if !defending_walkers(state, ctx.controller).is_empty()
        || create(state, ctx, tokens, &[]).is_err()
    {
        if let Err(crossed) = step_bound_v1::crossed_v1(state) {
            crossed.settle_at(state, ctx.source);
        } else {
            state.engine.halted = Some((
                crate::engine::UnsupportedMechanic::InvalidEffectContinuation,
                ctx.source,
            ));
        }
    }
}

pub(crate) fn drive(
    state: &mut GameState,
    continuation: &mut EffectContinuation,
    op: &OpV1,
    path: Vec<u16>,
) -> Result<bool, String> {
    let OpV1::CreateAttackTokens(tokens) = *op;
    let player = continuation.ctx.controller;
    let defender = player.opponent();
    let walkers = defending_walkers(state, player);
    if !walkers.is_empty() {
        // Use the batch's two replacement owners on the unchanged board.
        // Only the original requests are committed, after all answers.
        let expanded =
            crate::eternal_cube_c9c_v1::expand_doubled_tokens(state, tokens.batch(player))?;
        let count =
            ReplacementInputV48::capture(state, player).replaced_token_count(expanded.len())?;
        let choice = E3ChoiceV1 {
            kind: E3ChoiceKindV1::PopularW10V1(ChoiceV1 {
                tokens,
                count,
                defenders: Vec::new(),
            }),
            player,
            candidates: std::iter::once(Target::Player(defender))
                .chain(walkers.iter().copied().map(Target::Object))
                .collect(),
            bindings: walkers.into_iter().map(|id| bind(state, id)).collect(),
            min: 1,
            max: 1,
            ordered: false,
            path,
            remaining: continuation.frames.clone(),
        };
        e3::offer(continuation, choice);
        return Ok(true);
    }
    create(state, &continuation.ctx, tokens, &[])?;
    Ok(false)
}

pub(crate) fn finish_selection(
    state: &mut GameState,
    continuation: &mut EffectContinuation,
    choice: &E3ChoiceV1,
    kind: &ChoiceV1,
    bindings: Vec<EffectObjectBinding>,
) -> Result<bool, String> {
    let mut next = kind.clone();
    next.defenders
        .push(bindings.first().map(|binding| ObjectLinkV4 {
            object: binding.object,
            zone_change_count: binding.expected_zone_change_count,
        }));
    if next.defenders.len() < next.count {
        e3::offer(
            continuation,
            E3ChoiceV1 {
                kind: E3ChoiceKindV1::PopularW10V1(next),
                ..choice.clone()
            },
        );
        return Ok(true);
    }
    create(state, &continuation.ctx, next.tokens, &next.defenders)?;
    Ok(false)
}

fn create(
    state: &mut GameState,
    ctx: &ExecCtx,
    tokens: AttackTokensV1,
    defenders: &[Option<ObjectLinkV4>],
) -> Result<(), String> {
    let source = ctx
        .ability_source_contract
        .ok_or("attack trigger lost its source")?;
    let start = state.engine.event_history.len();
    event::try_propose_and_commit_batch(state, tokens.batch(ctx.controller))
        .map_err(BoundCrossedV1::into_native_v1)?;
    if state.engine.halted.is_some() {
        return Ok(());
    }
    // Capture the actual creations, not the number requested or the other
    // Warriors on the battlefield. A new token begins at incarnation zero.
    let created: Vec<_> = state
        .engine
        .event_history
        .range_v2(start..)
        .iter()
        .filter_map(|event| match *event {
            CommittedEvent::CreateToken {
                object, controller, ..
            } if controller == ctx.controller => Some(ObjectLinkV4 {
                object,
                zone_change_count: 0,
            }),
            _ => None,
        })
        .collect();
    if !defenders.is_empty() && defenders.len() != created.len() {
        return Err("attacking token roster changed during defender selection".into());
    }
    for (token, defender) in created.iter().zip(defenders) {
        if let Some(walker) = defender {
            crate::attack_target_v1::inherit_ninjutsu_target(state, token.object, *walker);
        }
    }
    // Mobilize already queues one ability per group at the next end step
    // and checks each incarnation and its controller again on resolution.
    if !created.is_empty() {
        state
            .eternal_v1
            .get_or_insert_with(Default::default)
            .e5b
            .mobilized
            .push(MobilizedV1 {
                source,
                controller: ctx.controller,
                tokens: created,
            });
    }
    Ok(())
}
