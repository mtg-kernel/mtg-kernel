//! Rules for the newer keyword mechanics of the MageZero Standard pool
//! (`standard-magezero-fixtures`) that are player- or game-scoped rather
//! than printed on one triggered or activated ability.
//!
//! Speed (Aetherdrift): "Start your engines!" is a static ability that gives
//! its controller speed 1 if they have none. Each player with speed then has
//! the inherent triggered ability "Whenever one or more opponents lose life
//! during your turn, if your speed is less than 4, increase your speed by 1.
//! This ability triggers only once each turn." The player's inherent trigger
//! joins the ordinary APNAP trigger-ordering and priority windows. "Max speed"
//! abilities read `speed == 4`.
//!
//! Day and night (726): the designation starts when a daybound permanent
//! appears and changes as each turn begins. Daybound/nightbound permanents
//! are brought in line with it at the state-check point (`sync_day_night`)
//! rather than at the instant the designation changes; a daybound card
//! entering at night enters transformed (`enters_transformed_at_night`).
//!
//! Crimes (Outlaws of Thunder Junction, 700.13) are logged as
//! `CommittedEvent::CrimeCommitted` when a spell, activated ability or
//! triggered ability finishes targeting (`engine::log_final_targeting_events`).

use crate::card_def::{CardType, Keywords, CARD_DEFS};
use crate::event::CommittedEvent;
use crate::event_history_v1::EventKindV1;
use crate::ids::{ObjectId, PlayerId};
use crate::mana::{Cost, PaymentPlan, Pip};
use crate::state::{
    AbilitySourceContractV4, CreatureDeathTurnV1, DayNightV1, DescendedTurnV1, GameState, SpeedV1,
    StackItem, Target, Zone,
};

/// Definitions with "Start your engines!". The eternal catalog's Momentum
/// Breaker has it too (`eternal_e9b_v1`).
pub(crate) fn has_start_your_engines(card_def: u16) -> bool {
    CARD_DEFS.get(usize::from(card_def)).is_some_and(|def| {
        def.name == "Burnout Bashtronaut" || crate::eternal_e9b_v1::starts_engines(def.name)
    })
}

/// The player's current speed; zero means the player has no speed.
pub fn speed(state: &GameState, player: PlayerId) -> u8 {
    state
        .speed_v1
        .map_or(0, |speed| speed.speeds[player.index()])
}

/// State-check half of "Start your engines!": any player who controls a
/// permanent with it and has no speed gets speed 1. Idempotent.
pub(crate) fn start_your_engines(state: &mut GameState) {
    for player in [PlayerId::P0, PlayerId::P1] {
        if speed(state, player) != 0 {
            continue;
        }
        let starts = state.players[player.index()]
            .battlefield
            .iter()
            .copied()
            .find(|&id| {
                has_start_your_engines(state.objects.get(id).card_def)
                    && crate::continuous_characteristics_v1::printed_abilities_active(state, id)
            });
        if let Some(source) = starts {
            let contract = AbilitySourceContractV4::capture(state, source);
            let speed = state.speed_v1.get_or_insert(SpeedV1 {
                speeds: [0; 2],
                last_increase: None,
                sources: [None; 2],
            });
            speed.speeds[player.index()] = 1;
            speed.sources[player.index()] = Some(contract);
        }
    }
}

fn opponent_lost_life(events: &[CommittedEvent], active: PlayerId) -> bool {
    let opponent = active.opponent();
    events.iter().any(|event| match event {
        CommittedEvent::LifeLoss { player, amount } => *player == opponent && *amount > 0,
        CommittedEvent::Damage { target, amount, .. } => {
            *target == Target::Player(opponent) && *amount > 0
        }
        _ => false,
    })
}

/// Speed's once-per-turn increase for the active player, applied to one
/// committed event batch.
pub(crate) fn note_life_loss(
    state: &mut GameState,
    events: &[CommittedEvent],
) -> Option<crate::trigger::PendingTrigger> {
    let current = state.speed_v1?;
    let active = state.active_player;
    let stamp = CreatureDeathTurnV1 {
        turn: state.turn_key_v1(),
        active_player: active,
    };
    let player_speed = current.speeds[active.index()];
    if player_speed == 0
        || player_speed >= SpeedV1::MAX
        || current.last_increase == Some(stamp)
        || !opponent_lost_life(events, active)
    {
        return None;
    }
    let source = current.sources[active.index()].or_else(|| {
        state
            .objects
            .iter()
            .find(|(_, object)| {
                object.controller == active && has_start_your_engines(object.card_def)
            })
            .map(|(id, _)| AbilitySourceContractV4::capture(state, id))
    })?;
    state
        .speed_v1
        .as_mut()
        .expect("checked above")
        .last_increase = Some(stamp);
    Some(crate::trigger::PendingTrigger {
        controller: active,
        source: source.source,
        granted_by: None,
        effect: crate::effect::EffectOp::IncreaseSpeed { player: active },
        is_madness_offer: false,
        kicked: false,
        target_spec: crate::card_def::TargetSpec::None,
        targets: Vec::new(),
        target_contracts: Vec::new(),
        placement_ordered: false,
        source_contract: Some(source),
        optional_additional_cost_paid: None,
        paid_cost_refs: Vec::new(),
    })
}

/// Keywords a battlefield permanent has from its own "Max speed" ability.
pub(crate) fn max_speed_keywords(state: &GameState, id: ObjectId) -> Keywords {
    let object = state.objects.get(id);
    if object.zone == Zone::Battlefield
        && CARD_DEFS
            .get(usize::from(object.card_def))
            .is_some_and(|def| def.name == "Burnout Bashtronaut")
        && speed(state, object.controller) >= SpeedV1::MAX
    {
        Keywords::DOUBLE_STRIKE
    } else {
        Keywords::NONE
    }
}

/// 700.13: whether a stack item's final targets make its controller commit
/// a crime: an opponent, a permanent or spell an opponent controls, or a
/// card in an opponent's graveyard.
pub(crate) fn targets_commit_crime(state: &GameState, item: &StackItem) -> bool {
    let controller = item.controller;
    item.targets.iter().any(|target| match *target {
        Target::StackItem(id) => state
            .stack
            .iter()
            .find(|item| item.v4.stack_item_id == id)
            .is_some_and(|item| item.controller != controller),
        Target::Player(player) => player != controller,
        Target::Object(id) => {
            let object = state.objects.get(id);
            match object.zone {
                Zone::Battlefield | Zone::Stack => object.controller != controller,
                Zone::Graveyard => object.owner != controller,
                _ => false,
            }
        }
    })
}

/// Printed "This creature can't block."
/// A creature card's permanent that currently isn't a creature: impending
/// with time counters, or an Enduring card returned as an enchantment.
pub(crate) fn not_a_creature(state: &GameState, id: ObjectId) -> bool {
    state
        .objects
        .try_get(id)
        .is_some_and(|object| object.v4.time_counters_v1 > 0 || object.v4.enduring_enchantment_v1)
}

fn is_enduring(card_def: u16) -> bool {
    CARD_DEFS
        .get(usize::from(card_def))
        .is_some_and(|def| matches!(def.name, "Enduring Curiosity" | "Enduring Innocence"))
}

/// Whether `object` was a creature as it last left the battlefield (logged
/// for Enduring cards' "if it was a creature").
pub(crate) fn was_creature_before_leaving(
    state: &GameState,
    object: ObjectId,
    zone_change_count: u32,
) -> bool {
    state
        .engine
        .event_history
        .scan_for_v1(&[EventKindV1::WasCreatureBeforeLeavingBattlefield])
        .iter()
        .rev()
        .any(|event| {
            matches!(
                event,
                CommittedEvent::WasCreatureBeforeLeavingBattlefield {
                    object: logged,
                    zone_change_count: logged_count,
                } if *logged == object && *logged_count == zone_change_count
            )
        })
}

pub(crate) fn cant_block(state: &GameState, id: ObjectId) -> bool {
    not_a_creature(state, id)
        || CARD_DEFS
            .get(usize::from(state.objects.get(id).card_def))
            .is_some_and(|def| {
                matches!(
                    def.name,
                    "Forsaken Miner" | "Phyrexian Mite Token" | "Skrelv, Defector Mite"
                )
            })
            && crate::continuous_characteristics_v1::printed_abilities_active(state, id)
}

/// The graveyard cards a player exiles to collect evidence `minimum`, or
/// `None` when their graveyard's total mana value falls short. Among the
/// subsets that reach the minimum it picks the smallest total, then the
/// fewest cards, then the earliest-found subset in graveyard order.
pub(crate) fn evidence_plan(
    state: &GameState,
    player: PlayerId,
    minimum: u16,
) -> Option<Vec<ObjectId>> {
    let cards: Vec<(ObjectId, usize)> = state.players[player.index()]
        .graveyard
        .iter()
        .map(|&id| {
            let mana_value = CARD_DEFS[usize::from(state.objects.get(id).card_def)].mana_value;
            (id, usize::from(mana_value))
        })
        .collect();
    let minimum = usize::from(minimum);
    let cap = minimum + cards.iter().map(|&(_, mv)| mv).max().unwrap_or(0);
    // best[sum] = fewest-card subset reaching exactly `sum` (sums above the
    // cap can never be the smallest total that reaches the minimum).
    let mut best: Vec<Option<Vec<usize>>> = vec![None; cap + 1];
    best[0] = Some(Vec::new());
    for (index, &(_, mana_value)) in cards.iter().enumerate() {
        for sum in (0..=cap.saturating_sub(mana_value)).rev() {
            let Some(base) = best[sum].as_ref() else {
                continue;
            };
            let next = sum + mana_value;
            if best[next]
                .as_ref()
                .is_none_or(|current| current.len() > base.len() + 1)
            {
                let mut chosen = base.clone();
                chosen.push(index);
                best[next] = Some(chosen);
            }
        }
    }
    let chosen = best.into_iter().skip(minimum).flatten().next()?;
    Some(chosen.into_iter().map(|index| cards[index].0).collect())
}

/// Daybound (front face) / nightbound (back face) transforming cards.
fn is_daybound(card_def: u16) -> bool {
    CARD_DEFS.get(usize::from(card_def)).is_some_and(|def| {
        matches!(
            def.name,
            "Brutal Cathar" | "Graveyard Trespasser" | "Outland Liberator"
        )
    })
}

/// 726.2: as a turn begins, day becomes night if the previous turn's active
/// player cast no spells that turn, and night becomes day if they cast two
/// or more. Called before the untap step resets spell counts.
pub(crate) fn advance_day_night(state: &mut GameState, previous_active: PlayerId) {
    let cast = state.players[previous_active.index()].spells_cast_this_turn;
    state.day_night_v1 = match state.day_night_v1 {
        Some(DayNightV1::Day) if cast == 0 => Some(DayNightV1::Night),
        Some(DayNightV1::Night) if cast >= 2 => Some(DayNightV1::Day),
        other => other,
    };
}

/// 726.2/702.145: it becomes day if a daybound permanent is on the
/// battlefield and it's neither; then daybound permanents show their front
/// face by day and their back face by night.
pub(crate) fn sync_day_night(state: &mut GameState) {
    if crate::step_bound_v1::crossed_v1(state).is_err() {
        return;
    }
    let daybound: Vec<ObjectId> = state
        .objects
        .iter()
        .filter(|(_, object)| object.zone == Zone::Battlefield && is_daybound(object.card_def))
        .map(|(id, _)| id)
        .collect();
    if daybound.is_empty() {
        return;
    }
    let designation = *state.day_night_v1.get_or_insert(DayNightV1::Day);
    let face = u8::from(designation == DayNightV1::Night);
    for id in daybound {
        #[cfg(test)]
        crate::step_bound_v1::late_writes_v1::note_if_crossed(
            state,
            "daybound transform iteration",
        );
        if state.objects.get(id).v4.face_index != face
            && !crate::copy_entry_v1::cannot_transform_in_place(state, id)
            && crate::event::try_propose_and_commit(
                state,
                crate::event::ProposedEvent::transform_in_place(id, face),
            )
            .is_err()
        {
            return;
        }
    }
}

/// A daybound card entering the battlefield at night enters transformed.
pub(crate) fn enters_transformed_at_night(state: &GameState, card_def: u16) -> bool {
    state.day_night_v1 == Some(DayNightV1::Night) && is_daybound(card_def)
}

/// Convoke's deterministic payment: the untapped creatures `player`
/// controls that pay part of `cost`, and the mana plan for the rest. Uses as
/// many creatures as possible, summoning-sick ones first, then battlefield
/// order. A creature pays a colored pip only when creatures of the right
/// colors can cover every colored pip (the cost's pips stay whole or go
/// entirely); otherwise creatures pay generic mana only. Returns `None`
/// unless at least one creature convokes and the remainder is payable.
pub(crate) fn convoke_plan(
    cost: &Cost,
    player: PlayerId,
    state: &GameState,
) -> Option<(Vec<ObjectId>, PaymentPlan)> {
    let mut creatures: Vec<ObjectId> = state.players[player.index()]
        .battlefield
        .iter()
        .copied()
        .filter(|&id| {
            let object = state.objects.get(id);
            object.controller == player
                && !object.tapped
                && crate::engine::object_has_type(state, id, crate::card_def::CardType::Creature)
        })
        .collect();
    creatures.sort_by_key(|&id| !state.objects.get(id).summoning_sick);

    // Try covering every colored pip with a creature of that color.
    let mut pip_payers = Vec::new();
    let mut available = creatures.clone();
    let all_colored = cost.pips.iter().all(|pip| matches!(pip, Pip::Colored(_)));
    if all_colored {
        for pip in cost.pips {
            let Pip::Colored(color) = pip else {
                unreachable!("checked above")
            };
            let mask = crate::card_def::mana_color_mask(*color);
            let Some(position) = available.iter().position(|&id| {
                // Painter's Servant's added color (eternal wave E9a).
                (state.objects.get(id).v4.effective_color_mask
                    | crate::eternal_legacy_e9a_v1::statics::painter_mask(state))
                    & mask
                    != 0
            }) else {
                pip_payers.clear();
                available = creatures.clone();
                break;
            };
            pip_payers.push(available.remove(position));
        }
    }
    let pips_paid = !cost.pips.is_empty() && pip_payers.len() == cost.pips.len();
    let generic_payers = usize::from(cost.generic).min(available.len());
    crate::mana::or_last_resort(
        || {
            (0..=generic_payers).rev().find_map(|generic_paid| {
                let mut tapped = if pips_paid {
                    pip_payers.clone()
                } else {
                    Vec::new()
                };
                tapped.extend_from_slice(&available[..generic_paid]);
                if tapped.is_empty() {
                    return None;
                }
                let remaining = Cost {
                    pips: if pips_paid { &[] } else { cost.pips },
                    generic: cost.generic - generic_paid as u8,
                    x_count: cost.x_count,
                };
                crate::mana::can_pay_excluding_sources(&remaining, 0, player, state, &tapped)
                    .map(|plan| (tapped, plan))
            })
        },
        Option::is_some,
    )
}

/// Cards whose leave-the-battlefield triggers read their last-known power.
fn needs_power_lki(card_def: u16) -> bool {
    CARD_DEFS
        .get(usize::from(card_def))
        .is_some_and(|def| matches!(def.name, "Heartfire Hero" | "Halana and Alena, Partners"))
}

/// Bookkeeping just before `object` changes zones: last-known power for
/// leave triggers, and descend (700.14) for a permanent card going to its
/// owner's graveyard.
pub(crate) fn before_zone_change(
    state: &mut GameState,
    object: ObjectId,
    to: Zone,
) -> crate::step_bound_v1::ChargeV1 {
    before_zone_change_with_power(state, object, to, None)
}
pub(crate) fn before_zone_change_with_power(
    state: &mut GameState,
    object: ObjectId,
    to: Zone,
    frozen: Option<i32>,
) -> crate::step_bound_v1::ChargeV1 {
    crate::step_bound_v1::crossed_v1(state)?;
    let live = state.objects.get(object);
    if live.zone == Zone::Battlefield && needs_power_lki(live.card_def) {
        let marker = CommittedEvent::PowerBeforeLeavingBattlefield {
            object,
            zone_change_count: live.zone_change_count,
            power: frozen.unwrap_or_else(|| crate::engine::effective_power(state, object)),
        };
        state.engine.event_log.push(marker.clone());
        state.engine.event_history.push(marker)?;
    }
    let live = state.objects.get(object);
    if live.zone == Zone::Battlefield
        && is_enduring(live.card_def)
        && crate::engine::object_has_type(state, object, CardType::Creature)
    {
        let marker = CommittedEvent::WasCreatureBeforeLeavingBattlefield {
            object,
            zone_change_count: live.zone_change_count,
        };
        state.engine.event_log.push(marker.clone());
        state.engine.event_history.push(marker)?;
    }
    record_descended_zone_change_v1(state, object, to);
    Ok(())
}
/// Native characteristic bookkeeping without publishing a departure receipt.
pub(crate) fn record_descended_zone_change_v1(state: &mut GameState, object: ObjectId, to: Zone) {
    let live = state.objects.get(object);
    let def = &CARD_DEFS[usize::from(live.card_def)];
    let permanent_card = [
        CardType::Artifact,
        CardType::Creature,
        CardType::Enchantment,
        CardType::Land,
        CardType::Planeswalker,
    ]
    .into_iter()
    .any(|card_type| def.has_type(card_type));
    if to == Zone::Graveyard && live.is_physical_card() && permanent_card {
        let owner = live.owner;
        let stamp = CreatureDeathTurnV1 {
            turn: state.turn_key_v1(),
            active_player: state.active_player,
        };
        let mut descended = state
            .descended_v1
            .filter(|descended| descended.turn == stamp)
            .unwrap_or(DescendedTurnV1 {
                turn: stamp,
                players: [false; 2],
            });
        descended.players[owner.index()] = true;
        state.descended_v1 = Some(descended);
    }
}

/// Whether `player` descended this turn.
pub(crate) fn descended_this_turn(state: &GameState, player: PlayerId) -> bool {
    state.descended_v1.is_some_and(|descended| {
        descended.turn
            == CreatureDeathTurnV1 {
                turn: state.turn_key_v1(),
                active_player: state.active_player,
            }
            && descended.players[player.index()]
    })
}

/// The last-known power logged for `object` as it left the battlefield.
pub(crate) fn power_before_leaving(state: &GameState, object: ObjectId) -> Option<i32> {
    state
        .engine
        .event_history
        .scan_for_v1(&[EventKindV1::PowerBeforeLeavingBattlefield])
        .iter()
        .rev()
        .find_map(|event| match event {
            CommittedEvent::PowerBeforeLeavingBattlefield {
                object: logged,
                power,
                ..
            } if *logged == object => Some(*power),
            _ => None,
        })
}

/// Unearth: "If it would leave the battlefield, exile it instead of putting
/// it anywhere else." Applied as every zone change commits, so state-based
/// deaths and sacrifices are redirected too.
pub(crate) fn unearth_exile_instead(
    state: &GameState,
    change: &mut crate::event::ZoneChangeProposed,
) {
    if change.to_zone != Zone::Exile
        && state
            .objects
            .try_get(change.object)
            .is_some_and(|object| object.zone == Zone::Battlefield && object.v4.unearthed_v1)
    {
        change.to_zone = Zone::Exile;
    }
}

/// Spree (702.172): the `+{N}` generic surcharge for each printed mode
/// index. Spree cards are modeled as one printed mode per legal mode set,
/// so the surcharge is the sum of the chosen modes' `+` costs.
pub(crate) fn spree_extra_generic(card_name: &str, mode: u8) -> Option<u8> {
    #[cfg(feature = "popular-202612-fixtures")]
    if let Some(extra) = crate::popular_w06_v1::mode_generic(card_name, mode) {
        return Some(extra);
    }
    match (card_name, mode) {
        // Spirit only, counter only, both.
        ("Phantom Interference", 0) => Some(3),
        ("Phantom Interference", 1) => Some(1),
        ("Phantom Interference", 2) => Some(4),
        _ => None,
    }
}

/// The part of a Spree mode set that precedes a counter-unless-pays mode.
/// That counter must stay a rooted program, so the earlier printed mode runs
/// here, at resolution, once the spell's targets have been checked.
pub(crate) fn spree_mode_prelude(card_name: &str, mode: u8) -> Option<crate::effect::EffectOp> {
    match (card_name, mode) {
        ("Phantom Interference", 2) => Some(crate::effect::EffectOp::CreateToken {
            token_def: crate::card_def::card_id_by_name("Spirit Token")
                .expect("Spirit Token in CARD_DEFS"),
            controller: crate::effect::PlayerRef::Controller,
        }),
        _ => None,
    }
}

/// Flourishing Bloom-Kin gets +1/+1 for each Forest its controller controls.
pub(crate) fn controlled_forest_boost(state: &GameState, id: ObjectId) -> i128 {
    let Some(object) = state.objects.try_get(id) else {
        return 0;
    };
    if object.zone != Zone::Battlefield
        || CARD_DEFS
            .get(usize::from(object.card_def))
            .is_none_or(|def| def.name != "Flourishing Bloom-Kin")
        || !crate::continuous_characteristics_v1::printed_abilities_active(state, id)
    {
        return 0;
    }
    state.players[object.controller.index()]
        .battlefield
        .iter()
        .filter(|&&land| {
            crate::engine::has_effective_subtype(state, land, crate::card_def::Subtype::Forest)
        })
        .count() as i128
}

/// One name-keyed static rule above, as the rules-vector extractor
/// describes it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum StandardKeywordStaticV1 {
    /// "Start your engines!" (the controller gets speed), and double strike
    /// while its controller is at max speed.
    StartYourEnginesMaxSpeedDoubleStrike,
    /// "This creature can't block."
    CantBlock,
    /// Daybound / nightbound: transforms with the day/night designation.
    DayboundNightbound,
    /// Gets +1/+1 for each Forest its controller controls.
    PlusOnePerControlledForest,
}

/// The statics this module applies for the definition named `name`. Every
/// name keyed above has an entry except the bookkeeping-only ones (Enduring
/// last-known creature status, last-known power for leave triggers) and
/// Spree, which the extractor reads through `spree_extra_generic`.
pub(crate) fn rules_vector_statics(name: &str) -> &'static [StandardKeywordStaticV1] {
    match name {
        "Burnout Bashtronaut" => &[StandardKeywordStaticV1::StartYourEnginesMaxSpeedDoubleStrike],
        "Forsaken Miner" | "Phyrexian Mite Token" | "Skrelv, Defector Mite" => {
            &[StandardKeywordStaticV1::CantBlock]
        }
        "Brutal Cathar" | "Graveyard Trespasser" => &[StandardKeywordStaticV1::DayboundNightbound],
        "Flourishing Bloom-Kin" => &[StandardKeywordStaticV1::PlusOnePerControlledForest],
        _ => &[],
    }
}
