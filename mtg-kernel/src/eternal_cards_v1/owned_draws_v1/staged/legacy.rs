use super::*;
use crate::ids::{ObjectId, StackItemId};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum AttemptScope {
    ResumedDraw,
    #[cfg(feature = "eternal-fixtures")]
    ReplacementOffer,
    /// Attempts at a printed draw before its first recorded charge.
    #[cfg(feature = "eternal-fixtures")]
    BeforeFirstCharge,
    #[cfg(feature = "eternal-fixtures")]
    BeforeNativeAttempt,
}

/// Whether `row` opens a draw attempt that a different, already resolved item
/// charged. `Some(false)` ends any such attempt before it, and `None` says
/// nothing about ownership. A draw marker alone charges no attempt.
fn opens_response_attempt(
    state: &GameState,
    item: StackItemId,
    history: &[CommittedEvent],
    row: &CommittedEvent,
) -> Option<bool> {
    let CommittedEvent::EternalOwnedDrawV1 { journal } = row else {
        return None;
    };
    let owner = match journal.as_ref() {
        JournalV1::DrawAttemptV1 { item: owner, .. } => Some(*owner),
        JournalV1::GeneratedDrawV1 { .. } | JournalV1::DrawInputBatchV1 { .. } => None,
        // A native draw records each attempt's end. The next one follows
        // until its fixed total is complete.
        JournalV1::Completed {
            started_at,
            ordinal,
        } => match history.get(*started_at) {
            Some(CommittedEvent::EternalOwnedDrawV1 { journal }) => journal
                .start()
                .filter(|(_, attempts)| *ordinal < attempts.saturating_sub(1))
                .map(|(started, _)| started.item),
            _ => None,
        },
        other => Some(other.start()?.0.item),
    };
    Some(owner.is_some_and(|owner| {
        owner != item
            && owner.0 != 0
            && owner.0 <= state.engine.next_stack_item_id
            && !state
                .stack
                .iter()
                .any(|waiting| waiting.v4.stack_item_id == owner)
    }))
}

/// Where the draws of a spell cast at `cast` can begin: after the last
/// response that was cast or copied above it and has left the stack. A copy
/// and a prepared spell leave it without a zone change. Any other departure
/// proves nothing.
fn after_cast_responses(history: &[CommittedEvent], cast: usize) -> usize {
    let mut responses: Vec<ObjectId> = Vec::new();
    let mut cast_items: Vec<StackItemId> = Vec::new();
    let mut start = cast + 1;
    for (at, row) in history.iter().enumerate().skip(cast + 1) {
        let left = match row {
            CommittedEvent::SpellCast { spell, .. } => {
                responses.push(*spell);
                // The receipt right before a cast names its stack identity.
                if let CommittedEvent::PublishedCastIdentityV1 { receipt } = &history[at - 1] {
                    cast_items.push(receipt.stack_item_id);
                }
                false
            }
            CommittedEvent::SpellCopyCreatedV1 { copy, .. } => {
                responses.push(*copy);
                false
            }
            CommittedEvent::ZoneChange {
                object,
                from: Zone::Stack,
                ..
            }
            | CommittedEvent::SpellCopyCeasedV1 { copy: object, .. } => responses.contains(object),
            CommittedEvent::PrepareCopyCeasedV1 { stack_item_id } => {
                cast_items.contains(stack_item_id)
            }
            _ => false,
        };
        if left {
            start = at + 1;
        }
    }
    start
}

/// Whether the response attempt that `row` opens makes a single draw. A native
/// draw records every attempt, those Quantum Riddler adds included.
fn makes_one_draw(row: &CommittedEvent) -> bool {
    !matches!(row, CommittedEvent::EternalOwnedDrawV1 { journal }
        if matches!(journal.as_ref(), JournalV1::DrawAttemptV1 { .. }))
}

/// The end of the result at `at`. Elspeth, Storm Slayer makes 2^n Treasures of
/// one: adjacent rows, each with its own token. Unless the whole creation is
/// there, only the first row is the attempt's.
fn token_batch_end(state: &GameState, history: &[CommittedEvent], at: usize) -> usize {
    let CommittedEvent::CreateToken {
        token_def,
        controller,
        ..
    } = &history[at]
    else {
        return at + 1;
    };
    let doublers = crate::eternal_cube_c9c_v1::token_doubler_count_before(state, *controller, at);
    let mut tokens = std::collections::BTreeSet::new();
    u32::try_from(doublers)
        .ok()
        .and_then(|doublers| 1usize.checked_shl(doublers))
        .and_then(|size| at.checked_add(size))
        .filter(|&end| {
            history.get(at..end).is_some_and(|batch| {
                batch.iter().all(|row| {
                    matches!(row, CommittedEvent::CreateToken { object, token_def: def, controller: owner, .. }
                        if def == token_def && owner == controller && tokens.insert(*object))
                })
            })
        })
        .unwrap_or(at + 1)
}

/// Recover an unmarked prefix when loading a save written before per-attempt
/// receipts. A previous choice offer identifies its site. The physical Peer
/// and Decree are single-instruction spells with an independently recorded cast.
pub(crate) fn visit_attempts(
    state: &GameState,
    pending: &EffectContinuation,
    path: &[u16],
    end: usize,
    scope: AttemptScope,
    mut visit: impl FnMut(usize),
) -> (Option<usize>, u32) {
    let replacement_offer = scope != AttemptScope::ResumedDraw;
    #[cfg(feature = "eternal-fixtures")]
    let precise_boundary = scope == AttemptScope::BeforeNativeAttempt;
    #[cfg(not(feature = "eternal-fixtures"))]
    let precise_boundary = false;
    // Released offers keep their own suffix search over a response's draws.
    #[cfg(feature = "eternal-fixtures")]
    let credits_responses = matches!(
        scope,
        AttemptScope::BeforeFirstCharge | AttemptScope::BeforeNativeAttempt
    );
    #[cfg(not(feature = "eternal-fixtures"))]
    let credits_responses = false;
    let history = &state.engine.event_history[..end];
    let item = &pending.resolving_item;
    let offer = || {
        if !crate::effect::definition_has_nonterminal_discard(state, pending) {
            return None;
        }
        history.iter().enumerate().find_map(|(at, row)| match row {
            CommittedEvent::ResolutionDrawChoiceOfferedV1 {
                stack_item_id,
                path: recorded,
                player,
                ..
            } if *stack_item_id == item.v4.stack_item_id && recorded == path => Some((at, *player)),
            _ => None,
        })
    };
    let stop = || {
        let (drawer, card) = history.iter().find_map(|row| match row {
            CommittedEvent::MiracleDrawSuspendedV1 {
                stack_item_id,
                path: recorded,
                player,
                drawn,
                ..
            } if *stack_item_id == item.v4.stack_item_id && recorded == path => {
                Some((*player, drawn.object))
            }
            _ => None,
        })?;
        let at = history.iter().rposition(|row| matches!(row,CommittedEvent::Draw {player,object:Some(drawn)} if *player == drawer && *drawn == card))?;
        Some((at, drawer))
    };
    let inputs = || {
        use crate::effect::EffectOp;
        use crate::standard_cards_v1::StandardOpV1;
        let root = crate::effect::validated_definition_owned_root_effect(state, pending).ok()?;
        let (from, drawer) = match crate::effect::effect_op_at_structural_path(&root, path)? {
            EffectOp::DiscardUpToThenDraw { player, .. }
            | EffectOp::StandardV1(StandardOpV1::MayDiscardUpToThenDraw { player, .. }) => {
                (Zone::Hand, pending.ctx.resolve_player(*player, state))
            }
            EffectOp::StandardV1(StandardOpV1::EternalV1(
                crate::eternal_cards_v1::EternalOpV1::P3hV1(
                    crate::eternal_premodern_p3h_v1::P3hOpV1::DecreeOfPainV1,
                ),
            )) => (Zone::Battlefield, item.controller),
            _ => return None,
        };
        let at = history.iter().rposition(|row|matches!(row,CommittedEvent::ZoneChange {object,from: origin,to: Zone::Graveyard | Zone::Exile,..} if *origin == from &&
            (from == Zone::Battlefield || state.objects.try_get(*object).is_some_and(|card| card.owner == drawer))))?;
        Some((at + 1, drawer))
    };
    let cast = || {
        if !path.is_empty() || item.is_copy || item.kind != crate::state::StackItemKind::Spell {
            return None;
        }
        let def = state.objects.try_get(item.source)?.card_def;
        if crate::card_def::CARD_DEFS.get(usize::from(def))?.name != "Peer into the Abyss" {
            return None;
        }
        let Target::Player(drawer) = *pending.ctx.targets.first()? else {
            return None;
        };
        let cast = history.iter().rposition(
            |row| matches!(row,CommittedEvent::SpellCast{spell,..} if *spell == item.source),
        )?;
        // All responses have left the stack before this spell draws.
        let last_response = history[cast + 1..].iter().rposition(|row| {
            matches!(
                row,
                CommittedEvent::ZoneChange {
                    from: Zone::Stack,
                    ..
                }
            )
        });
        Some((last_response.map_or(cast + 1, |i| cast + 2 + i), drawer))
    };
    let sylvan = item.kind == crate::state::StackItemKind::TriggeredAbility
        && path == [0]
        && item.v4.ability_source_contract.is_some_and(|source| {
            crate::card_def::CARD_DEFS[usize::from(source.card_def)].name == "Sylvan Library"
        });
    let turn_draw = || {
        if !sylvan {
            return None;
        }
        let at = history.iter().rposition(
            |row| matches!(row,CommittedEvent::UpkeepBegan {player} if *player == item.controller),
        )?;
        Some((at + 1, item.controller))
    };
    let standstill = || {
        use crate::effect::EffectOp;
        use crate::eternal_cards_v1::EternalOpV1;
        use crate::eternal_premodern_p1b_v1::P1bOpV1;
        use crate::standard_cards_v1::StandardOpV1;
        let Some(EffectOp::StandardV1(StandardOpV1::EternalV1(EternalOpV1::P1bV1(
            P1bOpV1::StandstillV1 { caster },
        )))) = item.inline_effect.as_ref()
        else {
            return None;
        };
        if !path.is_empty() {
            return None;
        }
        let start = super::super::standstill::legacy_draw_start(state, &pending.ctx, end)?;
        Some((start, caster.opponent()))
    };
    let treasure = |row: &CommittedEvent, drawer| {
        replacement_offer
            && matches!(row, CommittedEvent::CreateToken { token_def,controller,.. }
            if crate::card_def::CARD_DEFS.get(usize::from(*token_def)).is_some_and(|def| def.name == "Treasure Token")
                && Some(*controller) == crate::eternal_sideboard_s1c_v1::statics::hullbreacher_controller(state, drawer))
    };
    // A printed draw may be nested or copied. Walk back from its first
    // actual Miracle draw (or its still-open choice) over completed draws
    // and whole dredges. A graveyard-to-hand move alone proves no attempt.
    let printed = || {
        use crate::effect::EffectOp;
        let stopped = if precise_boundary { None } else { stop() };
        if !replacement_offer && stopped.is_none() {
            return None;
        }
        let root = crate::effect::validated_definition_owned_root_effect(state, pending).ok()?;
        let (EffectOp::DrawCards { player, .. } | EffectOp::DrawCardsDynamic { player, .. }) =
            crate::effect::effect_op_at_structural_path(&root, path)?
        else {
            return None;
        };
        let drawer = pending.ctx.resolve_player(*player, state);
        // The highest stack identity and no earlier instruction: the physical
        // cast also bounds a prefix containing other event-time bookkeeping.
        // A renumbered save can give that identity to a spell that waited for
        // a response, whose draws are excluded here or by their own charges.
        if !item.is_copy
            && item.kind == crate::state::StackItemKind::Spell
            && item.v4.stack_item_id.0 == state.engine.next_stack_item_id
            && path
                .iter()
                .try_fold(root.as_ref(), |op, index| match op {
                    EffectOp::Sequence(ops) if *index == 0 => ops.first(),
                    _ => None,
                })
                .is_some()
        {
            if let Some(cast) = history.iter().rposition(|row| {
                matches!(row,
                CommittedEvent::SpellCast { spell, .. } if *spell == item.source)
            }) {
                let start = if credits_responses {
                    after_cast_responses(history, cast)
                } else {
                    cast + 1
                };
                return Some((start, drawer));
            }
        }
        if precise_boundary {
            return None;
        }
        let anchor = stopped.map_or(end, |(draw_at, _)| draw_at + 1);
        let unrelated = |row: &CommittedEvent| {
            let same_draw = match row {
                CommittedEvent::Draw { player, .. } => *player == drawer,
                CommittedEvent::ZoneChange {
                    object,
                    from: Zone::Library,
                    to: Zone::Graveyard | Zone::Exile,
                    ..
                }
                | CommittedEvent::ZoneChange {
                    object,
                    from: Zone::Graveyard,
                    to: Zone::Hand,
                    ..
                } => state
                    .objects
                    .try_get(*object)
                    .is_some_and(|card| card.owner == drawer),
                _ => treasure(row, drawer),
            };
            !same_draw
        };
        let cursor = history[..anchor]
            .iter()
            .rposition(unrelated)
            .map_or(0, |at| at + 1);
        Some((cursor, drawer))
    };
    let identified = if precise_boundary {
        // A physical spell's initial draw or Standstill's own sacrifice
        // identifies the occurrence. Suffixes and inferred inputs can also
        // include draws from a response or a different instruction.
        standstill()
    } else {
        offer()
            .or_else(inputs)
            .or_else(cast)
            .or_else(turn_draw)
            .or_else(standstill)
    };
    // Only a printed draw's inferred start can precede a response's draws.
    let credits_responses = credits_responses && identified.is_none();
    let boundary =
        identified
            .or_else(printed)
            .or_else(|| if precise_boundary { None } else { stop() });
    let Some((boundary, drawer)) = boundary else {
        return (None, 0);
    };
    let response_attempt = |row: &CommittedEvent| {
        if credits_responses {
            opens_response_attempt(state, item.v4.stack_item_id, history, row)
        } else {
            None
        }
    };
    // The next result belongs to a response's open attempt. Walking back over
    // results can stop right after the charge that owns the first of them.
    let opener = boundary
        .checked_sub(1)
        .map(|at| &history[at])
        .filter(|row| response_attempt(row) == Some(true));
    let mut responding = opener.is_some();
    let mut one_draw = opener.is_some_and(makes_one_draw);
    // The last result, with any Riddler extras after it, was a response's.
    let mut responded = false;
    // Hullbreacher replaced the last result.
    let mut made_treasure = false;
    // Where the tokens of a response's last result end.
    let mut batch_end = 0;
    let mut start = None;
    let mut turn_attempts = None;
    let mut answered = false;
    let mut extra_results = 0;
    let mut count = 0;
    let mut mill = None;
    let mut milled = 0usize;
    for (at, row) in history.iter().enumerate().skip(boundary) {
        if at < batch_end {
            continue;
        }
        if let Some(opens) = response_attempt(row) {
            responding = opens;
            extra_results = 0;
            if opens {
                one_draw = makes_one_draw(row);
                mill = None;
                milled = 0;
            }
        }
        let attempt = match row {
            CommittedEvent::ResolutionDrawChoiceOfferedV1 {
                stack_item_id,
                path: recorded,
                ..
            } if *stack_item_id == item.v4.stack_item_id && recorded == path => {
                answered = false;
                continue;
            }
            CommittedEvent::ResolutionDrawChoiceAnsweredV1 {
                stack_item_id,
                path: recorded,
            } if *stack_item_id == item.v4.stack_item_id && recorded == path => {
                visit(boundary);
                start.get_or_insert(boundary);
                count += 1;
                answered = true;
                continue;
            }
            CommittedEvent::Draw { player, .. } if *player == drawer => Some(at),
            row if treasure(row, drawer) => Some(at),
            CommittedEvent::ZoneChange {
                object, from, to, ..
            } if state
                .objects
                .try_get(*object)
                .is_some_and(|card| card.owner == drawer) =>
            {
                if *from == Zone::Library && matches!(to, Zone::Graveyard | Zone::Exile) {
                    mill.get_or_insert(at);
                    milled += 1;
                    continue;
                }
                if *from == Zone::Graveyard
                    && *to == Zone::Hand
                    && dredge::dredge_count(
                        crate::card_def::CARD_DEFS
                            [usize::from(state.objects.get(*object).card_def)]
                        .name,
                    )
                    .is_some_and(|n| usize::from(n) == milled)
                {
                    mill
                } else {
                    None
                }
            }
            // The other player's draw, dredge or Treasure is the result of
            // the attempt that is open, too.
            CommittedEvent::Draw { .. }
            | CommittedEvent::CreateToken { .. }
            | CommittedEvent::ZoneChange {
                from: Zone::Graveyard,
                to: Zone::Hand,
                ..
            } => {
                responding = false;
                continue;
            }
            _ => continue,
        };
        if let Some(at) = attempt {
            // The draw step completes its own instruction before the Library
            // trigger resolves. Its first successful draw can itself be dredged.
            let skip = turn_attempts.get_or_insert_with(|| {
                if sylvan {
                    super::super::initial_hand_len(state, drawer, at).map_or(1, |hand| {
                        1 + event::draw_instruction_extra_at_hand_size(state, drawer, 1, hand)
                    })
                } else {
                    0
                }
            });
            if *skip > 0 {
                *skip -= 1;
            } else {
                // The released non-native loop proposed one draw per unanswered
                // replacement. Riddler could produce several Draws or Treasures
                // for that one attempt. A dredge is already a complete attempt.
                let ordinary = replacement_offer
                    && (matches!(row, CommittedEvent::Draw { .. }) || treasure(row, drawer));
                // Hullbreacher leaves only a draw step's first draw alone, so
                // it replaces every draw Riddler adds after one it replaced.
                let another =
                    responded && made_treasure && matches!(row, CommittedEvent::Draw { .. });
                made_treasure = treasure(row, drawer);
                if ordinary && extra_results > 0 && !another {
                    extra_results -= 1;
                } else {
                    extra_results = if ordinary && !(responding && one_draw) {
                        super::super::initial_hand_len(state, drawer, at).map_or(0, |hand| {
                            event::draw_instruction_extra_at_hand_size(state, drawer, 1, hand)
                        })
                    } else {
                        0
                    };
                    responded = responding;
                    responding = false;
                    if !answered && !responded {
                        visit(at);
                        start.get_or_insert(at);
                        count += 1;
                    }
                }
                if responded {
                    batch_end = token_batch_end(state, history, at);
                }
            }
            answered = false;
        }
        mill = None;
        milled = 0;
    }
    (start, count)
}

/// The released engine could pause these generators at replacement choices,
/// but did not suspend their generated draws with a Miracle remainder.
pub(crate) fn requires_generator_receipt(state: &GameState, pending: &EffectContinuation) -> bool {
    let item = &pending.resolving_item;
    let definition = match item.kind {
        crate::state::StackItemKind::Spell => {
            state.objects.try_get(item.source).map(|c| c.card_def)
        }
        crate::state::StackItemKind::TriggeredAbility => {
            item.v4.ability_source_contract.map(|c| c.card_def)
        }
        _ => None,
    };
    definition.is_some_and(|def| {
        matches!(
            crate::card_def::CARD_DEFS[usize::from(def)].name,
            "Peer into the Abyss" | "Decree of Pain" | "Sylvan Library"
        )
    })
}
