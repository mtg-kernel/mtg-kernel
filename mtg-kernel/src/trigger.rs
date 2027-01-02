//! State-based actions and trigger collection.
//!
//! After every resolution (a spell/ability resolving, a land entering, a
//! turn-based draw -- anything that produced `CommittedEvent`s), the engine
//! calls `collect_and_process`: it matches the already-committed events,
//! runs SBAs to a fixed point, then matches any events those SBAs created.
//! The combined newly-pending triggers are returned in APNAP order for
//! `engine.rs` to place on the stack (or, if 2+ share a controller, to ask
//! that controller to order via `engine::Decision::OrderTriggers`).

use crate::card_def::{
    CardType, DynamicValueDef, Keywords, OptionalAdditionalCostDef, Subtype, TargetSpec,
};
use crate::effect::{
    CardTypePredicate, EffectCond, EffectObjectBinding, EffectOp, ObjectRef, PlayerRef, TargetRef,
};
use crate::event::CommittedEvent;
use crate::ids::{ObjectId, PlayerId};
use crate::state::{
    AbilitySourceContractV4, GameState, InitiativeTriggerKindV1, PaidCostRefV4,
    StackTargetContractV4, Target, UndercityRoomV1, Zone,
};
use serde::{Deserialize, Serialize};

#[cfg(feature = "standard-magezero-fixtures")]
mod standard_family_g_v1;
#[cfg(feature = "standard-magezero-fixtures")]
mod standard_lands_v2;
#[cfg(feature = "standard-magezero-fixtures")]
mod standard_legends_v1;

/// Trigger conditions this increment's kernel can match.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TriggerCondition {
    /// The permanent itself enters the battlefield (Voldaren Epicure).
    Etb,
    /// The permanent itself enters while its controller controls the named
    /// number of other permanents with the effective subtype. This is the
    /// trigger-time half of an intervening-if condition.
    EtbControlsOtherSubtypeCount {
        subtype: Subtype,
        minimum_count: u8,
    },
    /// The permanent itself enters while its controller has at least this
    /// many creature cards in their own graveyard. This is the trigger-time
    /// half of an intervening-if condition; the matching resolution-time
    /// recheck is `effect::EffectCond::ControllerGraveyardCreatureCardsAtLeast`.
    /// Webweaver Changeling is the first consumer.
    EtbIfGraveyardCreatureCardsAtLeast(u8),
    /// The permanent itself deals damage. Unused by any Burn 16 card this
    /// increment (kept from increment 2's shape -- see `trigger_matches`).
    DealsDamage,
    /// The controller casts an instant or sorcery spell -- any such
    /// spell, not just ones this permanent's controller controls the
    /// *source* of (Guttersnipe and Murmuring Mystic: "whenever you cast an
    /// instant or sorcery spell"). Matched against
    /// `CommittedEvent::SpellCast`, logged by `engine::finalize_cast`.
    CastInstantOrSorcery,
    /// The controller casts a noncreature spell -- any such spell, not just
    /// ones this permanent's controller controls the *source* of (Kessig
    /// Flamebreather: "whenever you cast a noncreature spell"). The
    /// noncreature predicate is the same `selected_spell_types` check
    /// Black Mage's Rod's equipment-granted trigger uses.
    CastNoncreatureSpell,
    /// This exact source spell is cast. Creature cast triggers function
    /// while their source is on the stack.
    CastSelf,
    /// The controller draws their `n`th card since the current turn began
    /// (Sneaky Snacker: "whenever you draw your third card in a turn").
    /// This ability functions from the graveyard (`home_zone: Graveyard`
    /// on its `TriggeredAbilityDef`), so unlike every other condition
    /// here it's checked with the source in the graveyard, not the
    /// battlefield.
    DrawNth(u32),
    /// This permanent moves from the battlefield to its owner's graveyard
    /// (700.4 "dies", generalized to any battlefield -> graveyard
    /// transition regardless of card type -- Clockwork Percussionist's
    /// death and Experimental Synthesizer's own sacrifice-cost ability both
    /// have this exact event shape, and neither card's Java source
    /// distinguishes "dies" from "put into a graveyard from the
    /// battlefield" in a way this pool needs to model separately). Checked
    /// with the source *currently in the graveyard* (`home_zone: Graveyard`
    /// -- see `Etb`'s doc for why the outer gate uses the post-event zone,
    /// not a "functions from" zone: by the time `collect_and_process` looks,
    /// the object has already moved there).
    LeftBattlefieldToGraveyard,
    /// This permanent leaves the battlefield for any destination. Unlike a
    /// dies trigger, this includes exile, hand, and library moves.
    LeftBattlefield,
    /// This permanent's controller sacrifices another permanent that had
    /// the named effective subtype immediately before leaving.
    SacrificeAnotherWithSubtype(Subtype),
    /// This permanent's controller sacrifices another permanent, with no
    /// subtype restriction (Gixian Infiltrator: "whenever you sacrifice
    /// another permanent").
    SacrificeAnotherPermanent,
    /// This creature deals combat damage to a player. The committed marker
    /// carries the source's exact zone-change generation.
    DealsCombatDamageToPlayer,
    /// 505.2, matched against `event::CommittedEvent::UpkeepBegan`: the
    /// beginning of an Upkeep step. `controller_only` selects "at the
    /// beginning of *your* upkeep" (Delver of Secrets, `true`) versus "at
    /// the beginning of *each* upkeep" (`false`, no pool card yet, kept for
    /// the shape); either way, exactly one Upkeep step happens per turn
    /// (the active player's), so a `false` source still fires only on
    /// turns where that upkeep is the active player's own.
    BeginningOfUpkeep {
        controller_only: bool,
    },
    /// Each successful draw by the source's controller, including every
    /// individual card in a multi-card draw.
    ControllerDraws,
    /// A different creature enters under the source's controller. A subtype
    /// filter restricts the entrant rather than the observing permanent.
    OtherControlledCreatureEnters {
        subtype: Option<Subtype>,
    },
    /// Declared as an attacker. Being put onto the battlefield attacking
    /// does not satisfy this event.
    Attacks,
    /// The source's controller declares one or more attackers ("whenever
    /// you attack", Adeline, Resplendent Cathar).
    ControllerAttacks,
    /// The source's controller declares attackers including at least one
    /// with this subtype ("whenever you attack with one or more Lizards",
    /// Hired Claw).
    ControllerAttacksWithSubtype(Subtype),
    ControlledLandEnters,
    ControllerGainsLife,
    ControllerAddedPlusOneCountersToSelf {
        max_per_turn: Option<u16>,
    },
    /// Exact attack declaration with a trigger-time intervening threshold gate.
    AttacksWithControllerGraveyardCardCountAtLeast(u8),
    BeginningControllerEndStepIfCreatureDied,
    BeginningControllerEndStep,
    /// The controller casts a creature spell (Quirion Beastcaller).
    CastCreatureSpell,
    /// The controller casts any spell (Hullbreaker Horror).
    CastSpell,
    /// The controller casts a spell whose mana value on the stack is at
    /// least this (Ascendant Packleader).
    CastSpellManaValueAtLeast(u16),
    /// A creature enters under the source's controller with greater power or
    /// greater toughness than the source has at that moment: the trigger-time
    /// half of Sharp-Eyed Rookie's and Evolving Adaptive's intervening if.
    /// `another` excludes the source itself.
    ControlledCreatureEntersOutgrowingSource {
        another: bool,
    },
    /// Each successful draw by the source controller's opponent (Razorkin
    /// Needlehead: "whenever an opponent draws a card").
    OpponentDraws,
    /// The source dies, and the battlefield incarnation that died had no
    /// counters of any kind (Unstoppable Slasher's intervening if). Reads
    /// `GameState::counter_lki_for`, which only `standard-magezero-fixtures`
    /// builds record.
    DiesWithoutCounters,
    /// The creature this Equipment is attached to deals combat damage to a
    /// player (Goldvein Pick). The committed marker's source incarnation
    /// must be the Equipment's exact current host.
    EquippedCreatureDealsCombatDamageToPlayer,
    /// Valiant: this permanent becomes the target of a spell
    /// or ability its controller controls for the first time each turn.
    /// Matched against `CommittedEvent::Targeted`, which every cast,
    /// activation, trigger placement and copy retarget logs once per
    /// targeted battlefield incarnation. "First time each turn" uses the
    /// same per-turn use ledger as Exemplar of Light's capped trigger.
    BecomesTargetOfControllerSpellOrAbilityFirstTimeEachTurn,
    /// Warp's delayed trigger, modeled on the warped incarnation itself: the
    /// beginning of the next end step after this permanent resolved from a
    /// warp cast (`ObjectStateV4::warped_v1`, cleared by any zone change).
    /// Warp permanents are cast at sorcery speed, so the next end step is
    /// always in the same turn.
    BeginningEndStepAfterWarp,
    /// "When this card becomes plotted" (`home_zone: Exile`): the plot
    /// special action's own move from hand to exile. `plot_spell` stamps
    /// `plotted_turn` before collecting triggers, and nothing else moves a
    /// card into exile with that stamp, so the move event plus the stamp
    /// identifies the plotting.
    BecomesPlotted,
    /// "Whenever you commit a crime" (`CommittedEvent::CrimeCommitted`).
    ControllerCommitsCrime,
    /// Training: this creature attacks alongside another attacking creature
    /// with greater power (`CommittedEvent::DeclaredAttacker`, read against
    /// the full declared attacker set).
    AttacksWithGreaterPowerAttacker,
    /// "...or transforms into [this front face]" (`CommittedEvent::
    /// Transformed` to face zero).
    TransformsIntoFrontFace,
    /// "At the beginning of your end step, if you descended this turn"
    /// (a permanent card you owned went to your graveyard this turn).
    BeginningControllerEndStepIfDescended,
    /// "Whenever a creature you control becomes the target of a spell or
    /// ability an opponent controls" (`CommittedEvent::Targeted`).
    ControlledCreatureBecomesTargetOfOpponent,
    /// "At the beginning of combat on your turn"
    /// (`CommittedEvent::BeginningOfCombat`).
    BeginningOfControllerCombat,
    /// Unearth's "exile it at the beginning of the next end step"
    /// (`ObjectStateV4::unearthed_v1`).
    BeginningEndStepAfterUnearth,
    /// Flurry: "Whenever you cast your second spell each turn"
    /// (`CommittedEvent::SpellCast`, read against the caster's
    /// `spells_cast_this_turn` immediately after the cast).
    ControllerCastsSecondSpellEachTurn,
    /// Impending: "At the beginning of your end step, remove a time counter
    /// from it", collected only while it has one.
    BeginningControllerEndStepWithTimeCounter,
    /// Enduring: "When this dies, if it was a creature" (a battlefield to
    /// graveyard `ZoneChange` preceded by
    /// `CommittedEvent::WasCreatureBeforeLeavingBattlefield`).
    DiesIfWasCreature,
    /// "Whenever a creature you control deals combat damage to a player".
    ControlledCreatureDealsCombatDamageToPlayer,
    /// "Whenever one or more other creatures you control with power N or
    /// less enter ... This ability triggers only once each turn."
    OtherControlledCreatureWithPowerAtMostEntersOncePerTurn(i32),
    /// Global first actual gain, independent of this permanent's entry time.
    ControllerFirstLifeGain {
        own_turn_only: bool,
    },
    /// One cast trigger for the controller's noncreature spell OR a spell
    /// with the named subtype. A spell satisfying both still triggers once.
    CastNoncreatureOrSubtype(Subtype),
    /// One declaration by the controller containing at least this many
    /// creatures. The observing source need not attack.
    ControllerAttacksWithAtLeastCreatures(u8),
    /// The controller casts any spell during another player's turn. This is
    /// a trigger-time restriction, not an intervening-if resolution gate.
    CastSpellDuringOpponentsTurn,
    /// This source attacks while its controller controls a creature with
    /// effective power at least four. Checked only when the event is captured.
    AttacksWhileControllerHasPowerFourCreature,
    /// Intervening condition checked at capture and by the resolving program.
    BeginningControllerCombatWithOtherCreaturePowerAtLeast(i32),
    /// Conditions owned by the Standard catalog's card module.
    StandardV1(crate::standard_cards_v1::StandardTriggerV1),
    ControlledArtifactEnters,
    AttacksIfControllerMostLife,
    AttacksPlayerWithMostLife,
    ControlledCreatureOrCreatureSpellBecomesTargetOfOpponent,
    TurnedFaceUp,
    CastSpellWithAnyColor(u8),
    ControlledCreatureWithSubtypeAttacks(Subtype),
    CastCreatureSpellPowerAtLeast(i32),
    /// Intervening Raid condition at capture; the effect rechecks at resolution.
    EtbAfterControllerAttackedThisTurn,
    /// This source or another creature it controlled dies. Captured before
    /// commitment, including all observers in a simultaneous death batch.
    ThisOrControlledCreatureDies,
    /// Controller end step with an intervening successful-declaration Raid gate.
    BeginningControllerEndStepAfterControllerAttackedThisTurn,
    /// Each end step, with an intervening creature-death gate.
    BeginningAnyEndStepIfCreatureDied,
    /// Counter-placement-time capture, independent of the placing player's identity.
    AnotherControlledNonHydraCreatureGetsPlusOneCounters,
    /// Scoped committed opposing-creature entry captures; generic matching is unused.
    OpponentCreatureEntersV1,
    /// Own end step with intervening actual opponent life loss.
    BeginningControllerEndStepIfOpponentLostLife,
    GarrukOwnEtbFerociousV1,
    GarrukControlledCreaturePowerEntryV1,
    ArahboThisOrOtherNontokenCatEntryV1,
    FishingPoleEquippedCreatureUntappedV39,
    /// Any OTHER nontoken effective creature death; captured on the prebatch battlefield.
    OtherNontokenCreatureDies,
    OpponentLosesLifeBatchV49,
    /// Intervening ferocious condition on the source controller's combat.
    /// A graveyard home zone is supplied by the printed ability definition.
    BeginningControllerCombatWithCreaturePowerAtLeast(i32),
    /// Controlled OTHER nontoken creature death, observed before the batch.
    OtherControlledNontokenCreatureDiesV1,
    /// Actual opposing casts; spell copies emit no cast event.
    OpponentCastsSpellV1,
    /// Precommit death capture checks the departed effective subtypes.
    DiesUnlessSubtype(Subtype),
    /// Nine-Lives Familiar dies with positive counters in its exact departure LKI.
    /// Appended to preserve the serialized discriminants of existing conditions.
    DiesWithRevivalCounterV1,
    /// A controlled nontoken creature dies without the named effective
    /// subtype, captured before the death batch. The source may itself die.
    ControlledNontokenCreatureDiesWithoutSubtypeV1(Subtype),
    /// Event-time native wave capture, not generic per-recipient matching.
    ControlledCreatureCombatDamageDuringOwnTurnV1,
    OpponentDiscardsV72,
    /// Captured by the shared discard transaction, including discard costs.
    ControllerDiscardsCardV1,
}

pub struct TriggeredAbilityDef {
    pub condition: TriggerCondition,
    /// Which zone the source must be in for this ability to function.
    /// Every keyworded/triggered ability in MTG works from the
    /// battlefield unless its reminder text says otherwise (like Sneaky
    /// Snacker's "from your graveyard").
    pub home_zone: Zone,
    /// 603.4 intervening-if gate checked when the event happens. An unkicked
    /// Goblin Bushwhacker must not create a stack item at all (as opposed to
    /// creating a trigger whose effect later resolves to a no-op).
    pub intervening_if_kicked: bool,
    /// Faerie Miscreant's trigger-time 603.4 gate. This is deliberately a
    /// same-definition board predicate rather than a card-name branch. The
    /// matching resolution-time gate lives in `EffectCond`.
    pub intervening_if_controls_another_source_card: bool,
    /// The printed face whose text carries this ability: 0 for the front
    /// face (every ability but a transforming card's back-face ones), 1 for
    /// the back face. Only a battlefield permanent showing that face
    /// triggers it.
    pub face_index: u8,
    pub effect: fn() -> EffectOp,
}

pub(crate) fn materialize_trigger_effect(
    trigger: &TriggeredAbilityDef,
    source: ObjectId,
    state: &GameState,
) -> EffectOp {
    materialize_trigger_source_program((trigger.effect)(), source, state)
}

fn materialize_trigger_source_program(
    effect: EffectOp,
    source: ObjectId,
    state: &GameState,
) -> EffectOp {
    match effect {
        EffectOp::Conditional { cond, then, else_ } => EffectOp::Conditional {
            cond,
            then: Box::new(materialize_trigger_source_program(*then, source, state)),
            else_: Box::new(materialize_trigger_source_program(*else_, source, state)),
        },
        EffectOp::BindAshrootAttackBoostV1 => {
            let live = state.objects.get(source);
            EffectOp::AshrootAttackBoostV1 {
                source: EffectObjectBinding {
                    object: source,
                    expected_zone: live.zone,
                    expected_zone_change_count: live.zone_change_count,
                },
            }
        }
        EffectOp::BindTemporaryBoostToTriggerSource { power, toughness } => {
            let live = state.objects.get(source);
            EffectOp::BoostBoundObjectUntilEndOfTurn {
                object: EffectObjectBinding {
                    object: source,
                    expected_zone: live.zone,
                    expected_zone_change_count: live.zone_change_count,
                },
                power,
                toughness,
            }
        }
        EffectOp::BindPlusOnePlusOneCounterToTriggerSource => {
            let live = state.objects.get(source);
            EffectOp::PutPlusOnePlusOneCounterOnBoundObject {
                object: EffectObjectBinding {
                    object: source,
                    expected_zone: live.zone,
                    expected_zone_change_count: live.zone_change_count,
                },
            }
        }
        EffectOp::BindAleshaRaidReturn => {
            EffectOp::AleshaRaidReturn {
                // Preserve trigger-time source power. A departure checkpoint
                // records engine-produced LKI before the source incarnation
                // changes zones, and updates this effect payload to match.
                source_power_lki: crate::engine::effective_power(state, source),
            }
        }
        EffectOp::BindWarpExileToTriggerSource => {
            let live = state.objects.get(source);
            EffectOp::WarpExileBoundObject {
                object: EffectObjectBinding {
                    object: source,
                    expected_zone: live.zone,
                    expected_zone_change_count: live.zone_change_count,
                },
            }
        }
        EffectOp::BindDoublePlusOneCountersToTriggerSource => {
            let live = state.objects.get(source);
            EffectOp::DoublePlusOneCountersOnBoundObject {
                object: EffectObjectBinding {
                    object: source,
                    expected_zone: live.zone,
                    expected_zone_change_count: live.zone_change_count,
                },
            }
        }
        EffectOp::BindOilCounterToTriggerSource => {
            let live = state.objects.get(source);
            EffectOp::PutOilCounterOnBoundObject {
                object: EffectObjectBinding {
                    object: source,
                    expected_zone: live.zone,
                    expected_zone_change_count: live.zone_change_count,
                },
            }
        }
        EffectOp::Sequence(steps) if steps.iter().any(contains_source_binding_template) => {
            EffectOp::Sequence(
                steps
                    .into_iter()
                    .map(|step| materialize_trigger_source_program(step, source, state))
                    .collect(),
            )
        }
        EffectOp::MaterializeStormCopies => {
            crate::engine::materialize_storm_copy_binding(state, source)
                .map(|binding| EffectOp::CreateStormCopies { binding })
                .unwrap_or(EffectOp::MaterializeStormCopies)
        }
        effect => effect,
    }
}

/// Whether a program still holds a source-binding template that
/// `materialize_trigger_source_program` must replace.
fn contains_source_binding_template(effect: &EffectOp) -> bool {
    match effect {
        EffectOp::BindTemporaryBoostToTriggerSource { .. }
        | EffectOp::BindAshrootAttackBoostV1
        | EffectOp::BindPlusOnePlusOneCounterToTriggerSource
        | EffectOp::BindAleshaRaidReturn
        | EffectOp::BindDoublePlusOneCountersToTriggerSource
        | EffectOp::BindOilCounterToTriggerSource => true,
        EffectOp::Sequence(steps) => steps.iter().any(contains_source_binding_template),
        _ => false,
    }
}

pub(crate) fn battlefield_entry_object(event: &CommittedEvent) -> Option<ObjectId> {
    match event {
        CommittedEvent::ZoneChange {
            object,
            to: Zone::Battlefield,
            ..
        }
        | CommittedEvent::CreateToken { object, .. } => Some(*object),
        _ => None,
    }
}

fn materialize_trigger_event_effect(
    trigger: &TriggeredAbilityDef,
    source: ObjectId,
    state: &GameState,
    event: &CommittedEvent,
) -> EffectOp {
    if let EffectOp::BindEntrantOutgrowsSourceThen { then } = (trigger.effect)() {
        if let Some(object) = battlefield_entry_object(event) {
            let live = state.objects.get(source);
            return EffectOp::IfEntrantOutgrowsSourceThen {
                entrant: EffectObjectBinding {
                    object,
                    expected_zone: Zone::Battlefield,
                    expected_zone_change_count: state.objects.get(object).zone_change_count,
                },
                source: EffectObjectBinding {
                    object: source,
                    expected_zone: live.zone,
                    expected_zone_change_count: live.zone_change_count,
                },
                then: Box::new(materialize_trigger_source_program(*then, source, state)),
            };
        }
    }
    if let Some(effect) =
        crate::standard_cards_v1::materialize_event(&(trigger.effect)(), event, state)
    {
        return effect;
    }
    if matches!(
        (trigger.effect)(),
        EffectOp::BindPlusOnePlusOneCounterToTriggerEventObject
    ) {
        if let Some(object) = battlefield_entry_object(event) {
            return EffectOp::PutPlusOnePlusOneCounterOnTriggerEventObject {
                object: EffectObjectBinding {
                    object,
                    expected_zone: Zone::Battlefield,
                    expected_zone_change_count: state.objects.get(object).zone_change_count,
                },
            };
        }
    }
    if let EffectOp::BindConvokedCreatureCountToLookTop { count, max_taken } = (trigger.effect)() {
        return EffectOp::LookTopTakeCreaturesManaValueAtMostThenShuffle {
            count,
            max_taken,
            max_mana_value: u16::from(state.objects.get(source).v4.convoked_creatures_v1),
        };
    }
    #[cfg(feature = "standard-magezero-fixtures")]
    if matches!(
        (trigger.effect)(),
        EffectOp::BindDamageOpponentEqualToSourceLastPower
    ) {
        return EffectOp::DealDamage {
            target: TargetRef::Opponent,
            amount: crate::standard_keywords_v1::power_before_leaving(state, source)
                .unwrap_or(0)
                .max(0),
        };
    }
    if matches!(
        (trigger.effect)(),
        EffectOp::BindPlusOneCounterOnAnotherTargetToTriggerTarget
    ) {
        if let CommittedEvent::Targeted { target, .. } = event {
            return EffectOp::PutPlusOnePlusOneCounterOnTargetOtherThan {
                other_than: *target,
            };
        }
    }
    if matches!((trigger.effect)(), EffectOp::BindIncubateToTriggerSpell) {
        if let CommittedEvent::SpellCast { spell, .. } = event {
            return EffectOp::Incubate {
                amount: spell_mana_value_on_stack(state, *spell),
            };
        }
    }
    materialize_trigger_effect(trigger, source, state)
}

/// A spell's mana value on the stack, including its announced X.
fn spell_mana_value_on_stack(state: &GameState, spell: ObjectId) -> u16 {
    state
        .stack
        .iter()
        .find(|item| item.source == spell)
        .map_or(0, |item| crate::engine::stack_spell_mana_value(state, item))
}

const fn etb_trigger(effect: fn() -> EffectOp) -> TriggeredAbilityDef {
    TriggeredAbilityDef {
        condition: TriggerCondition::Etb,
        home_zone: Zone::Battlefield,
        intervening_if_kicked: false,
        intervening_if_controls_another_source_card: false,
        face_index: 0,
        effect,
    }
}

const GAIN_ONE_LIFE_TRIGGERS: [TriggeredAbilityDef; 1] = [etb_trigger(gain_one_life_effect)];
const AJANIS_PRIDEMATE_TRIGGERS: [TriggeredAbilityDef; 1] = [TriggeredAbilityDef {
    condition: TriggerCondition::ControllerGainsLife,
    ..etb_trigger(writhing_chrysalis_counter_marker_effect)
}];
const MARAUDING_BLIGHT_PRIEST_TRIGGERS: [TriggeredAbilityDef; 1] = [TriggeredAbilityDef {
    condition: TriggerCondition::ControllerGainsLife,
    ..etb_trigger(opponent_loses_one_life_effect)
}];
const SANGUINE_SYPHONER_TRIGGERS: [TriggeredAbilityDef; 1] = [TriggeredAbilityDef {
    condition: TriggerCondition::Attacks,
    ..etb_trigger(sanguine_syphoner_effect)
}];

const HELPFUL_HUNTER_TRIGGERS: [TriggeredAbilityDef; 1] =
    [etb_trigger(ichor_wellspring_draw_effect)];
const PRIDEFUL_PARENT_TRIGGERS: [TriggeredAbilityDef; 1] = [etb_trigger(prideful_parent_effect)];
const HARE_APPARENT_TRIGGERS: [TriggeredAbilityDef; 1] = [etb_trigger(hare_apparent_effect)];

fn hare_apparent_effect() -> EffectOp {
    EffectOp::CreateTokensForOtherControlledCreaturesNamed {
        name: "Hare Apparent".into(),
        token_def: crate::card_def::card_id_by_name("Rabbit Token")
            .expect("Rabbit Token in CARD_DEFS"),
    }
}
const ICEWIND_ELEMENTAL_TRIGGERS: [TriggeredAbilityDef; 1] =
    [etb_trigger(icewind_elemental_effect)];

const DREADWING_SCAVENGER_TRIGGERS: [TriggeredAbilityDef; 2] = [
    etb_trigger(icewind_elemental_effect),
    TriggeredAbilityDef {
        condition: TriggerCondition::Attacks,
        ..etb_trigger(icewind_elemental_effect)
    },
];

const MISCHIEVOUS_PUP_TRIGGERS: [TriggeredAbilityDef; 1] = [etb_trigger(mischievous_pup_effect)];

fn mischievous_pup_effect() -> EffectOp {
    EffectOp::MoveAllTargets {
        to_zone: Zone::Hand,
    }
}

const FELIDAR_SAVIOR_TRIGGERS: [TriggeredAbilityDef; 1] = [etb_trigger(felidar_savior_effect)];

const ARMASAUR_GUIDE_TRIGGERS: [TriggeredAbilityDef; 1] = [TriggeredAbilityDef {
    condition: TriggerCondition::ControllerAttacksWithAtLeastCreatures(3),
    ..etb_trigger(armasaur_guide_effect)
}];

const ARBITER_OF_WOE_TRIGGERS: [TriggeredAbilityDef; 1] = [etb_trigger(arbiter_of_woe_effect)];

const ARCHMAGE_OF_RUNES_TRIGGERS: [TriggeredAbilityDef; 1] = [TriggeredAbilityDef {
    condition: TriggerCondition::CastInstantOrSorcery,
    ..etb_trigger(draw_one_effect)
}];

fn arbiter_of_woe_effect() -> EffectOp {
    EffectOp::Sequence(vec![
        burglar_rat_effect(),
        EffectOp::LoseLife {
            player: PlayerRef::Opponent,
            amount: 2,
        },
        ichor_wellspring_draw_effect(),
        EffectOp::GainLife {
            player: PlayerRef::Controller,
            amount: 2,
        },
    ])
}

fn armasaur_guide_effect() -> EffectOp {
    EffectOp::AddCountersToTarget {
        target_index: 0,
        optional: false,
        plus1_plus1: 1,
        lifelink: 0,
        stun: 0,
    }
}

fn felidar_savior_effect() -> EffectOp {
    EffectOp::Sequence(
        (0..2)
            .map(|target_index| EffectOp::Conditional {
                cond: EffectCond::TargetIsLegalForAbility {
                    index: target_index,
                    spec: TargetSpec::UpToTwoOtherControlledCreatures,
                },
                then: Box::new(EffectOp::AddCountersToTarget {
                    target_index,
                    optional: true,
                    plus1_plus1: 1,
                    lifelink: 0,
                    stun: 0,
                }),
                else_: Box::new(EffectOp::Sequence(vec![])),
            })
            .collect(),
    )
}
const BURGLAR_RAT_TRIGGERS: [TriggeredAbilityDef; 1] = [etb_trigger(burglar_rat_effect)];
const INFESTATION_SAGE_TRIGGERS: [TriggeredAbilityDef; 1] = [TriggeredAbilityDef {
    condition: TriggerCondition::LeftBattlefieldToGraveyard,
    home_zone: Zone::Graveyard,
    ..etb_trigger(infestation_sage_effect)
}];
const WARY_THESPIAN_TRIGGERS: [TriggeredAbilityDef; 2] = [
    etb_trigger(conduit_pylons_etb_effect),
    TriggeredAbilityDef {
        condition: TriggerCondition::LeftBattlefieldToGraveyard,
        home_zone: Zone::Graveyard,
        ..etb_trigger(conduit_pylons_etb_effect)
    },
];
const SPITFIRE_LAGAC_TRIGGERS: [TriggeredAbilityDef; 1] = [TriggeredAbilityDef {
    condition: TriggerCondition::ControlledLandEnters,
    ..etb_trigger(kessig_flamebreather_effect)
}];
const ELEMENTALIST_ADEPT_TRIGGERS: [TriggeredAbilityDef; 1] = [TriggeredAbilityDef {
    condition: TriggerCondition::CastNoncreatureSpell,
    ..etb_trigger(prowess_effect)
}];
const LIGHTSHELL_DUO_TRIGGERS: [TriggeredAbilityDef; 2] = [
    etb_trigger(lightshell_duo_etb_effect),
    TriggeredAbilityDef {
        condition: TriggerCondition::CastNoncreatureSpell,
        ..etb_trigger(prowess_effect)
    },
];
const CEPHALID_INKMAGE_TRIGGERS: [TriggeredAbilityDef; 1] =
    [etb_trigger(cephalid_inkmage_etb_effect)];
const BILLOWING_SHRIEKMASS_TRIGGERS: [TriggeredAbilityDef; 1] =
    [etb_trigger(billowing_shriekmass_effect)];
const APOTHECARY_STOMPER_TRIGGERS: [TriggeredAbilityDef; 1] =
    [etb_trigger(apothecary_stomper_effect)];

fn billowing_shriekmass_effect() -> EffectOp {
    EffectOp::MillCards {
        player: PlayerRef::Controller,
        count: 3,
    }
}

fn apothecary_stomper_modes() -> Vec<(TargetSpec, EffectOp)> {
    vec![
        (
            TargetSpec::ControlledCreature,
            EffectOp::AddPlusOnePlusOneCounters {
                object: ObjectRef::Target(0),
                count: 2,
            },
        ),
        (
            TargetSpec::None,
            EffectOp::GainLife {
                player: PlayerRef::Controller,
                amount: 4,
            },
        ),
    ]
}

fn apothecary_stomper_effect() -> EffectOp {
    EffectOp::Choice {
        controller: PlayerRef::Controller,
        options: apothecary_stomper_modes()
            .into_iter()
            .map(|(_, effect)| effect)
            .collect(),
    }
}
const CRYPT_FEASTER_TRIGGERS: [TriggeredAbilityDef; 1] = [TriggeredAbilityDef {
    condition: TriggerCondition::AttacksWithControllerGraveyardCardCountAtLeast(7),
    ..etb_trigger(crypt_feaster_threshold_effect)
}];
const ERUDITE_WIZARD_TRIGGERS: [TriggeredAbilityDef; 1] = [TriggeredAbilityDef {
    condition: TriggerCondition::DrawNth(2),
    ..etb_trigger(writhing_chrysalis_counter_marker_effect)
}];
const PHYREXIAN_ARENA_TRIGGERS: [TriggeredAbilityDef; 1] = [TriggeredAbilityDef {
    condition: TriggerCondition::BeginningOfUpkeep {
        controller_only: true,
    },
    ..etb_trigger(phyrexian_arena_effect)
}];
const EXTRAVAGANT_REPLICATION_TRIGGERS: [TriggeredAbilityDef; 1] = [TriggeredAbilityDef {
    condition: TriggerCondition::BeginningOfUpkeep {
        controller_only: true,
    },
    ..etb_trigger(crate::extravagant_replication_v1::root)
}];
const GLEAMING_BARRIER_TRIGGERS: [TriggeredAbilityDef; 1] = [TriggeredAbilityDef {
    condition: TriggerCondition::LeftBattlefieldToGraveyard,
    home_zone: Zone::Graveyard,
    ..etb_trigger(gleaming_barrier_effect)
}];
const BIGFIN_BOUNCER_TRIGGERS: [TriggeredAbilityDef; 1] = [etb_trigger(bigfin_bouncer_effect)];
const TRAGIC_BANSHEE_TRIGGERS: [TriggeredAbilityDef; 1] = [etb_trigger(tragic_banshee_effect)];
const BATTLESONG_BERSERKER_TRIGGERS: [TriggeredAbilityDef; 1] = [TriggeredAbilityDef {
    condition: TriggerCondition::ControllerAttacks,
    ..etb_trigger(battlesong_berserker_effect)
}];
fn vengeful_bloodwitch_effect() -> EffectOp {
    EffectOp::Sequence(vec![
        EffectOp::LoseLife {
            player: PlayerRef::Target(0),
            amount: 1,
        },
        EffectOp::GainLife {
            player: PlayerRef::Controller,
            amount: 1,
        },
    ])
}

const VENGEFUL_BLOODWITCH_TRIGGERS: [TriggeredAbilityDef; 1] = [TriggeredAbilityDef {
    condition: TriggerCondition::ThisOrControlledCreatureDies,
    ..etb_trigger(vengeful_bloodwitch_effect)
}];

const SCRAWLING_CRAWLER_TRIGGERS: [TriggeredAbilityDef; 2] = [
    TriggeredAbilityDef {
        condition: TriggerCondition::BeginningOfUpkeep {
            controller_only: true,
        },
        ..etb_trigger(scrawling_crawler_upkeep_effect)
    },
    TriggeredAbilityDef {
        condition: TriggerCondition::OpponentDraws,
        ..etb_trigger(scrawling_crawler_draw_effect)
    },
];
const GRAPPLING_KRAKEN_TRIGGERS: [TriggeredAbilityDef; 1] = [TriggeredAbilityDef {
    condition: TriggerCondition::ControlledLandEnters,
    ..etb_trigger(grappling_kraken_effect)
}];
const RUNE_SCARRED_DEMON_TRIGGERS: [TriggeredAbilityDef; 1] =
    [etb_trigger(rune_scarred_demon_effect)];
const TATYOVA_BENTHIC_DRUID_TRIGGERS: [TriggeredAbilityDef; 1] = [TriggeredAbilityDef {
    condition: TriggerCondition::ControlledLandEnters,
    ..etb_trigger(tatyova_benthic_druid_effect)
}];

/// Prowess (702.108a): "Whenever you cast a noncreature spell, this
/// creature gets +1/+1 until end of turn."
fn prowess_effect() -> EffectOp {
    EffectOp::BindTemporaryBoostToTriggerSource {
        power: 1,
        toughness: 1,
    }
}

/// Threshold is an intervening-if clause, so it is rechecked on resolution.
fn crypt_feaster_threshold_effect() -> EffectOp {
    EffectOp::Conditional {
        cond: EffectCond::ControllerGraveyardCardCountAtLeast(7),
        then: Box::new(EffectOp::BindTemporaryBoostToTriggerSource {
            power: 2,
            toughness: 0,
        }),
        else_: Box::new(EffectOp::Sequence(vec![])),
    }
}

fn phyrexian_arena_effect() -> EffectOp {
    EffectOp::Sequence(vec![
        ichor_wellspring_draw_effect(),
        EffectOp::LoseLife {
            player: PlayerRef::Controller,
            amount: 1,
        },
    ])
}

/// Rune-Scarred Demon: "When this creature enters, search your library for
/// a card, put it into your hand, then shuffle." The found card is not
/// revealed, matching Grim Tutor's search.
fn rune_scarred_demon_effect() -> EffectOp {
    EffectOp::SearchLibraryToHand {
        player: PlayerRef::Controller,
        filter: crate::effect::LibraryCardFilter::AnyCard,
    }
}

/// Tatyova, Benthic Druid: "Whenever a land you control enters, you gain 1
/// life and draw a card."
fn tatyova_benthic_druid_effect() -> EffectOp {
    EffectOp::Sequence(vec![gain_one_life_effect(), ichor_wellspring_draw_effect()])
}

fn gleaming_barrier_effect() -> EffectOp {
    EffectOp::CreateToken {
        token_def: crate::card_def::card_id_by_name("Treasure Token")
            .expect("Treasure Token in CARD_DEFS"),
        controller: PlayerRef::Controller,
    }
}

fn bigfin_bouncer_effect() -> EffectOp {
    EffectOp::MoveObject {
        object: ObjectRef::Target(0),
        to_zone: Zone::Hand,
    }
}

fn tragic_banshee_effect() -> EffectOp {
    let boost = |amount| EffectOp::PumpTargetUntilEndOfTurnDynamic {
        target: TargetRef::Target(0),
        power: DynamicValueDef::Fixed(amount),
        toughness: DynamicValueDef::Fixed(amount),
    };
    EffectOp::Conditional {
        cond: EffectCond::CreatureDiedThisTurn,
        then: Box::new(boost(-13)),
        else_: Box::new(boost(-1)),
    }
}

fn grappling_kraken_effect() -> EffectOp {
    EffectOp::Sequence(vec![
        EffectOp::TapObject {
            object: ObjectRef::Target(0),
        },
        EffectOp::AddCountersToTarget {
            target_index: 0,
            optional: false,
            plus1_plus1: 0,
            lifelink: 0,
            stun: 1,
        },
    ])
}

fn battlesong_berserker_effect() -> EffectOp {
    EffectOp::Sequence(vec![
        EffectOp::PumpTargetUntilEndOfTurnDynamic {
            target: TargetRef::Target(0),
            power: DynamicValueDef::Fixed(1),
            toughness: DynamicValueDef::Fixed(0),
        },
        EffectOp::GrantKeywordTargetUntilEndOfTurn {
            object: ObjectRef::Target(0),
            keyword: Keywords::MENACE,
        },
    ])
}

fn scrawling_crawler_upkeep_effect() -> EffectOp {
    // The trigger's controller is the active player for this upkeep.
    // Sequential drawing therefore follows active-player, nonactive-player order.
    EffectOp::Sequence(vec![
        EffectOp::DrawCards {
            player: PlayerRef::Controller,
            count: 1,
        },
        EffectOp::DrawCards {
            player: PlayerRef::Opponent,
            count: 1,
        },
    ])
}

fn scrawling_crawler_draw_effect() -> EffectOp {
    EffectOp::LoseLife {
        player: PlayerRef::Opponent,
        amount: 1,
    }
}

const DRAGON_TRAINER_TRIGGERS: [TriggeredAbilityDef; 1] = [etb_trigger(dragon_trainer_effect)];
const RESOLUTE_REINFORCEMENTS_TRIGGERS: [TriggeredAbilityDef; 1] =
    [etb_trigger(resolute_reinforcements_effect)];
const ELFSWORN_GIANT_TRIGGERS: [TriggeredAbilityDef; 1] = [TriggeredAbilityDef {
    condition: TriggerCondition::ControlledLandEnters,
    ..etb_trigger(elfsworn_giant_effect)
}];
const EAGER_TRUFFLESNOUT_TRIGGERS: [TriggeredAbilityDef; 1] = [TriggeredAbilityDef {
    condition: TriggerCondition::DealsCombatDamageToPlayer,
    ..etb_trigger(generous_ent_effect)
}];
const RITE_OF_THE_DRAGONCALLER_TRIGGERS: [TriggeredAbilityDef; 1] = [TriggeredAbilityDef {
    condition: TriggerCondition::CastInstantOrSorcery,
    ..etb_trigger(rite_of_the_dragoncaller_effect)
}];

fn prideful_parent_effect() -> EffectOp {
    EffectOp::CreateToken {
        token_def: crate::card_def::card_id_by_name("Cat Token").expect("Cat Token in CARD_DEFS"),
        controller: PlayerRef::Controller,
    }
}

fn create_controller_token_effect(name: &str) -> EffectOp {
    EffectOp::CreateToken {
        token_def: crate::card_def::card_id_by_name(name)
            .unwrap_or_else(|| panic!("{name} in CARD_DEFS")),
        controller: PlayerRef::Controller,
    }
}

fn icewind_elemental_effect() -> EffectOp {
    EffectOp::Sequence(vec![
        EffectOp::DrawCards {
            player: PlayerRef::Controller,
            count: 1,
        },
        EffectOp::DiscardCards {
            player: PlayerRef::Controller,
            count: 1,
        },
    ])
}

fn burglar_rat_effect() -> EffectOp {
    // "Each opponent discards a card"; the kernel is strictly 1v1 and the
    // discarding player chooses.
    EffectOp::DiscardCards {
        player: PlayerRef::Opponent,
        count: 1,
    }
}

fn infestation_sage_effect() -> EffectOp {
    EffectOp::CreateToken {
        token_def: crate::card_def::card_id_by_name("Insect Token")
            .expect("Insect Token in CARD_DEFS"),
        controller: PlayerRef::Controller,
    }
}

fn dragon_trainer_effect() -> EffectOp {
    create_controller_token_effect("Dragon Token")
}

fn resolute_reinforcements_effect() -> EffectOp {
    create_controller_token_effect("Soldier Token")
}

fn elfsworn_giant_effect() -> EffectOp {
    create_controller_token_effect("Elf Warrior Token")
}

fn rite_of_the_dragoncaller_effect() -> EffectOp {
    create_controller_token_effect("Dragon 5/5 Token")
}

fn opponent_loses_one_life_effect() -> EffectOp {
    EffectOp::LoseLife {
        player: PlayerRef::Opponent,
        amount: 1,
    }
}

fn sanguine_syphoner_effect() -> EffectOp {
    EffectOp::Sequence(vec![
        opponent_loses_one_life_effect(),
        gain_one_life_effect(),
    ])
}
const DAZZLING_ANGEL_TRIGGERS: [TriggeredAbilityDef; 1] = [TriggeredAbilityDef {
    condition: TriggerCondition::OtherControlledCreatureEnters { subtype: None },
    ..etb_trigger(gain_one_life_effect)
}];
const SKYKNIGHT_SQUIRE_TRIGGERS: [TriggeredAbilityDef; 1] = [TriggeredAbilityDef {
    condition: TriggerCondition::OtherControlledCreatureEnters { subtype: None },
    ..etb_trigger(writhing_chrysalis_counter_marker_effect)
}];
static GREATWURM_TRIGGERS_V1: [TriggeredAbilityDef; 1] = [TriggeredAbilityDef {
    condition: TriggerCondition::ControlledCreatureCombatDamageDuringOwnTurnV1,
    ..etb_trigger(crate::effect::greatwurm_v1::marker)
}];
fn lathril_template_v1() -> EffectOp {
    EffectOp::BindLathrilCombatTokensV1
}
static LATHRIL_TRIGGERS_V1: [TriggeredAbilityDef; 1] = [TriggeredAbilityDef {
    condition: TriggerCondition::DealsCombatDamageToPlayer,
    ..etb_trigger(lathril_template_v1)
}];

fn thousand_year_storm_template_v1() -> EffectOp {
    EffectOp::BindThousandYearStormV1
}
const THOUSAND_YEAR_STORM_TRIGGERS_V1: [TriggeredAbilityDef; 1] = [TriggeredAbilityDef {
    condition: TriggerCondition::CastInstantOrSorcery,
    ..etb_trigger(thousand_year_storm_template_v1)
}];

fn sphinxs_tutelage_template_v1() -> EffectOp {
    EffectOp::BindSphinxsTutelageMillV1
}
const SPHINXS_TUTELAGE_TRIGGERS_V1: [TriggeredAbilityDef; 1] = [TriggeredAbilityDef {
    condition: TriggerCondition::ControllerDraws,
    ..etb_trigger(sphinxs_tutelage_template_v1)
}];
const CLINQUANT_SKYMAGE_TRIGGERS: [TriggeredAbilityDef; 1] = [TriggeredAbilityDef {
    condition: TriggerCondition::ControllerDraws,
    ..etb_trigger(writhing_chrysalis_counter_marker_effect)
}];
const MISCHIEVOUS_MYSTIC_TRIGGERS: [TriggeredAbilityDef; 1] = [TriggeredAbilityDef {
    condition: TriggerCondition::DrawNth(2),
    ..etb_trigger(mischievous_mystic_effect)
}];
const HOMUNCULUS_HORDE_TRIGGERS: [TriggeredAbilityDef; 1] = [TriggeredAbilityDef {
    condition: TriggerCondition::DrawNth(2),
    ..etb_trigger(homunculus_horde_effect)
}];

const KOMA_WORLD_EATER_TRIGGERS: [TriggeredAbilityDef; 1] = [TriggeredAbilityDef {
    condition: TriggerCondition::DealsCombatDamageToPlayer,
    ..etb_trigger(koma_coils_effect)
}];

const KIORA_RISING_TIDE_TRIGGERS: [TriggeredAbilityDef; 2] = [
    etb_trigger(kiora_draw_discard_effect),
    TriggeredAbilityDef {
        condition: TriggerCondition::AttacksWithControllerGraveyardCardCountAtLeast(7),
        ..etb_trigger(kiora_threshold_effect)
    },
];

const SLUMBERING_CERBERUS_TRIGGERS: [TriggeredAbilityDef; 1] = [TriggeredAbilityDef {
    condition: TriggerCondition::BeginningAnyEndStepIfCreatureDied,
    ..etb_trigger(crate::slumbering_cerberus_v1::program_v1)
}];

const WILDWOOD_SCOURGE_TRIGGERS: [TriggeredAbilityDef; 1] = [TriggeredAbilityDef {
    condition: TriggerCondition::AnotherControlledNonHydraCreatureGetsPlusOneCounters,
    ..etb_trigger(crate::wildwood_scourge_v1::counter_program_v1)
}];

const CACKLING_PROWLER_TRIGGERS: [TriggeredAbilityDef; 1] = [TriggeredAbilityDef {
    condition: TriggerCondition::BeginningControllerEndStepIfCreatureDied,
    ..etb_trigger(prowler_morbid_effect)
}];
const WARDENS_OF_THE_CYCLE_TRIGGERS: [TriggeredAbilityDef; 1] = [TriggeredAbilityDef {
    condition: TriggerCondition::BeginningControllerEndStepIfCreatureDied,
    ..etb_trigger(wardens_of_the_cycle_effect)
}];
const NEEDLETOOTH_PACK_TRIGGERS: [TriggeredAbilityDef; 1] = [TriggeredAbilityDef {
    condition: TriggerCondition::BeginningControllerEndStepIfCreatureDied,
    ..etb_trigger(needletooth_pack_effect)
}];

fn needletooth_pack_effect() -> EffectOp {
    EffectOp::Conditional {
        cond: EffectCond::CreatureDiedThisTurn,
        then: Box::new(EffectOp::AddPlusOnePlusOneCounters {
            object: ObjectRef::Target(0),
            count: 2,
        }),
        else_: Box::new(EffectOp::Sequence(vec![])),
    }
}

fn wardens_of_the_cycle_modes() -> Vec<(TargetSpec, EffectOp)> {
    [
        EffectOp::GainLife {
            player: PlayerRef::Controller,
            amount: 2,
        },
        EffectOp::Sequence(vec![
            EffectOp::DrawCards {
                player: PlayerRef::Controller,
                count: 1,
            },
            EffectOp::LoseLife {
                player: PlayerRef::Controller,
                amount: 1,
            },
        ]),
    ]
    .into_iter()
    .map(|branch| {
        (
            TargetSpec::None,
            EffectOp::Conditional {
                cond: EffectCond::CreatureDiedThisTurn,
                then: Box::new(branch),
                else_: Box::new(EffectOp::Sequence(vec![])),
            },
        )
    })
    .collect()
}

fn wardens_of_the_cycle_effect() -> EffectOp {
    EffectOp::Choice {
        controller: PlayerRef::Controller,
        options: wardens_of_the_cycle_modes()
            .into_iter()
            .map(|(_, effect)| effect)
            .collect(),
    }
}

const SYLVAN_SCAVENGING_TRIGGERS: [TriggeredAbilityDef; 1] = [TriggeredAbilityDef {
    condition: TriggerCondition::BeginningControllerEndStep,
    ..etb_trigger(sylvan_scavenging_effect)
}];

fn sylvan_scavenging_modes() -> Vec<(TargetSpec, EffectOp)> {
    vec![
        (
            TargetSpec::ControlledCreature,
            EffectOp::AddPlusOnePlusOneCounters {
                object: ObjectRef::Target(0),
                count: 1,
            },
        ),
        (
            TargetSpec::None,
            EffectOp::Conditional {
                cond: EffectCond::ControlsCreaturePowerAtLeast(4),
                then: Box::new(EffectOp::CreateToken {
                    token_def: crate::card_def::card_id_by_name("Raccoon Token")
                        .expect("Raccoon Token in CARD_DEFS"),
                    controller: PlayerRef::Controller,
                }),
                else_: Box::new(EffectOp::Sequence(vec![])),
            },
        ),
    ]
}

fn celestial_armor_effect() -> EffectOp {
    EffectOp::Sequence(vec![
        EffectOp::AttachSourceToTarget {
            object: ObjectRef::Target(0),
        },
        EffectOp::GrantKeywordTargetUntilEndOfTurn {
            object: ObjectRef::Target(0),
            keyword: Keywords::HEXPROOF | Keywords::INDESTRUCTIBLE,
        },
    ])
}

fn embercleave_effect() -> EffectOp {
    EffectOp::AttachSourceToTarget {
        object: ObjectRef::Target(0),
    }
}

// Selected only by the genuine Embercleave catalog printing. The trigger
// retains the original Equipment incarnation through target choice/resolution.
const EMBERCLEAVE_TRIGGERS: [TriggeredAbilityDef; 1] = [TriggeredAbilityDef {
    condition: TriggerCondition::Etb,
    home_zone: Zone::Battlefield,
    intervening_if_kicked: false,
    intervening_if_controls_another_source_card: false,
    face_index: 0,
    effect: embercleave_effect,
}];

const CELESTIAL_ARMOR_TRIGGERS: [TriggeredAbilityDef; 1] = [TriggeredAbilityDef {
    condition: TriggerCondition::Etb,
    home_zone: Zone::Battlefield,
    intervening_if_kicked: false,
    intervening_if_controls_another_source_card: false,
    face_index: 0,
    effect: celestial_armor_effect,
}];

fn sylvan_scavenging_effect() -> EffectOp {
    EffectOp::Choice {
        controller: PlayerRef::Controller,
        options: sylvan_scavenging_modes()
            .into_iter()
            .map(|(_, effect)| effect)
            .collect(),
    }
}

/// Trigger programs chosen when the event happens instead of being returned
/// by `triggers_for` (Moon-Circuit Hacker skips its discard on the turn it
/// entered). Variants replace the owning trigger's default inventory program.
pub fn event_time_trigger_programs(card_def: u16, condition: TriggerCondition) -> Vec<EffectOp> {
    let Some(card) = crate::card_def::CARD_DEFS.get(card_def as usize) else {
        return Vec::new();
    };
    if card.name == "Moon-Circuit Hacker"
        && matches!(condition, TriggerCondition::DealsCombatDamageToPlayer)
    {
        [false, true]
            .into_iter()
            .map(moon_circuit_hacker_combat_effect_for_entered_this_turn)
            .collect()
    } else {
        Vec::new()
    }
}

/// Whether this trigger's program is built when the trigger is created, from
/// the dying incarnation's last-known +1/+1 counters and its controller's
/// creatures (Quirion Beastcaller), so the definition's own program is an
/// empty stand-in. The rules-vector extractor describes it through this.
pub fn distributes_last_known_plus_one_counters(
    card_def: u16,
    condition: TriggerCondition,
) -> bool {
    #[cfg(feature = "standard-magezero-fixtures")]
    {
        crate::card_def::CARD_DEFS
            .get(card_def as usize)
            .is_some_and(|card| card.name == "Quirion Beastcaller")
            && matches!(condition, TriggerCondition::LeftBattlefieldToGraveyard)
    }
    #[cfg(not(feature = "standard-magezero-fixtures"))]
    {
        let _ = (card_def, condition);
        false
    }
}

/// A definition-owned modal program waiting for its placement-time choice.
/// The root is only a pending-trigger marker. It must never reach the stack
/// or the resolution interpreter; selection replaces it with one branch.
pub fn unselected_trigger_modes(
    card_def: u16,
    effect: &EffectOp,
) -> Option<Vec<(TargetSpec, EffectOp)>> {
    let card = crate::card_def::CARD_DEFS.get(card_def as usize)?;
    #[cfg(feature = "popular-202612-fixtures")]
    if let Some(modes) = crate::popular_w05_v1::trigger_modes(card.name, effect) {
        return Some(modes);
    }
    #[cfg(feature = "popular-202612-fixtures")]
    if let Some(modes) = crate::popular_w01_v1::trigger_modes(card.name, effect) {
        return Some(modes);
    }
    #[cfg(feature = "standard-magezero-fixtures")]
    if card.name == "Ertai Resurrected" && *effect == standard_legends_v1::ertai_effect() {
        return Some(standard_legends_v1::ertai_modes());
    }
    if let Some(modes) = crate::standard_creature_choices_v1::trigger_modes(card_def, effect) {
        return Some(modes);
    }
    if crate::effect::kykar_v1::definition(card_def) && *effect == crate::effect::kykar_v1::marker()
    {
        return Some(crate::effect::kykar_v1::modes());
    }
    if card.name == "Apothecary Stomper" && *effect == apothecary_stomper_effect() {
        return Some(apothecary_stomper_modes());
    }
    #[cfg(feature = "eternal-fixtures")]
    if let Some(modes) = crate::eternal_pauper_e6b_v1::trigger_modes(card.name, effect) {
        return Some(modes);
    }
    // The Mightstone and Weakstone's entry modes (Vintage Cube wave C3c).
    #[cfg(feature = "eternal-fixtures")]
    if let Some(modes) = crate::eternal_cube_c3c_v1::trigger_modes(card.name, effect) {
        return Some(modes);
    }
    if card.name == "Wardens of the Cycle" && *effect == wardens_of_the_cycle_effect() {
        return Some(wardens_of_the_cycle_modes());
    }
    #[cfg(feature = "standard-magezero-fixtures")]
    if card.name == "Hullbreaker Horror"
        && *effect == standard_family_g_v1::hullbreaker_horror_effect()
    {
        return Some(standard_family_g_v1::hullbreaker_horror_modes());
    }
    (card.name == "Sylvan Scavenging" && *effect == sylvan_scavenging_effect())
        .then(sylvan_scavenging_modes)
}

fn prowler_morbid_effect() -> EffectOp {
    EffectOp::Conditional {
        cond: EffectCond::CreatureDiedThisTurn,
        then: Box::new(EffectOp::BindPlusOnePlusOneCounterToTriggerSource),
        else_: Box::new(EffectOp::Sequence(vec![])),
    }
}

fn kiora_draw_discard_effect() -> EffectOp {
    EffectOp::Sequence(vec![
        EffectOp::DrawCards {
            player: PlayerRef::Controller,
            count: 2,
        },
        EffectOp::DiscardCards {
            player: PlayerRef::Controller,
            count: 2,
        },
    ])
}

fn kiora_threshold_effect() -> EffectOp {
    let token_def = crate::card_def::card_id_by_name("Scion of the Deep Token")
        .expect("Scion of the Deep Token in CARD_DEFS");
    EffectOp::Conditional {
        cond: EffectCond::ControllerGraveyardCardCountAtLeast(7),
        then: Box::new(EffectOp::Choice {
            controller: PlayerRef::Controller,
            options: vec![
                EffectOp::Sequence(vec![]),
                EffectOp::CreateToken {
                    token_def,
                    controller: PlayerRef::Controller,
                },
            ],
        }),
        else_: Box::new(EffectOp::Sequence(vec![])),
    }
}

fn koma_coils_effect() -> EffectOp {
    let token_def = crate::card_def::card_id_by_name("Koma's Coil Token")
        .expect("Koma's Coil Token in CARD_DEFS");
    EffectOp::CreateTokensDynamic {
        token_def,
        controller: PlayerRef::Controller,
        count: DynamicValueDef::Fixed(4),
        tapped: false,
    }
}

fn homunculus_horde_effect() -> EffectOp {
    EffectOp::CreateTokenCopyOfSourceV1
}

fn mischievous_mystic_effect() -> EffectOp {
    let token_def =
        crate::card_def::card_id_by_name("Faerie Token").expect("Faerie Token in CARD_DEFS");
    EffectOp::CreateToken {
        token_def,
        controller: PlayerRef::Controller,
    }
}
const DWYNENS_ELITE_TRIGGERS: [TriggeredAbilityDef; 1] = [TriggeredAbilityDef {
    condition: TriggerCondition::EtbControlsOtherSubtypeCount {
        subtype: Subtype::Elf,
        minimum_count: 1,
    },
    ..etb_trigger(dwynens_elite_effect)
}];
const GOOD_FORTUNE_UNICORN_TRIGGERS: [TriggeredAbilityDef; 1] = [TriggeredAbilityDef {
    condition: TriggerCondition::OtherControlledCreatureEnters { subtype: None },
    ..etb_trigger(entering_creature_counter_effect)
}];
const GUARDED_HEIR_TRIGGERS: [TriggeredAbilityDef; 1] = [etb_trigger(guarded_heir_effect)];
const YOUTHFUL_VALKYRIE_TRIGGERS: [TriggeredAbilityDef; 1] = [TriggeredAbilityDef {
    condition: TriggerCondition::OtherControlledCreatureEnters {
        subtype: Some(Subtype::Angel),
    },
    ..etb_trigger(writhing_chrysalis_counter_marker_effect)
}];

const BEAST_KIN_RANGER_TRIGGERS: [TriggeredAbilityDef; 1] = [TriggeredAbilityDef {
    condition: TriggerCondition::OtherControlledCreatureEnters { subtype: None },
    ..etb_trigger(beast_kin_ranger_effect)
}];
const MOSSBORN_HYDRA_TRIGGERS: [TriggeredAbilityDef; 1] = [TriggeredAbilityDef {
    condition: TriggerCondition::ControlledLandEnters,
    ..etb_trigger(double_counter_marker_effect)
}];

const EXEMPLAR_OF_LIGHT_TRIGGERS: [TriggeredAbilityDef; 2] = [
    TriggeredAbilityDef {
        condition: TriggerCondition::ControllerGainsLife,
        ..etb_trigger(writhing_chrysalis_counter_marker_effect)
    },
    TriggeredAbilityDef {
        condition: TriggerCondition::ControllerAddedPlusOneCountersToSelf {
            max_per_turn: Some(1),
        },
        ..etb_trigger(ichor_wellspring_draw_effect)
    },
];

const SUN_BLESSED_HEALER_TRIGGERS: [TriggeredAbilityDef; 1] = [TriggeredAbilityDef {
    intervening_if_kicked: true,
    ..etb_trigger(sun_blessed_healer_effect)
}];

const VANGUARD_SERAPH_TRIGGERS: [TriggeredAbilityDef; 1] = [TriggeredAbilityDef {
    condition: TriggerCondition::ControllerFirstLifeGain {
        own_turn_only: false,
    },
    ..etb_trigger(vanguard_seraph_effect)
}];

const CAT_COLLECTOR_TRIGGERS: [TriggeredAbilityDef; 2] = [
    etb_trigger(generous_ent_effect),
    TriggeredAbilityDef {
        condition: TriggerCondition::ControllerFirstLifeGain {
            own_turn_only: true,
        },
        ..etb_trigger(prideful_parent_effect)
    },
];

fn vanguard_seraph_effect() -> EffectOp {
    EffectOp::Surveil {
        player: PlayerRef::Controller,
        count: 1,
    }
}

fn sun_blessed_healer_effect() -> EffectOp {
    EffectOp::Conditional {
        cond: EffectCond::WasKicked,
        then: Box::new(EffectOp::ReturnTargetPermanentToBattlefield { target_index: 0 }),
        else_: Box::new(EffectOp::Sequence(vec![])),
    }
}

const ELVISH_REGROWER_TRIGGERS: [TriggeredAbilityDef; 1] = [etb_trigger(elvish_regrower_effect)];
const VAMPIRE_SOULCALLER_TRIGGERS: [TriggeredAbilityDef; 1] = [etb_trigger(elvish_regrower_effect)];
const AFFECTIONATE_INDRIK_TRIGGERS: [TriggeredAbilityDef; 1] =
    [etb_trigger(affectionate_indrik_effect)];
fn affectionate_indrik_effect() -> EffectOp {
    EffectOp::Choice {
        controller: PlayerRef::Controller,
        options: vec![
            EffectOp::Sequence(vec![]),
            EffectOp::FightObjects {
                first: ObjectRef::ThisSource,
                second: ObjectRef::Target(0),
                target_spec: TargetSpec::OpponentControlledCreature,
            },
        ],
    }
}
fn elvish_regrower_effect() -> EffectOp {
    EffectOp::MoveAllTargets {
        to_zone: Zone::Hand,
    }
}
const AMBUSH_WOLF_TRIGGERS: [TriggeredAbilityDef; 1] = [etb_trigger(ambush_wolf_effect)];
fn ambush_wolf_effect() -> EffectOp {
    EffectOp::MoveAllTargets {
        to_zone: Zone::Exile,
    }
}

fn double_counter_marker_effect() -> EffectOp {
    EffectOp::BindDoublePlusOneCountersToTriggerSource
}

const DWYNEN_TRIGGERS: [TriggeredAbilityDef; 1] = [TriggeredAbilityDef {
    condition: TriggerCondition::Attacks,
    ..etb_trigger(dwynen_attack_effect)
}];

fn beast_kin_ranger_effect() -> EffectOp {
    EffectOp::BindTemporaryBoostToTriggerSource {
        power: 1,
        toughness: 0,
    }
}

fn dwynen_attack_effect() -> EffectOp {
    EffectOp::GainLifeByAttackingSubtypeCount {
        player: PlayerRef::Controller,
        subtype: Subtype::Elf,
    }
}

fn gain_one_life_effect() -> EffectOp {
    EffectOp::GainLife {
        player: PlayerRef::Controller,
        amount: 1,
    }
}

fn entering_creature_counter_effect() -> EffectOp {
    EffectOp::BindPlusOnePlusOneCounterToTriggerEventObject
}

fn dwynens_elite_effect() -> EffectOp {
    EffectOp::Conditional {
        cond: EffectCond::ControlsOtherIncarnationSubtypeCount {
            subtype: Subtype::Elf,
            minimum_count: 1,
        },
        then: Box::new(EffectOp::CreateToken {
            token_def: crate::card_def::card_id_by_name("Elf Warrior Token")
                .expect("FDN Elf Warrior token"),
            controller: PlayerRef::Controller,
        }),
        else_: Box::new(EffectOp::Sequence(Vec::new())),
    }
}

fn guarded_heir_effect() -> EffectOp {
    let token_def = crate::card_def::card_id_by_name("Knight Token").expect("FDN Knight token");
    EffectOp::Sequence(vec![
        EffectOp::CreateToken {
            token_def,
            controller: PlayerRef::Controller,
        },
        EffectOp::CreateToken {
            token_def,
            controller: PlayerRef::Controller,
        },
    ])
}

fn guttersnipe_effect() -> EffectOp {
    // Guttersnipe deals 2 damage to each opponent.
    EffectOp::DealDamage {
        target: TargetRef::Opponent,
        amount: 2,
    }
}

fn murmuring_mystic_effect() -> EffectOp {
    // Create a 1/1 blue Bird Illusion creature token with flying. Token
    // characteristics live in the generated CardDef; the trigger uses the
    // same generic CreateToken leaf as Voldaren Epicure and Rally cards.
    let bird_illusion = crate::card_def::card_id_by_name("Bird Illusion Token")
        .expect("Bird Illusion Token in CARD_DEFS");
    EffectOp::CreateToken {
        token_def: bird_illusion,
        controller: PlayerRef::Controller,
    }
}

fn voldaren_epicure_effect() -> EffectOp {
    // It deals 1 damage to each opponent. Create a Blood token.
    let blood_token =
        crate::card_def::card_id_by_name("Blood Token").expect("Blood Token in CARD_DEFS");
    EffectOp::Sequence(vec![
        EffectOp::DealDamage {
            target: TargetRef::Opponent,
            amount: 1,
        },
        EffectOp::CreateToken {
            token_def: blood_token,
            controller: PlayerRef::Controller,
        },
    ])
}

fn generous_ent_effect() -> EffectOp {
    let food = crate::card_def::card_id_by_name("Food Token").expect("Food Token in CARD_DEFS");
    EffectOp::CreateToken {
        token_def: food,
        controller: PlayerRef::Controller,
    }
}

fn gingerbread_cabin_effect() -> EffectOp {
    let food = crate::card_def::card_id_by_name("Food Token").expect("Food Token in CARD_DEFS");
    EffectOp::Conditional {
        cond: EffectCond::ControlsOtherSubtypeCount {
            subtype: Subtype::Forest,
            minimum_count: 3,
        },
        then: Box::new(EffectOp::CreateToken {
            token_def: food,
            controller: PlayerRef::Controller,
        }),
        else_: Box::new(EffectOp::Sequence(Vec::new())),
    }
}

fn writhing_chrysalis_cast_effect() -> EffectOp {
    let spawn = crate::card_def::card_id_by_name("Eldrazi Spawn Token")
        .expect("Eldrazi Spawn Token in CARD_DEFS");
    EffectOp::Sequence(vec![
        EffectOp::CreateToken {
            token_def: spawn,
            controller: PlayerRef::Controller,
        },
        EffectOp::CreateToken {
            token_def: spawn,
            controller: PlayerRef::Controller,
        },
    ])
}

fn writhing_chrysalis_counter_marker_effect() -> EffectOp {
    EffectOp::BindPlusOnePlusOneCounterToTriggerSource
}

const BRINEBORN_CUTTHROAT_TRIGGERS: [TriggeredAbilityDef; 1] = [TriggeredAbilityDef {
    condition: TriggerCondition::CastSpellDuringOpponentsTurn,
    ..etb_trigger(writhing_chrysalis_counter_marker_effect)
}];

fn nessian_hornbeetle_effect() -> EffectOp {
    EffectOp::Conditional {
        cond: EffectCond::ControlsOtherIncarnationCreaturePowerAtLeast(4),
        then: Box::new(EffectOp::BindPlusOnePlusOneCounterToTriggerSource),
        else_: Box::new(EffectOp::Sequence(vec![])),
    }
}

const NESSIAN_HORNBEETLE_TRIGGERS: [TriggeredAbilityDef; 1] = [TriggeredAbilityDef {
    condition: TriggerCondition::BeginningControllerCombatWithOtherCreaturePowerAtLeast(4),
    ..etb_trigger(nessian_hornbeetle_effect)
}];

fn micromancer_effect() -> EffectOp {
    EffectOp::Choice {
        controller: PlayerRef::Controller,
        options: vec![
            EffectOp::SearchLibraryToHand {
                player: PlayerRef::Controller,
                filter: crate::effect::LibraryCardFilter::InstantOrSorceryManaValue(1),
            },
            EffectOp::Sequence(vec![]),
        ],
    }
}

const MICROMANCER_TRIGGERS: [TriggeredAbilityDef; 1] = [etb_trigger(micromancer_effect)];

pub(crate) fn gorehorn_raider_effect() -> EffectOp {
    EffectOp::Conditional {
        cond: EffectCond::ControllerAttackedThisTurn,
        then: Box::new(EffectOp::DealDamage {
            target: crate::effect::TargetRef::Target(0),
            amount: 2,
        }),
        else_: Box::new(EffectOp::Sequence(vec![])),
    }
}
const GOREHORN_RAIDER_TRIGGERS: [TriggeredAbilityDef; 1] = [TriggeredAbilityDef {
    condition: TriggerCondition::EtbAfterControllerAttackedThisTurn,
    ..etb_trigger(gorehorn_raider_effect)
}];
pub(crate) fn strongbox_raider_effect() -> EffectOp {
    EffectOp::Conditional {
        cond: EffectCond::ControllerAttackedThisTurn,
        then: Box::new(EffectOp::ExileTopChooseOneUntilNextTurn { count: 2 }),
        else_: Box::new(EffectOp::Sequence(vec![])),
    }
}
const STRONGBOX_RAIDER_TRIGGERS: [TriggeredAbilityDef; 1] = [TriggeredAbilityDef {
    condition: TriggerCondition::EtbAfterControllerAttackedThisTurn,
    ..etb_trigger(strongbox_raider_effect)
}];

pub(crate) fn gutless_plunderer_effect() -> EffectOp {
    EffectOp::Conditional {
        cond: EffectCond::ControllerAttackedThisTurn,
        then: Box::new(EffectOp::LookTopMayKeepOneRestGraveyard { count: 3 }),
        else_: Box::new(EffectOp::Sequence(vec![])),
    }
}
const GUTLESS_PLUNDERER_TRIGGERS: [TriggeredAbilityDef; 1] = [TriggeredAbilityDef {
    condition: TriggerCondition::EtbAfterControllerAttackedThisTurn,
    ..etb_trigger(gutless_plunderer_effect)
}];
fn fishing_pole_untap() -> EffectOp {
    EffectOp::BindFishingPoleUntapV39
}
const FISHING_POLE_TRIGGERS: [TriggeredAbilityDef; 1] = [TriggeredAbilityDef {
    condition: TriggerCondition::FishingPoleEquippedCreatureUntappedV39,
    ..etb_trigger(fishing_pole_untap)
}];

#[cfg(all(
    feature = "limited-fdn-fixtures",
    not(feature = "standard-magezero-fixtures")
))]
fn arahbo_cat_entry() -> EffectOp {
    EffectOp::BindArahboCatEntryV1
}
#[cfg(all(
    feature = "limited-fdn-fixtures",
    not(feature = "standard-magezero-fixtures")
))]
const ARAHBO_TRIGGERS: [TriggeredAbilityDef; 1] = [TriggeredAbilityDef {
    condition: TriggerCondition::ArahboThisOrOtherNontokenCatEntryV1,
    ..etb_trigger(arahbo_cat_entry)
}];

fn garruk_etb_draw() -> EffectOp {
    EffectOp::BindGarrukEtbDrawV1
}
fn garruk_power_entry_draw() -> EffectOp {
    EffectOp::BindGarrukPowerEntryDrawV1
}
const GARRUKS_UPRISING_TRIGGERS: [TriggeredAbilityDef; 2] = [
    TriggeredAbilityDef {
        condition: TriggerCondition::GarrukOwnEtbFerociousV1,
        ..etb_trigger(garruk_etb_draw)
    },
    TriggeredAbilityDef {
        condition: TriggerCondition::GarrukControlledCreaturePowerEntryV1,
        ..etb_trigger(garruk_power_entry_draw)
    },
];

fn skyship_buccaneer_effect() -> EffectOp {
    EffectOp::Conditional {
        cond: EffectCond::ControllerAttackedThisTurn,
        then: Box::new(EffectOp::DrawCards {
            player: PlayerRef::Controller,
            count: 1,
        }),
        else_: Box::new(EffectOp::Sequence(vec![])),
    }
}

fn stromkirk_bloodthief_effect() -> EffectOp {
    crate::stromkirk_bloodthief_v1::root()
}
const STROMKIRK_BLOODTHIEF_TRIGGERS: [TriggeredAbilityDef; 1] = [TriggeredAbilityDef {
    condition: TriggerCondition::BeginningControllerEndStepIfOpponentLostLife,
    ..etb_trigger(stromkirk_bloodthief_effect)
}];

const SKYSHIP_BUCCANEER_TRIGGERS: [TriggeredAbilityDef; 1] = [TriggeredAbilityDef {
    condition: TriggerCondition::EtbAfterControllerAttackedThisTurn,
    ..etb_trigger(skyship_buccaneer_effect)
}];

pub(crate) fn searslicer_goblin_effect() -> EffectOp {
    EffectOp::Conditional {
        cond: EffectCond::ControllerAttackedThisTurn,
        then: Box::new(EffectOp::CreateToken {
            token_def: crate::card_def::card_id_by_name("Goblin Token")
                .expect("Goblin Token in CARD_DEFS"),
            controller: PlayerRef::Controller,
        }),
        else_: Box::new(EffectOp::Sequence(vec![])),
    }
}

fn authority_entry_effect() -> EffectOp {
    EffectOp::BindAuthorityEntryGainLifeV1
}
static AUTHORITY_OF_THE_CONSULS_TRIGGERS: [TriggeredAbilityDef; 1] = [TriggeredAbilityDef {
    condition: TriggerCondition::OpponentCreatureEntersV1,
    home_zone: Zone::Battlefield,
    intervening_if_kicked: false,
    intervening_if_controls_another_source_card: false,
    face_index: 0,
    effect: authority_entry_effect,
}];

const MIDNIGHT_SNACK_TRIGGERS: [TriggeredAbilityDef; 1] = [TriggeredAbilityDef {
    condition: TriggerCondition::BeginningControllerEndStepAfterControllerAttackedThisTurn,
    ..etb_trigger(crate::midnight_snack_v1::raid)
}];

const SEARSLICER_GOBLIN_TRIGGERS: [TriggeredAbilityDef; 1] = [TriggeredAbilityDef {
    condition: TriggerCondition::BeginningControllerEndStepAfterControllerAttackedThisTurn,
    ..etb_trigger(searslicer_goblin_effect)
}];

fn ruby_daring_tracker_effect() -> EffectOp {
    EffectOp::BindTemporaryBoostToTriggerSource {
        power: 2,
        toughness: 2,
    }
}

fn courageous_goblin_effect() -> EffectOp {
    EffectOp::Sequence(vec![
        EffectOp::BindTemporaryBoostToTriggerSource {
            power: 1,
            toughness: 0,
        },
        // The captured trigger contract supplies the same exact battlefield
        // incarnation as the boost binding. Control changes do not cancel it.
        EffectOp::Conditional {
            cond: EffectCond::SourceStillInTriggerZone,
            then: Box::new(EffectOp::GrantKeywordTargetUntilEndOfTurn {
                object: ObjectRef::ThisSource,
                keyword: Keywords::MENACE,
            }),
            else_: Box::new(EffectOp::Sequence(vec![])),
        },
    ])
}

const ASHROOT_ANIMIST_TRIGGERS: [TriggeredAbilityDef; 1] = [TriggeredAbilityDef {
    condition: TriggerCondition::Attacks,
    ..etb_trigger(|| EffectOp::BindAshrootAttackBoostV1)
}];

const RUBY_DARING_TRACKER_TRIGGERS: [TriggeredAbilityDef; 1] = [TriggeredAbilityDef {
    condition: TriggerCondition::AttacksWhileControllerHasPowerFourCreature,
    ..etb_trigger(ruby_daring_tracker_effect)
}];
const COURAGEOUS_GOBLIN_TRIGGERS: [TriggeredAbilityDef; 1] = [TriggeredAbilityDef {
    condition: TriggerCondition::AttacksWhileControllerHasPowerFourCreature,
    ..etb_trigger(courageous_goblin_effect)
}];

pub(crate) fn frenzied_goblin_effect() -> EffectOp {
    EffectOp::MayPayManaThen {
        player: PlayerRef::Controller,
        colored: vec![crate::mana::ManaColor::R],
        generic: 0,
        then: Box::new(EffectOp::PreventTargetBlockingUntilEndOfTurn { target_index: 0 }),
    }
}

const FRENZIED_GOBLIN_TRIGGERS: [TriggeredAbilityDef; 1] = [TriggeredAbilityDef {
    condition: TriggerCondition::Attacks,
    ..etb_trigger(frenzied_goblin_effect)
}];

fn vampire_gourmand_effect() -> EffectOp {
    crate::vampire_gourmand_v1::program()
}
const VAMPIRE_GOURMAND_TRIGGERS: [TriggeredAbilityDef; 1] = [TriggeredAbilityDef {
    condition: TriggerCondition::Attacks,
    ..etb_trigger(vampire_gourmand_effect)
}];

fn blood_fountain_effect() -> EffectOp {
    let blood = crate::card_def::card_id_by_name("Blood Token").expect("Blood Token in CARD_DEFS");
    EffectOp::CreateToken {
        token_def: blood,
        controller: PlayerRef::Controller,
    }
}

fn gain_three_life_effect() -> EffectOp {
    EffectOp::GainLife {
        player: PlayerRef::Controller,
        amount: 3,
    }
}

fn kessig_flamebreather_effect() -> EffectOp {
    // Whenever you cast a noncreature spell, it deals 1 damage to each
    // opponent.
    EffectOp::DealDamage {
        target: TargetRef::Opponent,
        amount: 1,
    }
}

fn gixian_infiltrator_effect() -> EffectOp {
    // Whenever you sacrifice another permanent, put a +1/+1 counter on
    // Gixian Infiltrator -- the same `BindPlusOnePlusOneCounterToTriggerSource`
    // shape Writhing Chrysalis's own sacrifice trigger uses.
    EffectOp::BindPlusOnePlusOneCounterToTriggerSource
}

fn webweaver_changeling_effect() -> EffectOp {
    // "When Webweaver Changeling enters the battlefield, if there are
    // three or more creature cards in your graveyard, you gain 5 life" --
    // the resolution-time half of the intervening-if is rechecked here,
    // same shape Gingerbread Cabin's own EtbControlsOtherSubtypeCount
    // pair uses.
    EffectOp::Conditional {
        cond: EffectCond::ControllerGraveyardCreatureCardsAtLeast(3),
        then: Box::new(EffectOp::GainLife {
            player: PlayerRef::Controller,
            amount: 5,
        }),
        else_: Box::new(EffectOp::Sequence(Vec::new())),
    }
}

fn glint_hawk_effect() -> EffectOp {
    // "When Glint Hawk enters the battlefield, sacrifice it unless you
    // return an artifact you control to its owner's hand."
    EffectOp::MayPayCostThen {
        discard: 0,
        sacrifice_lands: 0,
        return_permanent: Some(crate::card_def::PermanentFilterDef::Artifact),
        then: Box::new(EffectOp::Sequence(Vec::new())),
        otherwise: Some(Box::new(EffectOp::Sacrifice {
            object: ObjectRef::ThisSource,
        })),
    }
}

fn gatecreeper_vine_effect() -> EffectOp {
    EffectOp::SearchLibraryToHand {
        player: PlayerRef::Controller,
        filter: crate::effect::LibraryCardFilter::BasicLandOrGate,
    }
}

fn consuming_aberration_mill_v1() -> EffectOp {
    EffectOp::RevealUntilCardTypeAndMill {
        player: PlayerRef::Opponent,
        card_type: CardType::Land,
    }
}
const CONSUMING_ABERRATION_TRIGGERS_V1: [TriggeredAbilityDef; 1] = [TriggeredAbilityDef {
    condition: TriggerCondition::CastSpell,
    ..etb_trigger(consuming_aberration_mill_v1)
}];

fn balustrade_spy_effect() -> EffectOp {
    EffectOp::RevealUntilCardTypeAndMill {
        player: PlayerRef::Target(0),
        card_type: CardType::Land,
    }
}

fn lotleth_giant_effect() -> EffectOp {
    EffectOp::DealDamageDynamic {
        target: TargetRef::Target(0),
        amount: DynamicValueDef::ControllerGraveyardCardsWithType(CardType::Creature),
    }
}

fn mesmeric_fiend_exile_effect() -> EffectOp {
    EffectOp::RevealHandChooseNonlandToLinkedExile {
        player: PlayerRef::Target(0),
    }
}

fn mesmeric_fiend_return_effect() -> EffectOp {
    EffectOp::ReturnLinkedExiledCardToOwnersHand
}

fn sneaky_snacker_effect() -> EffectOp {
    EffectOp::ReturnAbilitySourceFromGraveyard { tapped: true }
}

const GUTTERSNIPE_TRIGGERS: [TriggeredAbilityDef; 1] = [TriggeredAbilityDef {
    condition: TriggerCondition::CastInstantOrSorcery,
    home_zone: Zone::Battlefield,
    intervening_if_kicked: false,
    intervening_if_controls_another_source_card: false,
    face_index: 0,
    effect: guttersnipe_effect,
}];
const MURMURING_MYSTIC_TRIGGERS: [TriggeredAbilityDef; 1] = [TriggeredAbilityDef {
    condition: TriggerCondition::CastInstantOrSorcery,
    home_zone: Zone::Battlefield,
    intervening_if_kicked: false,
    intervening_if_controls_another_source_card: false,
    face_index: 0,
    effect: murmuring_mystic_effect,
}];
const VOLDAREN_EPICURE_TRIGGERS: [TriggeredAbilityDef; 1] = [TriggeredAbilityDef {
    condition: TriggerCondition::Etb,
    home_zone: Zone::Battlefield,
    intervening_if_kicked: false,
    intervening_if_controls_another_source_card: false,
    face_index: 0,
    effect: voldaren_epicure_effect,
}];
const GENEROUS_ENT_TRIGGERS: [TriggeredAbilityDef; 1] = [TriggeredAbilityDef {
    condition: TriggerCondition::Etb,
    home_zone: Zone::Battlefield,
    intervening_if_kicked: false,
    intervening_if_controls_another_source_card: false,
    face_index: 0,
    effect: generous_ent_effect,
}];
const GINGERBREAD_CABIN_TRIGGERS: [TriggeredAbilityDef; 1] = [TriggeredAbilityDef {
    condition: TriggerCondition::EtbControlsOtherSubtypeCount {
        subtype: Subtype::Forest,
        minimum_count: 3,
    },
    home_zone: Zone::Battlefield,
    intervening_if_kicked: false,
    intervening_if_controls_another_source_card: false,
    face_index: 0,
    effect: gingerbread_cabin_effect,
}];
const WRITHING_CHRYSALIS_TRIGGERS: [TriggeredAbilityDef; 2] = [
    TriggeredAbilityDef {
        condition: TriggerCondition::CastSelf,
        home_zone: Zone::Stack,
        intervening_if_kicked: false,
        intervening_if_controls_another_source_card: false,
        face_index: 0,
        effect: writhing_chrysalis_cast_effect,
    },
    TriggeredAbilityDef {
        condition: TriggerCondition::SacrificeAnotherWithSubtype(Subtype::Eldrazi),
        home_zone: Zone::Battlefield,
        intervening_if_kicked: false,
        intervening_if_controls_another_source_card: false,
        face_index: 0,
        effect: writhing_chrysalis_counter_marker_effect,
    },
];
const BLOOD_FOUNTAIN_TRIGGERS: [TriggeredAbilityDef; 1] = [TriggeredAbilityDef {
    condition: TriggerCondition::Etb,
    home_zone: Zone::Battlefield,
    intervening_if_kicked: false,
    intervening_if_controls_another_source_card: false,
    face_index: 0,
    effect: blood_fountain_effect,
}];
const SAGU_WILDLING_TRIGGERS: [TriggeredAbilityDef; 1] = [TriggeredAbilityDef {
    condition: TriggerCondition::Etb,
    home_zone: Zone::Battlefield,
    intervening_if_kicked: false,
    intervening_if_controls_another_source_card: false,
    face_index: 0,
    effect: gain_three_life_effect,
}];
/// Prowess: whenever you cast a noncreature spell, this creature gets +1/+1
/// until end of turn.
const PROWESS_TRIGGER: TriggeredAbilityDef = TriggeredAbilityDef {
    condition: TriggerCondition::CastNoncreatureSpell,
    ..etb_trigger(prowess_effect)
};

/// Haste, prowess, and Valiant: exile the top card of your library; until
/// end of turn, you may play it.
const EMBERHEART_CHALLENGER_TRIGGERS: [TriggeredAbilityDef; 2] = [
    PROWESS_TRIGGER,
    TriggeredAbilityDef {
        condition: TriggerCondition::BecomesTargetOfControllerSpellOrAbilityFirstTimeEachTurn,
        ..etb_trigger(experimental_synthesizer_impulse_effect)
    },
];

/// Warp's "at the beginning of the next end step, exile this creature".
const WARP_EXILE_TRIGGER: TriggeredAbilityDef = TriggeredAbilityDef {
    condition: TriggerCondition::BeginningEndStepAfterWarp,
    ..etb_trigger(warp_exile_effect)
};

/// The current beginning-of-end-step marker must be the first after this
/// unearthed incarnation entered. Phasing does not insert a zone move.
fn first_unearth_end_step(state: &GameState, object: ObjectId) -> bool {
    let mut saw_end_step = false;
    for event in state.engine.event_history.iter().rev() {
        match event {
            CommittedEvent::BeginningEndStep { .. } if saw_end_step => return false,
            CommittedEvent::BeginningEndStep { .. } => saw_end_step = true,
            CommittedEvent::ZoneChange {
                object: moved, to, ..
            } if *moved == object => {
                return saw_end_step && *to == Zone::Battlefield;
            }
            _ => {}
        }
    }
    false
}

fn warp_exile_effect() -> EffectOp {
    EffectOp::BindWarpExileToTriggerSource
}

/// When it enters or transforms into Brutal Cathar, exile target creature an
/// opponent controls until it leaves the battlefield (Journey to Nowhere's
/// linked exile). Daybound; Moonrage Brute is its nightbound back face.
const BRUTAL_CATHAR_TRIGGERS: [TriggeredAbilityDef; 2] = [
    etb_trigger(journey_to_nowhere_etb_effect),
    TriggeredAbilityDef {
        condition: TriggerCondition::TransformsIntoFrontFace,
        ..etb_trigger(journey_to_nowhere_etb_effect)
    },
];

fn knight_errant_of_eos_effect() -> EffectOp {
    EffectOp::BindConvokedCreatureCountToLookTop {
        count: 6,
        max_taken: 2,
    }
}

/// Convoke. When it enters, look at the top six cards, reveal up to two
/// creature cards with mana value X or less (X = creatures that convoked
/// it), put them into hand, then shuffle.
const KNIGHT_ERRANT_OF_EOS_TRIGGERS: [TriggeredAbilityDef; 1] =
    [etb_trigger(knight_errant_of_eos_effect)];

const DRAKE_HATCHER_TRIGGERS: [TriggeredAbilityDef; 2] = [
    PROWESS_TRIGGER,
    TriggeredAbilityDef {
        condition: TriggerCondition::DealsCombatDamageToPlayer,
        ..etb_trigger(crate::drake_hatcher_v1::combat_binder)
    },
];

const MONASTERY_SWIFTSPEAR_TRIGGERS: [TriggeredAbilityDef; 1] = [PROWESS_TRIGGER];

fn valiant_counter_effect() -> EffectOp {
    EffectOp::BindPlusOnePlusOneCounterToTriggerSource
}

fn heartfire_hero_dies_effect() -> EffectOp {
    EffectOp::BindDamageOpponentEqualToSourceLastPower
}

/// Valiant: a +1/+1 counter on it. When it dies, it deals damage equal to
/// its power to each opponent.
const HEARTFIRE_HERO_TRIGGERS: [TriggeredAbilityDef; 2] = [
    TriggeredAbilityDef {
        condition: TriggerCondition::BecomesTargetOfControllerSpellOrAbilityFirstTimeEachTurn,
        ..etb_trigger(valiant_counter_effect)
    },
    TriggeredAbilityDef {
        condition: TriggerCondition::LeftBattlefieldToGraveyard,
        home_zone: Zone::Graveyard,
        ..etb_trigger(heartfire_hero_dies_effect)
    },
];

fn slickshot_show_off_effect() -> EffectOp {
    EffectOp::BindTemporaryBoostToTriggerSource {
        power: 2,
        toughness: 0,
    }
}

/// Flying, haste. Whenever you cast a noncreature spell, +2/+0 until end of
/// turn. Plot {1}{R}.
const SLICKSHOT_SHOW_OFF_TRIGGERS: [TriggeredAbilityDef; 1] = [TriggeredAbilityDef {
    condition: TriggerCondition::CastNoncreatureSpell,
    ..etb_trigger(slickshot_show_off_effect)
}];

fn battle_cry_effect() -> EffectOp {
    EffectOp::PumpOtherAttackingCreaturesUntilEndOfTurn {
        power: 1,
        toughness: 0,
    }
}

fn bat_token_effect() -> EffectOp {
    EffectOp::CreateToken {
        token_def: crate::card_def::card_id_by_name("Bat Token").expect("Bat Token in CARD_DEFS"),
        controller: PlayerRef::Controller,
    }
}

/// Battle cry. When it enters or dies, create a 1/1 black Bat creature
/// token with flying.
const SANGUINE_EVANGELIST_TRIGGERS: [TriggeredAbilityDef; 3] = [
    TriggeredAbilityDef {
        condition: TriggerCondition::Attacks,
        ..etb_trigger(battle_cry_effect)
    },
    etb_trigger(bat_token_effect),
    TriggeredAbilityDef {
        condition: TriggerCondition::LeftBattlefieldToGraveyard,
        home_zone: Zone::Graveyard,
        ..etb_trigger(bat_token_effect)
    },
];

fn darkstar_augur_offspring_effect() -> EffectOp {
    let token_def = crate::card_def::card_id_by_name("Darkstar Augur Offspring Token")
        .expect("Darkstar Augur Offspring Token in CARD_DEFS");
    EffectOp::Conditional {
        cond: EffectCond::WasKicked,
        then: Box::new(EffectOp::CreateToken {
            token_def,
            controller: PlayerRef::Controller,
        }),
        else_: Box::new(EffectOp::Sequence(vec![])),
    }
}

fn darkstar_augur_upkeep_effect() -> EffectOp {
    EffectOp::RevealTopCardToHandLoseLifeEqualToManaValue
}

/// Offspring {B}, flying. At the beginning of your upkeep, reveal the top
/// card of your library and put it into your hand; you lose life equal to
/// its mana value.
const DARKSTAR_AUGUR_TRIGGERS: [TriggeredAbilityDef; 2] = [
    TriggeredAbilityDef {
        intervening_if_kicked: true,
        ..etb_trigger(darkstar_augur_offspring_effect)
    },
    TriggeredAbilityDef {
        condition: TriggerCondition::BeginningOfUpkeep {
            controller_only: true,
        },
        ..etb_trigger(darkstar_augur_upkeep_effect)
    },
];

#[cfg(feature = "standard-magezero-fixtures")]
fn controller_descended_this_turn(state: &GameState, controller: PlayerId) -> bool {
    crate::standard_keywords_v1::descended_this_turn(state, controller)
}

#[cfg(not(feature = "standard-magezero-fixtures"))]
fn controller_descended_this_turn(_state: &GameState, _controller: PlayerId) -> bool {
    false
}

#[cfg(feature = "standard-magezero-fixtures")]
fn source_was_creature_before_leaving(state: &GameState, source: ObjectId) -> bool {
    let current = state.objects.get(source).zone_change_count;
    current > 0
        && crate::standard_keywords_v1::was_creature_before_leaving(state, source, current - 1)
}

#[cfg(not(feature = "standard-magezero-fixtures"))]
fn source_was_creature_before_leaving(_state: &GameState, _source: ObjectId) -> bool {
    false
}

fn scry_one_effect() -> EffectOp {
    EffectOp::Scry {
        player: PlayerRef::Controller,
        count: 1,
    }
}

/// Flying, lifelink. At the beginning of your end step, if you descended
/// this turn, scry 1.
const RUIN_LURKER_BAT_TRIGGERS: [TriggeredAbilityDef; 1] = [TriggeredAbilityDef {
    condition: TriggerCondition::BeginningControllerEndStepIfDescended,
    ..etb_trigger(scry_one_effect)
}];

fn pawpatch_recruit_offspring_effect() -> EffectOp {
    let token_def = crate::card_def::card_id_by_name("Pawpatch Recruit Offspring Token")
        .expect("Pawpatch Recruit Offspring Token in CARD_DEFS");
    EffectOp::Conditional {
        cond: EffectCond::WasKicked,
        then: Box::new(EffectOp::CreateToken {
            token_def,
            controller: PlayerRef::Controller,
        }),
        else_: Box::new(EffectOp::Sequence(vec![])),
    }
}

fn pawpatch_recruit_targeted_effect() -> EffectOp {
    EffectOp::BindPlusOneCounterOnAnotherTargetToTriggerTarget
}

/// Offspring {2}, trample. Whenever a creature you control becomes the
/// target of a spell or ability an opponent controls, put a +1/+1 counter
/// on target creature you control other than that creature.
const PAWPATCH_RECRUIT_TRIGGERS: [TriggeredAbilityDef; 2] = [
    TriggeredAbilityDef {
        intervening_if_kicked: true,
        ..etb_trigger(pawpatch_recruit_offspring_effect)
    },
    TriggeredAbilityDef {
        condition: TriggerCondition::ControlledCreatureBecomesTargetOfOpponent,
        ..etb_trigger(pawpatch_recruit_targeted_effect)
    },
];

fn manifold_mouse_offspring_effect() -> EffectOp {
    let token_def = crate::card_def::card_id_by_name("Manifold Mouse Offspring Token")
        .expect("Manifold Mouse Offspring Token in CARD_DEFS");
    EffectOp::Conditional {
        cond: EffectCond::WasKicked,
        then: Box::new(EffectOp::CreateToken {
            token_def,
            controller: PlayerRef::Controller,
        }),
        else_: Box::new(EffectOp::Sequence(vec![])),
    }
}

fn manifold_mouse_combat_effect() -> EffectOp {
    EffectOp::Choice {
        controller: PlayerRef::Controller,
        options: vec![
            EffectOp::GrantKeywordTargetUntilEndOfTurn {
                object: ObjectRef::Target(0),
                keyword: Keywords::DOUBLE_STRIKE,
            },
            EffectOp::GrantKeywordTargetUntilEndOfTurn {
                object: ObjectRef::Target(0),
                keyword: Keywords::TRAMPLE,
            },
        ],
    }
}

/// Offspring {2}. At the beginning of combat on your turn, target Mouse you
/// control gains your choice of double strike or trample until end of turn.
const MANIFOLD_MOUSE_TRIGGERS: [TriggeredAbilityDef; 2] = [
    TriggeredAbilityDef {
        intervening_if_kicked: true,
        ..etb_trigger(manifold_mouse_offspring_effect)
    },
    TriggeredAbilityDef {
        condition: TriggerCondition::BeginningOfControllerCombat,
        ..etb_trigger(manifold_mouse_combat_effect)
    },
];

fn yotian_frontliner_attack_effect() -> EffectOp {
    EffectOp::PumpTargetUntilEndOfTurnDynamic {
        target: TargetRef::Target(0),
        power: DynamicValueDef::Fixed(1),
        toughness: DynamicValueDef::Fixed(1),
    }
}

/// Whenever it attacks, another target creature you control gets +1/+1
/// until end of turn. Unearth {W} (a graveyard activated ability; its exile
/// at the next end step shares warp's delayed exile).
const YOTIAN_FRONTLINER_TRIGGERS: [TriggeredAbilityDef; 2] = [
    TriggeredAbilityDef {
        condition: TriggerCondition::Attacks,
        ..etb_trigger(yotian_frontliner_attack_effect)
    },
    TriggeredAbilityDef {
        condition: TriggerCondition::BeginningEndStepAfterUnearth,
        ..etb_trigger(warp_exile_effect)
    },
];

fn cori_steel_cutter_flurry_effect() -> EffectOp {
    let monk = crate::card_def::card_id_by_name("Monk Token").expect("Monk Token in CARD_DEFS");
    // "You may attach this Equipment to it": the choice is made as the
    // ability resolves, before the token exists, which no information
    // separates from choosing just after.
    EffectOp::Choice {
        controller: PlayerRef::Controller,
        options: vec![
            EffectOp::CreateTokenAndAttachSource { token_def: monk },
            EffectOp::CreateToken {
                token_def: monk,
                controller: PlayerRef::Controller,
            },
        ],
    }
}

/// Equipped creature gets +1/+1 and has trample and haste. Flurry: whenever
/// you cast your second spell each turn, create a 1/1 white Monk with
/// prowess; you may attach this Equipment to it. Equip {1}{R}.
const CORI_STEEL_CUTTER_TRIGGERS: [TriggeredAbilityDef; 1] = [TriggeredAbilityDef {
    condition: TriggerCondition::ControllerCastsSecondSpellEachTurn,
    ..etb_trigger(cori_steel_cutter_flurry_effect)
}];

fn soul_shackled_zombie_effect() -> EffectOp {
    EffectOp::ExileSingleGraveyardTargetsThenDrainTwoV1
}

const SOUL_SHACKLED_ZOMBIE_TRIGGERS: [TriggeredAbilityDef; 1] =
    [etb_trigger(soul_shackled_zombie_effect)];

fn graveyard_trespasser_effect() -> EffectOp {
    EffectOp::ExileGraveyardTargetsDrainPerCreature { max_targets: 1 }
}

fn graveyard_glutton_effect() -> EffectOp {
    EffectOp::ExileGraveyardTargetsDrainPerCreature { max_targets: 2 }
}

/// Wardâ€”Discard a card (both faces). Whenever it enters or attacks, exile
/// up to one target card from a graveyard; if a creature card was exiled,
/// drain 1. Daybound. Graveyard Glutton (4/4, nightbound): the same on
/// entering or attacking with up to two cards, draining 1 per creature card.
const GRAVEYARD_TRESPASSER_TRIGGERS: [TriggeredAbilityDef; 4] = [
    etb_trigger(graveyard_trespasser_effect),
    TriggeredAbilityDef {
        condition: TriggerCondition::Attacks,
        ..etb_trigger(graveyard_trespasser_effect)
    },
    TriggeredAbilityDef {
        face_index: 1,
        ..etb_trigger(graveyard_glutton_effect)
    },
    TriggeredAbilityDef {
        condition: TriggerCondition::Attacks,
        face_index: 1,
        ..etb_trigger(graveyard_glutton_effect)
    },
];

fn overlord_of_the_mistmoors_effect() -> EffectOp {
    let insect = crate::card_def::card_id_by_name("White Insect Token")
        .expect("White Insect Token in CARD_DEFS");
    EffectOp::Sequence(vec![
        EffectOp::CreateToken {
            token_def: insect,
            controller: PlayerRef::Controller,
        },
        EffectOp::CreateToken {
            token_def: insect,
            controller: PlayerRef::Controller,
        },
    ])
}

fn remove_time_counter_effect() -> EffectOp {
    EffectOp::RemoveTimeCounterFromSource
}

/// Impending 4â€”{2}{W}{W}. Whenever it enters or attacks, create two 2/1
/// white Insect creature tokens with flying.
const OVERLORD_OF_THE_MISTMOORS_TRIGGERS: [TriggeredAbilityDef; 3] = [
    etb_trigger(overlord_of_the_mistmoors_effect),
    TriggeredAbilityDef {
        condition: TriggerCondition::Attacks,
        ..etb_trigger(overlord_of_the_mistmoors_effect)
    },
    TriggeredAbilityDef {
        condition: TriggerCondition::BeginningControllerEndStepWithTimeCounter,
        ..etb_trigger(remove_time_counter_effect)
    },
];

fn enduring_return_effect() -> EffectOp {
    EffectOp::ReturnSourceAsEnduringEnchantment
}

/// "When this dies, if it was a creature, return it to the battlefield
/// under its owner's control. It's an enchantment."
const ENDURING_RETURN_TRIGGER: TriggeredAbilityDef = TriggeredAbilityDef {
    condition: TriggerCondition::DiesIfWasCreature,
    home_zone: Zone::Graveyard,
    ..etb_trigger(enduring_return_effect)
};

fn draw_one_effect() -> EffectOp {
    EffectOp::DrawCards {
        player: PlayerRef::Controller,
        count: 1,
    }
}

/// Flash. Whenever a creature you control deals combat damage to a player,
/// draw a card. Enduring.
const ENDURING_CURIOSITY_TRIGGERS: [TriggeredAbilityDef; 2] = [
    TriggeredAbilityDef {
        condition: TriggerCondition::ControlledCreatureDealsCombatDamageToPlayer,
        ..etb_trigger(draw_one_effect)
    },
    ENDURING_RETURN_TRIGGER,
];

/// Lifelink. Whenever one or more other creatures you control with power 2
/// or less enter, draw a card (once each turn). Enduring.
const ENDURING_INNOCENCE_TRIGGERS: [TriggeredAbilityDef; 2] = [
    TriggeredAbilityDef {
        condition: TriggerCondition::OtherControlledCreatureWithPowerAtMostEntersOncePerTurn(2),
        ..etb_trigger(draw_one_effect)
    },
    ENDURING_RETURN_TRIGGER,
];

fn chrome_host_seedshark_effect() -> EffectOp {
    EffectOp::BindIncubateToTriggerSpell
}

/// Flying. Whenever you cast a noncreature spell, incubate X, where X is
/// that spell's mana value.
const CHROME_HOST_SEEDSHARK_TRIGGERS: [TriggeredAbilityDef; 1] = [TriggeredAbilityDef {
    condition: TriggerCondition::CastNoncreatureSpell,
    ..etb_trigger(chrome_host_seedshark_effect)
}];

fn training_effect() -> EffectOp {
    EffectOp::PutPlusOnePlusOneCounter {
        object: ObjectRef::ThisSource,
    }
}

/// Training. ({2}{W}, remove two +1/+1 counters: destroy target artifact
/// or enchantment is an activated ability.)
const HOPEFUL_INITIATE_TRIGGERS: [TriggeredAbilityDef; 1] = [TriggeredAbilityDef {
    condition: TriggerCondition::AttacksWithGreaterPowerAttacker,
    ..etb_trigger(training_effect)
}];

fn forsaken_miner_crime_effect() -> EffectOp {
    // The optional payment must be the program root; the return re-checks
    // that the card is still the graveyard incarnation that triggered.
    EffectOp::MayPayManaThen {
        player: PlayerRef::Controller,
        colored: vec![crate::mana::ManaColor::B],
        generic: 0,
        then: Box::new(EffectOp::Conditional {
            cond: EffectCond::SourceStillInTriggerZone,
            then: Box::new(EffectOp::MoveObject {
                object: ObjectRef::ThisSource,
                to_zone: Zone::Battlefield,
            }),
            else_: Box::new(EffectOp::Sequence(vec![])),
        }),
    }
}

/// Can't block (`standard_keywords_v1::cant_block`). Whenever you commit a
/// crime, you may pay {B}; if you do, return it from your graveyard to the
/// battlefield.
const FORSAKEN_MINER_TRIGGERS: [TriggeredAbilityDef; 1] = [TriggeredAbilityDef {
    condition: TriggerCondition::ControllerCommitsCrime,
    home_zone: Zone::Graveyard,
    ..etb_trigger(forsaken_miner_crime_effect)
}];

fn flamewake_phoenix_combat_effect() -> EffectOp {
    // Recheck ferocious once, when resolution starts, before offering payment.
    // The source-incarnation check belongs after payment: paying is permitted
    // even if a response has removed the card from its original graveyard.
    EffectOp::Conditional {
        cond: EffectCond::ControlsCreaturePowerAtLeast(4),
        then: Box::new(EffectOp::MayPayManaThen {
            player: PlayerRef::Controller,
            colored: vec![crate::mana::ManaColor::R],
            generic: 0,
            then: Box::new(EffectOp::Conditional {
                cond: EffectCond::SourceStillInTriggerZone,
                then: Box::new(EffectOp::MoveObject {
                    object: ObjectRef::ThisSource,
                    to_zone: Zone::Battlefield,
                }),
                else_: Box::new(EffectOp::Sequence(vec![])),
            }),
        }),
        else_: Box::new(EffectOp::Sequence(vec![])),
    }
}

const FLAMEWAKE_PHOENIX_TRIGGERS: [TriggeredAbilityDef; 1] = [TriggeredAbilityDef {
    condition: TriggerCondition::BeginningControllerCombatWithCreaturePowerAtLeast(4),
    home_zone: Zone::Graveyard,
    ..etb_trigger(flamewake_phoenix_combat_effect)
}];

fn aloe_alchemist_plotted_effect() -> EffectOp {
    EffectOp::Sequence(vec![
        EffectOp::PumpTargetUntilEndOfTurnDynamic {
            target: TargetRef::Target(0),
            power: DynamicValueDef::Fixed(3),
            toughness: DynamicValueDef::Fixed(2),
        },
        EffectOp::GrantKeywordTargetUntilEndOfTurn {
            object: ObjectRef::Target(0),
            keyword: Keywords::TRAMPLE,
        },
    ])
}

/// When it becomes plotted, target creature gets +3/+2 and gains trample
/// until end of turn. Plot {1}{G}.
const ALOE_ALCHEMIST_TRIGGERS: [TriggeredAbilityDef; 1] = [TriggeredAbilityDef {
    condition: TriggerCondition::BecomesPlotted,
    home_zone: Zone::Exile,
    ..etb_trigger(aloe_alchemist_plotted_effect)
}];

fn iridescent_vinelasher_offspring_effect() -> EffectOp {
    let token_def = crate::card_def::card_id_by_name("Iridescent Vinelasher Offspring Token")
        .expect("Iridescent Vinelasher Offspring Token in CARD_DEFS");
    EffectOp::Conditional {
        cond: EffectCond::WasKicked,
        then: Box::new(EffectOp::CreateToken {
            token_def,
            controller: PlayerRef::Controller,
        }),
        else_: Box::new(EffectOp::Sequence(vec![])),
    }
}

fn iridescent_vinelasher_landfall_effect() -> EffectOp {
    EffectOp::DealDamage {
        target: TargetRef::Target(0),
        amount: 1,
    }
}

/// Offspring {2} (kicker's optional cost): when it enters, if the offspring
/// cost was paid, create a 1/1 token copy of it. The copy is a separate
/// 1/1 token definition with the same name, types and landfall ability.
/// Landfall: 1 damage to target opponent.
const IRIDESCENT_VINELASHER_TRIGGERS: [TriggeredAbilityDef; 2] = [
    TriggeredAbilityDef {
        intervening_if_kicked: true,
        ..etb_trigger(iridescent_vinelasher_offspring_effect)
    },
    TriggeredAbilityDef {
        condition: TriggerCondition::ControlledLandEnters,
        ..etb_trigger(iridescent_vinelasher_landfall_effect)
    },
];

fn nova_hellkite_etb_effect() -> EffectOp {
    EffectOp::DealDamage {
        target: TargetRef::Target(0),
        amount: 1,
    }
}

/// Flying, haste; when it enters, 1 damage to target creature an opponent
/// controls; Warp {2}{R}.
const NOVA_HELLKITE_TRIGGERS: [TriggeredAbilityDef; 2] =
    [etb_trigger(nova_hellkite_etb_effect), WARP_EXILE_TRIGGER];

const KESSIG_FLAMEBREATHER_TRIGGERS: [TriggeredAbilityDef; 1] = [TriggeredAbilityDef {
    condition: TriggerCondition::CastNoncreatureSpell,
    home_zone: Zone::Battlefield,
    intervening_if_kicked: false,
    intervening_if_controls_another_source_card: false,
    face_index: 0,
    effect: kessig_flamebreather_effect,
}];

fn balmor_cast_effect() -> EffectOp {
    EffectOp::BoostControlledCreaturesUntilEndOfTurn {
        power: 1,
        toughness: 0,
        keywords: Keywords::TRAMPLE,
    }
}

const BALMOR_TRIGGERS: [TriggeredAbilityDef; 1] = [TriggeredAbilityDef {
    condition: TriggerCondition::CastInstantOrSorcery,
    ..etb_trigger(balmor_cast_effect)
}];

const FIRESPITTER_WHELP_TRIGGERS: [TriggeredAbilityDef; 1] = [TriggeredAbilityDef {
    condition: TriggerCondition::CastNoncreatureOrSubtype(Subtype::Dragon),
    ..etb_trigger(kessig_flamebreather_effect)
}];
const GIXIAN_INFILTRATOR_TRIGGERS: [TriggeredAbilityDef; 1] = [TriggeredAbilityDef {
    condition: TriggerCondition::SacrificeAnotherPermanent,
    home_zone: Zone::Battlefield,
    intervening_if_kicked: false,
    intervening_if_controls_another_source_card: false,
    face_index: 0,
    effect: gixian_infiltrator_effect,
}];
const WEBWEAVER_CHANGELING_TRIGGERS: [TriggeredAbilityDef; 1] = [TriggeredAbilityDef {
    condition: TriggerCondition::EtbIfGraveyardCreatureCardsAtLeast(3),
    home_zone: Zone::Battlefield,
    intervening_if_kicked: false,
    intervening_if_controls_another_source_card: false,
    face_index: 0,
    effect: webweaver_changeling_effect,
}];
const GLINT_HAWK_TRIGGERS: [TriggeredAbilityDef; 1] = [TriggeredAbilityDef {
    condition: TriggerCondition::Etb,
    home_zone: Zone::Battlefield,
    intervening_if_kicked: false,
    intervening_if_controls_another_source_card: false,
    face_index: 0,
    effect: glint_hawk_effect,
}];
const GATECREEPER_VINE_TRIGGERS: [TriggeredAbilityDef; 1] = [TriggeredAbilityDef {
    condition: TriggerCondition::Etb,
    home_zone: Zone::Battlefield,
    intervening_if_kicked: false,
    intervening_if_controls_another_source_card: false,
    face_index: 0,
    effect: gatecreeper_vine_effect,
}];
const BALUSTRADE_SPY_TRIGGERS: [TriggeredAbilityDef; 1] = [TriggeredAbilityDef {
    condition: TriggerCondition::Etb,
    home_zone: Zone::Battlefield,
    intervening_if_kicked: false,
    intervening_if_controls_another_source_card: false,
    face_index: 0,
    effect: balustrade_spy_effect,
}];
const LOTLETH_GIANT_TRIGGERS: [TriggeredAbilityDef; 1] = [TriggeredAbilityDef {
    condition: TriggerCondition::Etb,
    home_zone: Zone::Battlefield,
    intervening_if_kicked: false,
    intervening_if_controls_another_source_card: false,
    face_index: 0,
    effect: lotleth_giant_effect,
}];
const MESMERIC_FIEND_TRIGGERS: [TriggeredAbilityDef; 2] = [
    TriggeredAbilityDef {
        condition: TriggerCondition::Etb,
        home_zone: Zone::Battlefield,
        intervening_if_kicked: false,
        intervening_if_controls_another_source_card: false,
        face_index: 0,
        effect: mesmeric_fiend_exile_effect,
    },
    TriggeredAbilityDef {
        condition: TriggerCondition::LeftBattlefield,
        // Leave triggers are matched from battlefield last-known
        // information and therefore ignore the source's post-event zone.
        home_zone: Zone::Graveyard,
        intervening_if_kicked: false,
        intervening_if_controls_another_source_card: false,
        face_index: 0,
        effect: mesmeric_fiend_return_effect,
    },
];
const GAIN_THREE_LIFE_ETB_TRIGGERS: [TriggeredAbilityDef; 1] = [TriggeredAbilityDef {
    condition: TriggerCondition::Etb,
    home_zone: Zone::Battlefield,
    intervening_if_kicked: false,
    intervening_if_controls_another_source_card: false,
    face_index: 0,
    effect: gain_three_life_effect,
}];
const SNEAKY_SNACKER_TRIGGERS: [TriggeredAbilityDef; 1] = [TriggeredAbilityDef {
    condition: TriggerCondition::DrawNth(3),
    home_zone: Zone::Graveyard,
    intervening_if_kicked: false,
    intervening_if_controls_another_source_card: false,
    face_index: 0,
    effect: sneaky_snacker_effect,
}];

fn burning_tree_emissary_effect() -> EffectOp {
    // When Burning-Tree Emissary enters the battlefield, add {R}{G}.
    EffectOp::AddMana {
        player: PlayerRef::Controller,
        colors: vec![crate::mana::ManaColor::R, crate::mana::ManaColor::G],
    }
}

fn clockwork_percussionist_dies_effect() -> EffectOp {
    // When Clockwork Percussionist dies, exile the top card of your
    // library. You may play it until the end of your next turn.
    EffectOp::ImpulseDraw {
        count: 1,
        duration: crate::effect::ImpulseDuration::UntilOwnersNextTurn,
    }
}

fn ichor_wellspring_draw_effect() -> EffectOp {
    EffectOp::DrawCards {
        player: PlayerRef::Controller,
        count: 1,
    }
}

fn job_select_effect() -> EffectOp {
    let hero = crate::card_def::card_id_by_name("Hero Token").expect("Hero Token in CARD_DEFS");
    EffectOp::CreateTokenAndAttachSource { token_def: hero }
}

fn nihil_spellbomb_graveyard_effect() -> EffectOp {
    EffectOp::MayPayManaThen {
        player: PlayerRef::Controller,
        colored: vec![crate::mana::ManaColor::B],
        generic: 0,
        then: Box::new(EffectOp::DrawCards {
            player: PlayerRef::Controller,
            count: 1,
        }),
    }
}

fn faerie_miscreant_effect() -> EffectOp {
    EffectOp::Conditional {
        cond: EffectCond::ControlsAnotherSourceCard,
        then: Box::new(EffectOp::DrawCards {
            player: PlayerRef::Controller,
            count: 1,
        }),
        else_: Box::new(EffectOp::Sequence(vec![])),
    }
}

fn faerie_seer_effect() -> EffectOp {
    EffectOp::Scry {
        player: PlayerRef::Controller,
        count: 2,
    }
}

fn outlaw_medic_dies_effect() -> EffectOp {
    EffectOp::DrawCards {
        player: PlayerRef::Controller,
        count: 1,
    }
}

fn adventuring_gear_landfall_effect() -> EffectOp {
    // "Landfall -- Whenever a land you control enters, equipped creature
    // gets +2/+2 until end of turn."
    EffectOp::BoostAttachedCreatureUntilEndOfTurn {
        power: 2,
        toughness: 2,
    }
}

fn goldvein_pick_combat_damage_effect() -> EffectOp {
    // "Whenever equipped creature deals combat damage to a player, create a
    // Treasure token."
    EffectOp::CreateToken {
        token_def: crate::card_def::card_id_by_name("Treasure Token")
            .expect("Treasure Token in CARD_DEFS"),
        controller: PlayerRef::Controller,
    }
}

fn solemn_simulacrum_etb_effect() -> EffectOp {
    // "When this creature enters, you may search your library for a basic
    // land card, put that card onto the battlefield tapped, then shuffle."
    // Declining the optional instruction performs no shuffle. An accepted
    // search still permits failing to find, followed by the required shuffle.
    EffectOp::Choice {
        controller: PlayerRef::Controller,
        options: vec![
            EffectOp::Sequence(vec![]),
            EffectOp::SearchLibraryToBattlefieldTapped {
                player: PlayerRef::Controller,
                filter: crate::effect::LibraryCardFilter::BasicLand,
            },
        ],
    }
}

fn campus_guide_etb_effect() -> EffectOp {
    // "When this creature enters, you may search your library for a basic
    // land card, reveal it, then shuffle and put that card on top."
    // Declining does not search or shuffle. Accepting still permits failing
    // to find a basic land, in which case the library must be shuffled.
    EffectOp::Choice {
        controller: PlayerRef::Controller,
        options: vec![
            EffectOp::Sequence(vec![]),
            EffectOp::SearchLibraryCardsToDestination {
                player: PlayerRef::Controller,
                filter: crate::effect::LibraryCardFilter::BasicLand,
                max_targets: 1,
                destination: crate::effect::LibrarySearchDestinationV1::LibraryTopAfterShuffle,
            },
        ],
    }
}

fn solemn_simulacrum_dies_effect() -> EffectOp {
    // "When this creature dies, you may draw a card."
    EffectOp::Choice {
        controller: PlayerRef::Controller,
        options: vec![
            EffectOp::Sequence(vec![]),
            EffectOp::DrawCards {
                player: PlayerRef::Controller,
                count: 1,
            },
        ],
    }
}

fn refurbished_familiar_etb_effect() -> EffectOp {
    // The kernel is strictly 1v1. The opponent chooses and discards one
    // card when possible; otherwise the Familiar's controller draws one.
    EffectOp::Conditional {
        cond: EffectCond::OpponentHasCardsInHand,
        then: Box::new(EffectOp::DiscardCards {
            player: PlayerRef::Opponent,
            count: 1,
        }),
        else_: Box::new(EffectOp::DrawCards {
            player: PlayerRef::Controller,
            count: 1,
        }),
    }
}

fn squadron_hawk_etb_effect() -> EffectOp {
    let hawk =
        crate::card_def::card_id_by_name("Squadron Hawk").expect("Squadron Hawk in CARD_DEFS");
    EffectOp::SearchLibraryToHandUpTo {
        player: PlayerRef::Controller,
        filter: crate::effect::LibraryCardFilter::CardDefinition(hawk),
        max_targets: 3,
    }
}

fn bind_the_monster_etb_effect() -> EffectOp {
    EffectOp::TapAttachedCreatureAndDamageControllerByPower
}

fn harrier_strix_etb_effect() -> EffectOp {
    EffectOp::TapObject {
        object: ObjectRef::Target(0),
    }
}

/// Bojuka Bog: "When Bojuka Bog enters the battlefield, exile all cards
/// from target player's graveyard." Reuses `EffectOp::ExilePlayersGraveyard`
/// (Nihil Spellbomb's activated-ability effect).
fn bojuka_bog_etb_effect() -> EffectOp {
    EffectOp::ExilePlayersGraveyard {
        player: PlayerRef::Target(0),
    }
}

/// Conduit Pylons: "When Conduit Pylons enters the battlefield, surveil 1."
fn conduit_pylons_etb_effect() -> EffectOp {
    EffectOp::Surveil {
        player: PlayerRef::Controller,
        count: 1,
    }
}

fn lightshell_duo_etb_effect() -> EffectOp {
    EffectOp::Surveil {
        player: PlayerRef::Controller,
        count: 2,
    }
}

fn cephalid_inkmage_etb_effect() -> EffectOp {
    EffectOp::Surveil {
        player: PlayerRef::Controller,
        count: 3,
    }
}

fn humbling_elder_etb_effect() -> EffectOp {
    EffectOp::PumpTargetUntilEndOfTurnDynamic {
        target: TargetRef::Target(0),
        power: DynamicValueDef::Fixed(-2),
        toughness: DynamicValueDef::Fixed(0),
    }
}

/// Meteor Golem: "When this creature enters, destroy target nonland
/// permanent an opponent controls."
fn meteor_golem_etb_effect() -> EffectOp {
    EffectOp::Conditional {
        cond: EffectCond::TargetInZone(0, Zone::Battlefield),
        then: Box::new(EffectOp::DestroyObject {
            object: ObjectRef::Target(0),
        }),
        else_: Box::new(EffectOp::Sequence(vec![])),
    }
}

/// Reclamation Sage: "When this creature enters, you may destroy target
/// artifact or enchantment." The target is chosen when the trigger is put
/// on the stack; the controller decides whether to destroy on resolution,
/// with declining as the first printed option (Kiora's optional shape).
fn reclamation_sage_etb_effect() -> EffectOp {
    EffectOp::Choice {
        controller: PlayerRef::Controller,
        options: vec![EffectOp::Sequence(vec![]), meteor_golem_etb_effect()],
    }
}

fn moon_circuit_hacker_combat_effect_for_entered_this_turn(entered_this_turn: bool) -> EffectOp {
    let after_draw = if entered_this_turn {
        EffectOp::Sequence(vec![])
    } else {
        EffectOp::DiscardCards {
            player: PlayerRef::Controller,
            count: 1,
        }
    };
    EffectOp::Choice {
        controller: PlayerRef::Controller,
        options: vec![
            EffectOp::Sequence(vec![]),
            EffectOp::Sequence(vec![
                EffectOp::DrawCards {
                    player: PlayerRef::Controller,
                    count: 1,
                },
                after_draw,
            ]),
        ],
    }
}

fn moon_circuit_hacker_combat_effect() -> EffectOp {
    // Definition inventory placeholder. Event matching freezes the actual
    // source-incarnation fact into one of the two canonical programs below.
    moon_circuit_hacker_combat_effect_for_entered_this_turn(false)
}

fn ninja_of_the_deep_hours_combat_effect() -> EffectOp {
    EffectOp::Choice {
        controller: PlayerRef::Controller,
        options: vec![
            EffectOp::Sequence(vec![]),
            EffectOp::DrawCards {
                player: PlayerRef::Controller,
                count: 1,
            },
        ],
    }
}

fn saiba_cryptomancer_etb_effect() -> EffectOp {
    EffectOp::BackupTarget {
        target: ObjectRef::Target(0),
        keyword: Keywords::HEXPROOF,
    }
}

fn spellstutter_sprite_etb_effect() -> EffectOp {
    EffectOp::MoveObject {
        object: ObjectRef::Target(0),
        to_zone: Zone::Graveyard,
    }
}

fn lembas_etb_effect() -> EffectOp {
    EffectOp::Sequence(vec![
        EffectOp::Scry {
            player: PlayerRef::Controller,
            count: 1,
        },
        EffectOp::DrawCards {
            player: PlayerRef::Controller,
            count: 1,
        },
    ])
}

fn lembas_graveyard_effect() -> EffectOp {
    EffectOp::ShuffleTriggerSourceIntoOwnersLibrary
}

fn weather_the_storm_cast_effect() -> EffectOp {
    EffectOp::MaterializeStormCopies
}

fn journey_to_nowhere_etb_effect() -> EffectOp {
    EffectOp::ExileTargetLinkedToSource {
        object: crate::effect::ObjectRef::Target(0),
    }
}

/// Banishing Light has one ETB ability; its return is a duration expiration,
/// committed immediately when the exact source incarnation leaves.
const BANISHING_LIGHT_TRIGGERS: [TriggeredAbilityDef; 1] =
    [etb_trigger(journey_to_nowhere_etb_effect)];

fn journey_to_nowhere_ltb_effect() -> EffectOp {
    EffectOp::ReturnObjectsExiledBySource
}

fn masked_vandal_etb_effect() -> EffectOp {
    EffectOp::MayExileFromPlayersGraveyardMatchingThen {
        player: PlayerRef::Controller,
        card_type: CardType::Creature,
        then: Box::new(EffectOp::MoveObject {
            object: ObjectRef::Target(0),
            to_zone: Zone::Exile,
        }),
    }
}

fn troublemaker_ouphe_etb_effect() -> EffectOp {
    EffectOp::Conditional {
        cond: EffectCond::OptionalAdditionalCostPaid(OptionalAdditionalCostDef::Bargain),
        then: Box::new(EffectOp::MoveObject {
            object: ObjectRef::Target(0),
            to_zone: Zone::Exile,
        }),
        else_: Box::new(EffectOp::Sequence(Vec::new())),
    }
}

fn vitu_ghazi_inspector_etb_effect() -> EffectOp {
    EffectOp::Conditional {
        cond: EffectCond::OptionalAdditionalCostPaid(OptionalAdditionalCostDef::CollectEvidence {
            minimum_mana_value: 6,
        }),
        then: Box::new(EffectOp::Sequence(vec![
            EffectOp::PutPlusOnePlusOneCounter {
                object: ObjectRef::Target(0),
            },
            EffectOp::GainLife {
                player: PlayerRef::Controller,
                amount: 2,
            },
        ])),
        else_: Box::new(EffectOp::Sequence(Vec::new())),
    }
}

fn avenging_hunter_etb_effect() -> EffectOp {
    EffectOp::TakeInitiative {
        player: PlayerRef::Controller,
    }
}

fn azure_fleet_admiral_etb_effect() -> EffectOp {
    EffectOp::BecomeMonarch
}

fn delver_of_secrets_effect() -> EffectOp {
    // At the beginning of your upkeep, look at the top card of your
    // library. You may reveal that card. If an instant or sorcery card is
    // revealed this way, transform Delver of Secrets.
    EffectOp::LookAtTopMayRevealThen {
        predicate: CardTypePredicate::InstantOrSorcery,
        then: Box::new(EffectOp::TransformSourceInPlace),
    }
}

fn experimental_synthesizer_impulse_effect() -> EffectOp {
    // When Experimental Synthesizer enters or leaves the battlefield, exile
    // the top card of your library. Until end of turn, you may play that
    // card. Both triggers share this one effect -- the card's text is
    // identical either way.
    EffectOp::ImpulseDraw {
        count: 1,
        duration: crate::effect::ImpulseDuration::EndOfTurn,
    }
}

fn goblin_bushwhacker_effect() -> EffectOp {
    // When this creature enters, if it was kicked, creatures you control
    // get +1/+0 and gain haste until end of turn.
    EffectOp::Conditional {
        cond: EffectCond::WasKicked,
        then: Box::new(EffectOp::PumpControlled {
            filter: crate::effect::CreatureFilter::AnyControlled,
            power: 1,
            toughness: 0,
            grant_haste: true,
        }),
        else_: Box::new(EffectOp::Sequence(vec![])),
    }
}

const BURNING_TREE_EMISSARY_TRIGGERS: [TriggeredAbilityDef; 1] = [TriggeredAbilityDef {
    condition: TriggerCondition::Etb,
    home_zone: Zone::Battlefield,
    intervening_if_kicked: false,
    intervening_if_controls_another_source_card: false,
    face_index: 0,
    effect: burning_tree_emissary_effect,
}];
const CLOCKWORK_PERCUSSIONIST_TRIGGERS: [TriggeredAbilityDef; 1] = [TriggeredAbilityDef {
    condition: TriggerCondition::LeftBattlefieldToGraveyard,
    home_zone: Zone::Graveyard,
    intervening_if_kicked: false,
    intervening_if_controls_another_source_card: false,
    face_index: 0,
    effect: clockwork_percussionist_dies_effect,
}];
const ICHOR_WELLSPRING_TRIGGERS: [TriggeredAbilityDef; 2] = [
    TriggeredAbilityDef {
        condition: TriggerCondition::Etb,
        home_zone: Zone::Battlefield,
        intervening_if_kicked: false,
        intervening_if_controls_another_source_card: false,
        face_index: 0,
        effect: ichor_wellspring_draw_effect,
    },
    TriggeredAbilityDef {
        condition: TriggerCondition::LeftBattlefieldToGraveyard,
        home_zone: Zone::Graveyard,
        intervening_if_kicked: false,
        intervening_if_controls_another_source_card: false,
        face_index: 0,
        effect: ichor_wellspring_draw_effect,
    },
];
const CRYOGEN_RELIC_TRIGGERS: [TriggeredAbilityDef; 2] = [
    TriggeredAbilityDef {
        condition: TriggerCondition::Etb,
        home_zone: Zone::Battlefield,
        intervening_if_kicked: false,
        intervening_if_controls_another_source_card: false,
        face_index: 0,
        effect: ichor_wellspring_draw_effect,
    },
    TriggeredAbilityDef {
        condition: TriggerCondition::LeftBattlefield,
        home_zone: Zone::Graveyard,
        intervening_if_kicked: false,
        intervening_if_controls_another_source_card: false,
        face_index: 0,
        effect: ichor_wellspring_draw_effect,
    },
];
const JOB_SELECT_TRIGGERS: [TriggeredAbilityDef; 1] = [TriggeredAbilityDef {
    condition: TriggerCondition::Etb,
    home_zone: Zone::Battlefield,
    intervening_if_kicked: false,
    intervening_if_controls_another_source_card: false,
    face_index: 0,
    effect: job_select_effect,
}];
const NIHIL_SPELLBOMB_TRIGGERS: [TriggeredAbilityDef; 1] = [TriggeredAbilityDef {
    condition: TriggerCondition::LeftBattlefieldToGraveyard,
    home_zone: Zone::Graveyard,
    intervening_if_kicked: false,
    intervening_if_controls_another_source_card: false,
    face_index: 0,
    effect: nihil_spellbomb_graveyard_effect,
}];
const EXPERIMENTAL_SYNTHESIZER_TRIGGERS: [TriggeredAbilityDef; 2] = [
    TriggeredAbilityDef {
        condition: TriggerCondition::Etb,
        home_zone: Zone::Battlefield,
        intervening_if_kicked: false,
        intervening_if_controls_another_source_card: false,
        face_index: 0,
        effect: experimental_synthesizer_impulse_effect,
    },
    TriggeredAbilityDef {
        condition: TriggerCondition::LeftBattlefield,
        // Leave-the-battlefield conditions use last-known information and
        // therefore deliberately ignore this post-event zone gate.
        home_zone: Zone::Graveyard,
        intervening_if_kicked: false,
        intervening_if_controls_another_source_card: false,
        face_index: 0,
        effect: experimental_synthesizer_impulse_effect,
    },
];
const GOBLIN_BUSHWHACKER_TRIGGERS: [TriggeredAbilityDef; 1] = [TriggeredAbilityDef {
    condition: TriggerCondition::Etb,
    home_zone: Zone::Battlefield,
    intervening_if_kicked: true,
    intervening_if_controls_another_source_card: false,
    face_index: 0,
    effect: goblin_bushwhacker_effect,
}];

const FAERIE_MISCREANT_TRIGGERS: [TriggeredAbilityDef; 1] = [TriggeredAbilityDef {
    condition: TriggerCondition::Etb,
    home_zone: Zone::Battlefield,
    intervening_if_kicked: false,
    intervening_if_controls_another_source_card: true,
    face_index: 0,
    effect: faerie_miscreant_effect,
}];

const FAERIE_SEER_TRIGGERS: [TriggeredAbilityDef; 1] = [TriggeredAbilityDef {
    condition: TriggerCondition::Etb,
    home_zone: Zone::Battlefield,
    intervening_if_kicked: false,
    intervening_if_controls_another_source_card: false,
    face_index: 0,
    effect: faerie_seer_effect,
}];

const OUTLAW_MEDIC_TRIGGERS: [TriggeredAbilityDef; 1] = [TriggeredAbilityDef {
    condition: TriggerCondition::LeftBattlefieldToGraveyard,
    home_zone: Zone::Graveyard,
    intervening_if_kicked: false,
    intervening_if_controls_another_source_card: false,
    face_index: 0,
    effect: outlaw_medic_dies_effect,
}];

const ADVENTURING_GEAR_TRIGGERS: [TriggeredAbilityDef; 1] = [TriggeredAbilityDef {
    condition: TriggerCondition::ControlledLandEnters,
    home_zone: Zone::Battlefield,
    intervening_if_kicked: false,
    intervening_if_controls_another_source_card: false,
    face_index: 0,
    effect: adventuring_gear_landfall_effect,
}];

const GOLDVEIN_PICK_TRIGGERS: [TriggeredAbilityDef; 1] = [TriggeredAbilityDef {
    condition: TriggerCondition::EquippedCreatureDealsCombatDamageToPlayer,
    home_zone: Zone::Battlefield,
    intervening_if_kicked: false,
    intervening_if_controls_another_source_card: false,
    face_index: 0,
    effect: goldvein_pick_combat_damage_effect,
}];

const CAMPUS_GUIDE_TRIGGERS: [TriggeredAbilityDef; 1] = [TriggeredAbilityDef {
    face_index: 0,
    condition: TriggerCondition::Etb,
    home_zone: Zone::Battlefield,
    intervening_if_kicked: false,
    intervening_if_controls_another_source_card: false,
    effect: campus_guide_etb_effect,
}];

const SOLEMN_SIMULACRUM_TRIGGERS: [TriggeredAbilityDef; 2] = [
    TriggeredAbilityDef {
        condition: TriggerCondition::Etb,
        home_zone: Zone::Battlefield,
        intervening_if_kicked: false,
        intervening_if_controls_another_source_card: false,
        face_index: 0,
        effect: solemn_simulacrum_etb_effect,
    },
    TriggeredAbilityDef {
        condition: TriggerCondition::LeftBattlefieldToGraveyard,
        home_zone: Zone::Graveyard,
        intervening_if_kicked: false,
        intervening_if_controls_another_source_card: false,
        face_index: 0,
        effect: solemn_simulacrum_dies_effect,
    },
];

const REFURBISHED_FAMILIAR_TRIGGERS: [TriggeredAbilityDef; 1] = [TriggeredAbilityDef {
    condition: TriggerCondition::Etb,
    home_zone: Zone::Battlefield,
    intervening_if_kicked: false,
    intervening_if_controls_another_source_card: false,
    face_index: 0,
    effect: refurbished_familiar_etb_effect,
}];

const SQUADRON_HAWK_TRIGGERS: [TriggeredAbilityDef; 1] = [TriggeredAbilityDef {
    condition: TriggerCondition::Etb,
    home_zone: Zone::Battlefield,
    intervening_if_kicked: false,
    intervening_if_controls_another_source_card: false,
    face_index: 0,
    effect: squadron_hawk_etb_effect,
}];

const BIND_THE_MONSTER_TRIGGERS: [TriggeredAbilityDef; 1] = [TriggeredAbilityDef {
    condition: TriggerCondition::Etb,
    home_zone: Zone::Battlefield,
    intervening_if_kicked: false,
    intervening_if_controls_another_source_card: false,
    face_index: 0,
    effect: bind_the_monster_etb_effect,
}];

const HARRIER_STRIX_TRIGGERS: [TriggeredAbilityDef; 1] = [TriggeredAbilityDef {
    condition: TriggerCondition::Etb,
    home_zone: Zone::Battlefield,
    intervening_if_kicked: false,
    intervening_if_controls_another_source_card: false,
    face_index: 0,
    effect: harrier_strix_etb_effect,
}];

const BOJUKA_BOG_TRIGGERS: [TriggeredAbilityDef; 1] = [TriggeredAbilityDef {
    condition: TriggerCondition::Etb,
    home_zone: Zone::Battlefield,
    intervening_if_kicked: false,
    intervening_if_controls_another_source_card: false,
    face_index: 0,
    effect: bojuka_bog_etb_effect,
}];

const CONDUIT_PYLONS_TRIGGERS: [TriggeredAbilityDef; 1] = [TriggeredAbilityDef {
    condition: TriggerCondition::Etb,
    home_zone: Zone::Battlefield,
    intervening_if_kicked: false,
    intervening_if_controls_another_source_card: false,
    face_index: 0,
    effect: conduit_pylons_etb_effect,
}];

const HUMBLING_ELDER_TRIGGERS: [TriggeredAbilityDef; 1] = [TriggeredAbilityDef {
    condition: TriggerCondition::Etb,
    home_zone: Zone::Battlefield,
    intervening_if_kicked: false,
    intervening_if_controls_another_source_card: false,
    face_index: 0,
    effect: humbling_elder_etb_effect,
}];

/// Dauntless Veteran: "Whenever this creature attacks, creatures you
/// control get +1/+1 until end of turn."
fn dauntless_veteran_attack_effect() -> EffectOp {
    EffectOp::BoostControlledCreaturesUntilEndOfTurn {
        power: 1,
        toughness: 1,
        keywords: Keywords::NONE,
    }
}

const DAUNTLESS_VETERAN_TRIGGERS: [TriggeredAbilityDef; 1] = [TriggeredAbilityDef {
    condition: TriggerCondition::Attacks,
    ..etb_trigger(dauntless_veteran_attack_effect)
}];

/// Crackling Cyclops: "Whenever you cast a noncreature spell, this creature
/// gets +3/+0 until end of turn."
fn crackling_cyclops_effect() -> EffectOp {
    EffectOp::BindTemporaryBoostToTriggerSource {
        power: 3,
        toughness: 0,
    }
}

const KYKAR_TRIGGERS: [TriggeredAbilityDef; 1] = [TriggeredAbilityDef {
    condition: TriggerCondition::CastNoncreatureSpell,
    ..etb_trigger(crate::effect::kykar_v1::marker)
}];

const CRACKLING_CYCLOPS_TRIGGERS: [TriggeredAbilityDef; 1] = [TriggeredAbilityDef {
    condition: TriggerCondition::CastNoncreatureSpell,
    ..etb_trigger(crackling_cyclops_effect)
}];

const METEOR_GOLEM_TRIGGERS: [TriggeredAbilityDef; 1] = [TriggeredAbilityDef {
    face_index: 0,
    condition: TriggerCondition::Etb,
    home_zone: Zone::Battlefield,
    intervening_if_kicked: false,
    intervening_if_controls_another_source_card: false,
    effect: meteor_golem_etb_effect,
}];

const RECLAMATION_SAGE_TRIGGERS: [TriggeredAbilityDef; 1] = [TriggeredAbilityDef {
    face_index: 0,
    condition: TriggerCondition::Etb,
    home_zone: Zone::Battlefield,
    intervening_if_kicked: false,
    intervening_if_controls_another_source_card: false,
    effect: reclamation_sage_etb_effect,
}];

const MOON_CIRCUIT_HACKER_TRIGGERS: [TriggeredAbilityDef; 1] = [TriggeredAbilityDef {
    condition: TriggerCondition::DealsCombatDamageToPlayer,
    home_zone: Zone::Battlefield,
    intervening_if_kicked: false,
    intervening_if_controls_another_source_card: false,
    face_index: 0,
    effect: moon_circuit_hacker_combat_effect,
}];

const NINJA_OF_THE_DEEP_HOURS_TRIGGERS: [TriggeredAbilityDef; 1] = [TriggeredAbilityDef {
    condition: TriggerCondition::DealsCombatDamageToPlayer,
    home_zone: Zone::Battlefield,
    intervening_if_kicked: false,
    intervening_if_controls_another_source_card: false,
    face_index: 0,
    effect: ninja_of_the_deep_hours_combat_effect,
}];

const SAIBA_CRYPTOMANCER_TRIGGERS: [TriggeredAbilityDef; 1] = [TriggeredAbilityDef {
    condition: TriggerCondition::Etb,
    home_zone: Zone::Battlefield,
    intervening_if_kicked: false,
    intervening_if_controls_another_source_card: false,
    face_index: 0,
    effect: saiba_cryptomancer_etb_effect,
}];

const SPELLSTUTTER_SPRITE_TRIGGERS: [TriggeredAbilityDef; 1] = [TriggeredAbilityDef {
    condition: TriggerCondition::Etb,
    home_zone: Zone::Battlefield,
    intervening_if_kicked: false,
    intervening_if_controls_another_source_card: false,
    face_index: 0,
    effect: spellstutter_sprite_etb_effect,
}];

const LEMBAS_TRIGGERS: [TriggeredAbilityDef; 2] = [
    TriggeredAbilityDef {
        condition: TriggerCondition::Etb,
        home_zone: Zone::Battlefield,
        intervening_if_kicked: false,
        intervening_if_controls_another_source_card: false,
        face_index: 0,
        effect: lembas_etb_effect,
    },
    TriggeredAbilityDef {
        condition: TriggerCondition::LeftBattlefieldToGraveyard,
        home_zone: Zone::Graveyard,
        intervening_if_kicked: false,
        intervening_if_controls_another_source_card: false,
        face_index: 0,
        effect: lembas_graveyard_effect,
    },
];

const WEATHER_THE_STORM_TRIGGERS: [TriggeredAbilityDef; 1] = [TriggeredAbilityDef {
    condition: TriggerCondition::CastSelf,
    home_zone: Zone::Stack,
    intervening_if_kicked: false,
    intervening_if_controls_another_source_card: false,
    face_index: 0,
    effect: weather_the_storm_cast_effect,
}];

const JOURNEY_TO_NOWHERE_TRIGGERS: [TriggeredAbilityDef; 2] = [
    TriggeredAbilityDef {
        condition: TriggerCondition::Etb,
        home_zone: Zone::Battlefield,
        intervening_if_kicked: false,
        intervening_if_controls_another_source_card: false,
        face_index: 0,
        effect: journey_to_nowhere_etb_effect,
    },
    TriggeredAbilityDef {
        condition: TriggerCondition::LeftBattlefield,
        // Leave-the-battlefield triggers use the historical battlefield
        // incarnation and deliberately ignore this post-event zone gate.
        home_zone: Zone::Graveyard,
        intervening_if_kicked: false,
        intervening_if_controls_another_source_card: false,
        face_index: 0,
        effect: journey_to_nowhere_ltb_effect,
    },
];
const MASKED_VANDAL_TRIGGERS: [TriggeredAbilityDef; 1] = [TriggeredAbilityDef {
    condition: TriggerCondition::Etb,
    home_zone: Zone::Battlefield,
    intervening_if_kicked: false,
    intervening_if_controls_another_source_card: false,
    face_index: 0,
    effect: masked_vandal_etb_effect,
}];

const TROUBLEMAKER_OUPHE_TRIGGERS: [TriggeredAbilityDef; 1] = [TriggeredAbilityDef {
    condition: TriggerCondition::Etb,
    home_zone: Zone::Battlefield,
    intervening_if_kicked: false,
    intervening_if_controls_another_source_card: false,
    face_index: 0,
    effect: troublemaker_ouphe_etb_effect,
}];

const VITU_GHAZI_INSPECTOR_TRIGGERS: [TriggeredAbilityDef; 1] = [TriggeredAbilityDef {
    condition: TriggerCondition::Etb,
    home_zone: Zone::Battlefield,
    intervening_if_kicked: false,
    intervening_if_controls_another_source_card: false,
    face_index: 0,
    effect: vitu_ghazi_inspector_etb_effect,
}];

const AVENGING_HUNTER_TRIGGERS: [TriggeredAbilityDef; 1] = [TriggeredAbilityDef {
    condition: TriggerCondition::Etb,
    home_zone: Zone::Battlefield,
    intervening_if_kicked: false,
    intervening_if_controls_another_source_card: false,
    face_index: 0,
    effect: avenging_hunter_etb_effect,
}];

const AZURE_FLEET_ADMIRAL_TRIGGERS: [TriggeredAbilityDef; 1] = [TriggeredAbilityDef {
    condition: TriggerCondition::Etb,
    home_zone: Zone::Battlefield,
    intervening_if_kicked: false,
    intervening_if_controls_another_source_card: false,
    face_index: 0,
    effect: azure_fleet_admiral_etb_effect,
}];

const DELVER_OF_SECRETS_TRIGGERS: [TriggeredAbilityDef; 1] = [TriggeredAbilityDef {
    condition: TriggerCondition::BeginningOfUpkeep {
        controller_only: true,
    },
    home_zone: Zone::Battlefield,
    intervening_if_kicked: false,
    intervening_if_controls_another_source_card: false,
    face_index: 0,
    effect: delver_of_secrets_effect,
}];

/// The pool's implemented triggered abilities, matched by card name (ids are
/// codegen-assigned from `cards_v1.json`'s array order and not worth
/// duplicating as constants here -- see `build.rs`'s module doc on id
/// stability). Every other card in the pool has no triggered ability
/// implemented and falls through to `&[]`.
///
/// Memoized per definition id: the dispatch below is a pure function of the
/// static `CARD_DEFS` entry, but its by-name `match` is a long chain of string
/// compares, and trigger collection calls it for every object in every zone on
/// every committed event batch.
#[cfg(all(
    feature = "limited-fdn-fixtures",
    not(feature = "standard-magezero-fixtures")
))]
pub(crate) fn painful_quandary_payment_v1() -> EffectOp {
    EffectOp::MayDiscardCardOtherwiseV1 {
        player: PlayerRef::Opponent,
        unpaid: Box::new(EffectOp::LoseLife {
            player: PlayerRef::Opponent,
            amount: 5,
        }),
    }
}
#[cfg(all(
    feature = "limited-fdn-fixtures",
    not(feature = "standard-magezero-fixtures")
))]
const PAINFUL_QUANDARY_TRIGGERS_V1: [TriggeredAbilityDef; 1] = [TriggeredAbilityDef {
    condition: TriggerCondition::OpponentCastsSpellV1,
    ..etb_trigger(painful_quandary_payment_v1)
}];
fn tersa_discard_draw() -> EffectOp {
    EffectOp::DiscardUpToThenDraw {
        player: PlayerRef::Controller,
        maximum: 2,
    }
}
fn tersa_random_exile() -> EffectOp {
    EffectOp::ExileRandomGraveyardCardPlayableThisTurn {
        player: PlayerRef::Controller,
        minimum_cards: 7,
    }
}
const TERSA_LIGHTSHATTER_TRIGGERS: [TriggeredAbilityDef; 2] = [
    etb_trigger(tersa_discard_draw),
    TriggeredAbilityDef {
        condition: TriggerCondition::AttacksWithControllerGraveyardCardCountAtLeast(7),
        ..etb_trigger(tersa_random_exile)
    },
];
fn zoetic_glyph_discover() -> EffectOp {
    EffectOp::Discover { limit: 3 }
}
fn collectors_cage_hideaway() -> EffectOp {
    EffectOp::Hideaway { count: 5 }
}
const ZOETIC_GLYPH_TRIGGERS: [TriggeredAbilityDef; 1] = [TriggeredAbilityDef {
    condition: TriggerCondition::LeftBattlefieldToGraveyard,
    home_zone: Zone::Graveyard,
    ..etb_trigger(zoetic_glyph_discover)
}];
const COLLECTORS_CAGE_TRIGGERS: [TriggeredAbilityDef; 1] = [etb_trigger(collectors_cage_hideaway)];
fn bloom_kin_search() -> EffectOp {
    EffectOp::SearchLibraryCardsToDestination {
        player: PlayerRef::Controller,
        filter: crate::effect::LibraryCardFilter::LandWithSubtype(Subtype::Forest),
        max_targets: 2,
        destination: crate::effect::LibrarySearchDestinationV1::FirstBattlefieldTappedRestHand,
    }
}
const BLOOM_KIN_TRIGGERS: [TriggeredAbilityDef; 1] = [TriggeredAbilityDef {
    condition: TriggerCondition::TurnedFaceUp,
    ..etb_trigger(bloom_kin_search)
}];

const HIGH_SOCIETY_HUNTER_TRIGGERS: [TriggeredAbilityDef; 2] = [
    TriggeredAbilityDef {
        condition: TriggerCondition::Attacks,
        ..etb_trigger(crate::high_society_hunter_v1::attack_program)
    },
    TriggeredAbilityDef {
        condition: TriggerCondition::OtherNontokenCreatureDies,
        ..etb_trigger(crate::high_society_hunter_v1::death_program)
    },
];
const SPHINX_LORE_TRIGGERS_V1: [TriggeredAbilityDef; 1] = [TriggeredAbilityDef {
    condition: TriggerCondition::Attacks,
    ..etb_trigger(crate::effect::sphinx_lore_v1::marker)
}];
#[cfg(all(
    test,
    feature = "limited-fdn-fixtures",
    not(feature = "standard-magezero-fixtures")
))]
thread_local! {
    static TEST_TRIGGERS_V1: std::cell::RefCell<Vec<(u16, &'static [TriggeredAbilityDef])>> =
        const { std::cell::RefCell::new(Vec::new()) };
}

/// Test only: while alive on this thread, `triggers_for(card_def)` returns
/// `triggers` in place of the card's own abilities, so a test can hand-build
/// a permanent's triggered ability from existing conditions and effects (the
/// mandatory loop tests, `mandatory_loop_v1`). The card must already have a
/// triggered ability, so the engine's per-card trigger scan reaches it.
#[cfg(all(
    test,
    feature = "limited-fdn-fixtures",
    not(feature = "standard-magezero-fixtures")
))]
pub(crate) struct TestTriggersV1 {
    card_def: u16,
}

#[cfg(all(
    test,
    feature = "limited-fdn-fixtures",
    not(feature = "standard-magezero-fixtures")
))]
impl TestTriggersV1 {
    pub(crate) fn install(card_def: u16, triggers: &'static [TriggeredAbilityDef]) -> Self {
        assert!(
            !triggers_for_uncached(card_def).is_empty(),
            "the host card must already have a triggered ability"
        );
        TEST_TRIGGERS_V1.with(|installed| installed.borrow_mut().push((card_def, triggers)));
        Self { card_def }
    }
}

#[cfg(all(
    test,
    feature = "limited-fdn-fixtures",
    not(feature = "standard-magezero-fixtures")
))]
impl Drop for TestTriggersV1 {
    fn drop(&mut self) {
        TEST_TRIGGERS_V1.with(|installed| {
            installed
                .borrow_mut()
                .retain(|(card_def, _)| *card_def != self.card_def)
        });
    }
}

pub fn triggers_for(card_def: u16) -> &'static [TriggeredAbilityDef] {
    #[cfg(all(
        test,
        feature = "limited-fdn-fixtures",
        not(feature = "standard-magezero-fixtures")
    ))]
    if let Some(triggers) = TEST_TRIGGERS_V1.with(|installed| {
        installed
            .borrow()
            .iter()
            .find(|(installed, _)| *installed == card_def)
            .map(|(_, triggers)| *triggers)
    }) {
        return triggers;
    }
    static TABLE: std::sync::OnceLock<Box<[&'static [TriggeredAbilityDef]]>> =
        std::sync::OnceLock::new();
    let table = TABLE.get_or_init(|| {
        (0..crate::card_def::CARD_DEFS.len())
            .map(|index| triggers_for_uncached(index as u16))
            .collect()
    });
    table.get(card_def as usize).copied().unwrap_or(&[])
}

fn triggers_for_uncached(card_def: u16) -> &'static [TriggeredAbilityDef] {
    let Some(card) = crate::card_def::CARD_DEFS.get(card_def as usize) else {
        return &[];
    };
    if !card.is_executable() {
        return &[];
    }
    if crate::effect::liliana_dreadhorde_v1::definition(card_def) {
        return &crate::effect::liliana_dreadhorde_v1::DEATH_TRIGGERS;
    }
    if card.name == "Sphinx of Forgotten Lore"
        && crate::effect::sphinx_lore_v1::definition(card_def)
    {
        return &SPHINX_LORE_TRIGGERS_V1;
    }
    if card.name == "Quilled Greatwurm" && crate::effect::greatwurm_v1::definition(card_def) {
        return &GREATWURM_TRIGGERS_V1;
    }
    if card.name == "Lathril, Blade of the Elves" {
        return &LATHRIL_TRIGGERS_V1;
    }
    if card.name == "Consuming Aberration" {
        return &CONSUMING_ABERRATION_TRIGGERS_V1;
    }
    if card.name == "Sphinx's Tutelage" {
        return &SPHINXS_TUTELAGE_TRIGGERS_V1;
    }
    if card.name == "Zimone, Paradox Sculptor" {
        return &crate::zimone_paradox_sculptor_v1::TRIGGERS;
    }
    let artist = crate::effect::perforating_artist_v1::triggers(card);
    if !artist.is_empty() {
        return artist;
    }
    if card.other_controlled_nontoken_death_v1.is_some() {
        return crate::spinner_of_souls_v1::triggers(card);
    }
    if card.name == "Flourishing Bloom-Kin" {
        return &BLOOM_KIN_TRIGGERS;
    }
    if card.equipment.is_some_and(|equipment| equipment.job_select) {
        return &JOB_SELECT_TRIGGERS;
    }
    match card.name {
        "Thousand-Year Storm" if crate::effect::thousand_year_storm_v1::definition(card_def) => {
            &THOUSAND_YEAR_STORM_TRIGGERS_V1
        }
        #[cfg(all(
            feature = "limited-fdn-fixtures",
            not(feature = "standard-magezero-fixtures")
        ))]
        "Painful Quandary" => &PAINFUL_QUANDARY_TRIGGERS_V1,
        "Tersa Lightshatter" => &TERSA_LIGHTSHATTER_TRIGGERS,
        "Zoetic Glyph" => &ZOETIC_GLYPH_TRIGGERS,
        "Collector's Cage" => &COLLECTORS_CAGE_TRIGGERS,
        "Embercleave" => &EMBERCLEAVE_TRIGGERS,
        "Celestial Armor" => &CELESTIAL_ARMOR_TRIGGERS,
        "Exemplar of Light" => &EXEMPLAR_OF_LIGHT_TRIGGERS,
        "Vanguard Seraph" => &VANGUARD_SERAPH_TRIGGERS,
        "Cat Collector" => &CAT_COLLECTOR_TRIGGERS,
        "Sun-Blessed Healer" => &SUN_BLESSED_HEALER_TRIGGERS,
        "Mossborn Hydra" => &MOSSBORN_HYDRA_TRIGGERS,
        "Beast-Kin Ranger" => &BEAST_KIN_RANGER_TRIGGERS,
        "Dwynen, Gilt-Leaf Daen" => &DWYNEN_TRIGGERS,
        "Blossoming Sands" | "Thornwood Falls" | "Bloodfell Caves" | "Dismal Backwater"
        | "Jungle Hollow" | "Rugged Highlands" | "Scoured Barrens" | "Swiftwater Cliffs"
        | "Tranquil Cove" | "Wind-Scarred Crag" => &GAIN_ONE_LIFE_TRIGGERS,
        "Ajani's Pridemate" => &AJANIS_PRIDEMATE_TRIGGERS,
        "Marauding Blight-Priest" => &MARAUDING_BLIGHT_PRIEST_TRIGGERS,
        "Sanguine Syphoner" => &SANGUINE_SYPHONER_TRIGGERS,
        "Helpful Hunter" => &HELPFUL_HUNTER_TRIGGERS,
        "Prideful Parent" => &PRIDEFUL_PARENT_TRIGGERS,
        "Icewind Elemental" => &ICEWIND_ELEMENTAL_TRIGGERS,
        "Dreadwing Scavenger" => &DREADWING_SCAVENGER_TRIGGERS,
        "Mischievous Pup" => &MISCHIEVOUS_PUP_TRIGGERS,
        "Felidar Savior" => &FELIDAR_SAVIOR_TRIGGERS,
        "Armasaur Guide" => &ARMASAUR_GUIDE_TRIGGERS,
        "Arbiter of Woe" => &ARBITER_OF_WOE_TRIGGERS,
        "Archmage of Runes" => &ARCHMAGE_OF_RUNES_TRIGGERS,
        "Burglar Rat" => &BURGLAR_RAT_TRIGGERS,
        "Infestation Sage" => &INFESTATION_SAGE_TRIGGERS,
        "Wary Thespian" => &WARY_THESPIAN_TRIGGERS,
        "Firebrand Archer" => &KESSIG_FLAMEBREATHER_TRIGGERS,
        "Spitfire Lagac" => &SPITFIRE_LAGAC_TRIGGERS,
        "Dragon Trainer" => &DRAGON_TRAINER_TRIGGERS,
        "Resolute Reinforcements" => &RESOLUTE_REINFORCEMENTS_TRIGGERS,
        "Elfsworn Giant" => &ELFSWORN_GIANT_TRIGGERS,
        "Eager Trufflesnout" => &EAGER_TRUFFLESNOUT_TRIGGERS,
        "Rite of the Dragoncaller" => &RITE_OF_THE_DRAGONCALLER_TRIGGERS,
        "Elementalist Adept" => &ELEMENTALIST_ADEPT_TRIGGERS,
        "Lightshell Duo" => &LIGHTSHELL_DUO_TRIGGERS,
        "Cephalid Inkmage" => &CEPHALID_INKMAGE_TRIGGERS,
        "Billowing Shriekmass" => &BILLOWING_SHRIEKMASS_TRIGGERS,
        "Apothecary Stomper" => &APOTHECARY_STOMPER_TRIGGERS,
        "Wardens of the Cycle" => &WARDENS_OF_THE_CYCLE_TRIGGERS,
        "Crypt Feaster" => &CRYPT_FEASTER_TRIGGERS,
        "Erudite Wizard" => &ERUDITE_WIZARD_TRIGGERS,
        "Extravagant Replication" => &EXTRAVAGANT_REPLICATION_TRIGGERS,
        "Phyrexian Arena" => &PHYREXIAN_ARENA_TRIGGERS,
        "Gleaming Barrier" => &GLEAMING_BARRIER_TRIGGERS,
        "Angel of Finality" => &BOJUKA_BOG_TRIGGERS,
        "Bigfin Bouncer" => &BIGFIN_BOUNCER_TRIGGERS,
        "Tragic Banshee" => &TRAGIC_BANSHEE_TRIGGERS,
        "Battlesong Berserker" => &BATTLESONG_BERSERKER_TRIGGERS,
        "Scrawling Crawler" => &SCRAWLING_CRAWLER_TRIGGERS,
        "Vengeful Bloodwitch" => &VENGEFUL_BLOODWITCH_TRIGGERS,
        "Grappling Kraken" => &GRAPPLING_KRAKEN_TRIGGERS,
        "Rune-Scarred Demon" => &RUNE_SCARRED_DEMON_TRIGGERS,
        "Elvish Regrower" => &ELVISH_REGROWER_TRIGGERS,
        "Tinybones, Bauble Burglar" => &crate::engine::tinybones_v72::TRIGGERS,
        "Fiendish Panda" => &crate::fiendish_panda_v1::TRIGGERS,
        "Bloodthirsty Conqueror" => &crate::bloodthirsty_conqueror_v49::TRIGGERS,
        "Vampire Soulcaller" => &VAMPIRE_SOULCALLER_TRIGGERS,
        "Affectionate Indrik" => &AFFECTIONATE_INDRIK_TRIGGERS,
        "Soul-Shackled Zombie" => &SOUL_SHACKLED_ZOMBIE_TRIGGERS,
        "Ambush Wolf" => &AMBUSH_WOLF_TRIGGERS,
        "Tatyova, Benthic Druid" => &TATYOVA_BENTHIC_DRUID_TRIGGERS,
        "Dazzling Angel" => &DAZZLING_ANGEL_TRIGGERS,
        "Skyknight Squire" => &SKYKNIGHT_SQUIRE_TRIGGERS,
        "Clinquant Skymage" => &CLINQUANT_SKYMAGE_TRIGGERS,
        "Mischievous Mystic" => &MISCHIEVOUS_MYSTIC_TRIGGERS,
        "Homunculus Horde" | "Homunculus Horde Token" => &HOMUNCULUS_HORDE_TRIGGERS,
        "Koma, World-Eater" => &KOMA_WORLD_EATER_TRIGGERS,
        "Kiora, the Rising Tide" => &KIORA_RISING_TIDE_TRIGGERS,
        "Slumbering Cerberus" => &SLUMBERING_CERBERUS_TRIGGERS,
        "Wildwood Scourge" => &WILDWOOD_SCOURGE_TRIGGERS,
        "Cackling Prowler" => &CACKLING_PROWLER_TRIGGERS,
        "Hare Apparent" => &HARE_APPARENT_TRIGGERS,
        "Needletooth Pack" => &NEEDLETOOTH_PACK_TRIGGERS,
        "Sylvan Scavenging" => &SYLVAN_SCAVENGING_TRIGGERS,
        "Dwynen's Elite" => &DWYNENS_ELITE_TRIGGERS,
        "Good-Fortune Unicorn" => &GOOD_FORTUNE_UNICORN_TRIGGERS,
        "Guarded Heir" => &GUARDED_HEIR_TRIGGERS,
        "Youthful Valkyrie" => &YOUTHFUL_VALKYRIE_TRIGGERS,
        "Guttersnipe" => &GUTTERSNIPE_TRIGGERS,
        "Murmuring Mystic" => &MURMURING_MYSTIC_TRIGGERS,
        "Voldaren Epicure" => &VOLDAREN_EPICURE_TRIGGERS,
        "Generous Ent" | "Tough Cookie" => &GENEROUS_ENT_TRIGGERS,
        "Gingerbread Cabin" => &GINGERBREAD_CABIN_TRIGGERS,
        "Writhing Chrysalis" => &WRITHING_CHRYSALIS_TRIGGERS,
        "Blood Fountain" | "Bloodtithe Harvester" => &BLOOD_FOUNTAIN_TRIGGERS,
        "Sagu Wildling" => &SAGU_WILDLING_TRIGGERS,
        "Kessig Flamebreather" => &KESSIG_FLAMEBREATHER_TRIGGERS,
        "Balmor, Battlemage Captain" => &BALMOR_TRIGGERS,
        "Firespitter Whelp" => &FIRESPITTER_WHELP_TRIGGERS,
        "Gixian Infiltrator" => &GIXIAN_INFILTRATOR_TRIGGERS,
        "Brineborn Cutthroat" => &BRINEBORN_CUTTHROAT_TRIGGERS,
        "Nessian Hornbeetle" => &NESSIAN_HORNBEETLE_TRIGGERS,
        "Micromancer" => &MICROMANCER_TRIGGERS,
        "Skyship Buccaneer" => &SKYSHIP_BUCCANEER_TRIGGERS,
        "Gorehorn Raider" => &GOREHORN_RAIDER_TRIGGERS,
        "Gutless Plunderer" => &GUTLESS_PLUNDERER_TRIGGERS,
        "Strongbox Raider" => &STRONGBOX_RAIDER_TRIGGERS,
        "Stromkirk Bloodthief" => &STROMKIRK_BLOODTHIEF_TRIGGERS,
        #[cfg(all(
            feature = "limited-fdn-fixtures",
            not(feature = "standard-magezero-fixtures")
        ))]
        "Arahbo, the First Fang" => &ARAHBO_TRIGGERS,
        "Fishing Pole" => &FISHING_POLE_TRIGGERS,
        "Garruk's Uprising" => &GARRUKS_UPRISING_TRIGGERS,

        "Searslicer Goblin" => &SEARSLICER_GOBLIN_TRIGGERS,
        "Midnight Snack" => &MIDNIGHT_SNACK_TRIGGERS,
        "Alesha, Who Laughs at Fate" => &crate::alesha_v1::TRIGGERS,
        "Nine-Lives Familiar" => &crate::nine_lives_familiar_v1::TRIGGERS,
        "Valkyrie's Call" => &crate::valkyries_call_v1::TRIGGERS,
        "Infernal Vessel" => &crate::infernal_vessel_v1::TRIGGERS,
        "Authority of the Consuls" => &AUTHORITY_OF_THE_CONSULS_TRIGGERS,
        "Ruby, Daring Tracker" => &RUBY_DARING_TRACKER_TRIGGERS,
        "Courageous Goblin" => &COURAGEOUS_GOBLIN_TRIGGERS,
        "Frenzied Goblin" => &FRENZIED_GOBLIN_TRIGGERS,
        "Ashroot Animist" => &ASHROOT_ANIMIST_TRIGGERS,
        "Vampire Gourmand" => &VAMPIRE_GOURMAND_TRIGGERS,
        "High-Society Hunter" => &HIGH_SOCIETY_HUNTER_TRIGGERS,
        "Webweaver Changeling" => &WEBWEAVER_CHANGELING_TRIGGERS,
        "Glint Hawk" => &GLINT_HAWK_TRIGGERS,
        "Gatecreeper Vine" => &GATECREEPER_VINE_TRIGGERS,
        "Balustrade Spy" => &BALUSTRADE_SPY_TRIGGERS,
        "Lotleth Giant" => &LOTLETH_GIANT_TRIGGERS,
        "Mesmeric Fiend" => &MESMERIC_FIEND_TRIGGERS,
        "Healer of the Glade" | "Spinewoods Paladin" => &GAIN_THREE_LIFE_ETB_TRIGGERS,
        "Sneaky Snacker" => &SNEAKY_SNACKER_TRIGGERS,
        "Burning-Tree Emissary" => &BURNING_TREE_EMISSARY_TRIGGERS,
        "Clockwork Percussionist" => &CLOCKWORK_PERCUSSIONIST_TRIGGERS,
        "Ichor Wellspring" => &ICHOR_WELLSPRING_TRIGGERS,
        "Cryogen Relic" => &CRYOGEN_RELIC_TRIGGERS,
        "Nihil Spellbomb" => &NIHIL_SPELLBOMB_TRIGGERS,
        "Experimental Synthesizer" => &EXPERIMENTAL_SYNTHESIZER_TRIGGERS,
        "Goblin Bushwhacker" => &GOBLIN_BUSHWHACKER_TRIGGERS,
        "Faerie Miscreant" => &FAERIE_MISCREANT_TRIGGERS,
        "Faerie Seer" => &FAERIE_SEER_TRIGGERS,
        "Outlaw Medic" => &OUTLAW_MEDIC_TRIGGERS,
        "Curator of Destinies" if crate::effect::curator_v1::definition(card_def) => {
            &crate::effect::curator_v1::TRIGGERS
        }
        "Solemn Simulacrum" => &SOLEMN_SIMULACRUM_TRIGGERS,
        "Campus Guide" => &CAMPUS_GUIDE_TRIGGERS,
        "Adventuring Gear" => &ADVENTURING_GEAR_TRIGGERS,
        "Goldvein Pick" => &GOLDVEIN_PICK_TRIGGERS,
        "Refurbished Familiar" => &REFURBISHED_FAMILIAR_TRIGGERS,
        "Squadron Hawk" => &SQUADRON_HAWK_TRIGGERS,
        "Bind the Monster" => &BIND_THE_MONSTER_TRIGGERS,
        "Harrier Strix" => &HARRIER_STRIX_TRIGGERS,
        "Bojuka Bog" => &BOJUKA_BOG_TRIGGERS,
        "Conduit Pylons" => &CONDUIT_PYLONS_TRIGGERS,
        "Elegant Parlor"
        | "Lush Portico"
        | "Underground Mortuary"
        | "Undercity Sewers"
        | "Meticulous Archive"
        | "Hedge Maze"
        | "Thundering Falls"
        | "Raucous Theater"
        | "Commercial District"
        | "Shadowy Backstreet" => &CONDUIT_PYLONS_TRIGGERS,
        "Humbling Elder" => &HUMBLING_ELDER_TRIGGERS,
        "Meteor Golem" => &METEOR_GOLEM_TRIGGERS,
        "Dauntless Veteran" => &DAUNTLESS_VETERAN_TRIGGERS,
        "Crackling Cyclops" => &CRACKLING_CYCLOPS_TRIGGERS,
        "Kykar, Zephyr Awakener" => &KYKAR_TRIGGERS,
        "Reclamation Sage" => &RECLAMATION_SAGE_TRIGGERS,
        "Moon-Circuit Hacker" => &MOON_CIRCUIT_HACKER_TRIGGERS,
        "Ninja of the Deep Hours" => &NINJA_OF_THE_DEEP_HOURS_TRIGGERS,
        "Saiba Cryptomancer" => &SAIBA_CRYPTOMANCER_TRIGGERS,
        "Spellstutter Sprite" => &SPELLSTUTTER_SPRITE_TRIGGERS,
        "Journey to Nowhere" => &JOURNEY_TO_NOWHERE_TRIGGERS,
        "Banishing Light" => &BANISHING_LIGHT_TRIGGERS,
        "Lembas" => &LEMBAS_TRIGGERS,
        "Weather the Storm" => &WEATHER_THE_STORM_TRIGGERS,
        "Masked Vandal" => &MASKED_VANDAL_TRIGGERS,
        "Troublemaker Ouphe" => &TROUBLEMAKER_OUPHE_TRIGGERS,
        "Vitu-Ghazi Inspector" => &VITU_GHAZI_INSPECTOR_TRIGGERS,
        "Avenging Hunter" => &AVENGING_HUNTER_TRIGGERS,
        "Azure Fleet Admiral" => &AZURE_FLEET_ADMIRAL_TRIGGERS,
        "Delver of Secrets" => &DELVER_OF_SECRETS_TRIGGERS,
        "Emberheart Challenger" => &EMBERHEART_CHALLENGER_TRIGGERS,
        "Nova Hellkite" => &NOVA_HELLKITE_TRIGGERS,
        "Iridescent Vinelasher" | "Iridescent Vinelasher Offspring Token" => {
            &IRIDESCENT_VINELASHER_TRIGGERS
        }
        "Aloe Alchemist" => &ALOE_ALCHEMIST_TRIGGERS,
        "Forsaken Miner" => &FORSAKEN_MINER_TRIGGERS,
        "Flamewake Phoenix" => &FLAMEWAKE_PHOENIX_TRIGGERS,
        "Hopeful Initiate" => &HOPEFUL_INITIATE_TRIGGERS,
        "Chrome Host Seedshark" => &CHROME_HOST_SEEDSHARK_TRIGGERS,
        "Brutal Cathar" => &BRUTAL_CATHAR_TRIGGERS,
        "Knight-Errant of Eos" => &KNIGHT_ERRANT_OF_EOS_TRIGGERS,
        "Drake Hatcher" => &DRAKE_HATCHER_TRIGGERS,
        "Monastery Swiftspear" | "Heartfire Immolator" => &MONASTERY_SWIFTSPEAR_TRIGGERS,
        "Heartfire Hero" => &HEARTFIRE_HERO_TRIGGERS,
        "Slickshot Show-Off" => &SLICKSHOT_SHOW_OFF_TRIGGERS,
        "Sanguine Evangelist" => &SANGUINE_EVANGELIST_TRIGGERS,
        "Darkstar Augur" | "Darkstar Augur Offspring Token" => &DARKSTAR_AUGUR_TRIGGERS,
        "Ruin-Lurker Bat" => &RUIN_LURKER_BAT_TRIGGERS,
        "Pawpatch Recruit" | "Pawpatch Recruit Offspring Token" => &PAWPATCH_RECRUIT_TRIGGERS,
        "Manifold Mouse" | "Manifold Mouse Offspring Token" => &MANIFOLD_MOUSE_TRIGGERS,
        "Yotian Frontliner" => &YOTIAN_FRONTLINER_TRIGGERS,
        "Cori-Steel Cutter" => &CORI_STEEL_CUTTER_TRIGGERS,
        "Graveyard Trespasser" => &GRAVEYARD_TRESPASSER_TRIGGERS,
        "Overlord of the Mistmoors" => &OVERLORD_OF_THE_MISTMOORS_TRIGGERS,
        "Enduring Curiosity" => &ENDURING_CURIOSITY_TRIGGERS,
        "Enduring Innocence" => &ENDURING_INNOCENCE_TRIGGERS,
        "Monk Token" => &MONASTERY_SWIFTSPEAR_TRIGGERS,
        "Kellan, Planar Trailblazer" => &KELLAN_TRIGGERS,
        #[cfg(feature = "standard-magezero-fixtures")]
        "Tishana's Tidebinder" => &standard_family_g_v1::TIDEBINDER_TRIGGERS,
        #[cfg(feature = "standard-magezero-fixtures")]
        "Glissa Sunslayer" => &standard_family_g_v1::GLISSA_TRIGGERS,
        #[cfg(feature = "standard-magezero-fixtures")]
        "Tranquil Frillback" => &standard_family_g_v1::FRILLBACK_TRIGGERS,
        #[cfg(feature = "standard-magezero-fixtures")]
        "Zoraline, Cosmos Caller" => &standard_family_g_v1::ZORALINE_TRIGGERS,
        #[cfg(feature = "standard-magezero-fixtures")]
        "Brightglass Gearhulk" => &standard_family_g_v1::BRIGHTGLASS_GEARHULK_TRIGGERS,
        #[cfg(feature = "standard-magezero-fixtures")]
        "Essence Channeler" => &standard_family_g_v1::ESSENCE_CHANNELER_TRIGGERS,
        #[cfg(feature = "standard-magezero-fixtures")]
        "Floodpits Drowner" => &standard_family_g_v1::FLOODPITS_DROWNER_TRIGGERS,
        #[cfg(feature = "standard-magezero-fixtures")]
        "Questing Druid" => &standard_family_g_v1::QUESTING_DRUID_TRIGGERS,
        #[cfg(feature = "standard-magezero-fixtures")]
        "Mosswood Dreadknight" => &standard_family_g_v1::MOSSWOOD_TRIGGERS,
        #[cfg(feature = "standard-magezero-fixtures")]
        "Imodane's Recruiter" => &standard_family_g_v1::IMODANE_TRIGGERS,
        #[cfg(feature = "standard-magezero-fixtures")]
        "Virtue of Loyalty" => &standard_family_g_v1::VIRTUE_LOYALTY_TRIGGERS,
        #[cfg(feature = "standard-magezero-fixtures")]
        "Sandstorm Salvager" => &standard_family_g_v1::SANDSTORM_SALVAGER_TRIGGERS,
        #[cfg(feature = "standard-magezero-fixtures")]
        "Preacher of the Schism" => &standard_family_g_v1::PREACHER_TRIGGERS,
        #[cfg(feature = "standard-magezero-fixtures")]
        "Faerie Dreamthief" => &standard_family_g_v1::FAERIE_DREAMTHIEF_TRIGGERS,
        #[cfg(feature = "standard-magezero-fixtures")]
        "Teething Wurmlet" => &standard_family_g_v1::TEETHING_WURMLET_TRIGGERS,
        #[cfg(feature = "standard-magezero-fixtures")]
        "Surrak, Elusive Hunter" => &standard_family_g_v1::SURRAK_TRIGGERS,
        #[cfg(feature = "standard-magezero-fixtures")]
        "Spyglass Siren" => &standard_family_g_v1::SPYGLASS_SIREN_TRIGGERS,
        #[cfg(feature = "standard-magezero-fixtures")]
        "Dark Confidant" => &standard_family_g_v1::DARK_CONFIDANT_TRIGGERS,
        #[cfg(feature = "standard-magezero-fixtures")]
        "Sheoldred, the Apocalypse" => &standard_family_g_v1::SHEOLDRED_TRIGGERS,
        #[cfg(feature = "standard-magezero-fixtures")]
        "Lagrella, the Magpie" => &self::standard_legends_v1::LAGRELLA,
        #[cfg(feature = "standard-magezero-fixtures")]
        "Shanna, Purifying Blade" => &self::standard_legends_v1::SHANNA,
        #[cfg(feature = "standard-magezero-fixtures")]
        "Djeru and Hazoret" => &self::standard_legends_v1::DJERU,
        #[cfg(feature = "standard-magezero-fixtures")]
        "Gwenna, Eyes of Gaea" => &self::standard_legends_v1::GWENNA,
        #[cfg(feature = "standard-magezero-fixtures")]
        "Ertai Resurrected" => &self::standard_legends_v1::ERTAI,
        #[cfg(feature = "standard-magezero-fixtures")]
        "Halana and Alena, Partners" => &self::standard_legends_v1::HALANA,
        #[cfg(feature = "standard-magezero-fixtures")]
        "Restless Bivouac" => &standard_lands_v2::BIVOUAC,
        #[cfg(feature = "standard-magezero-fixtures")]
        "Restless Cottage" => &standard_lands_v2::COTTAGE,
        #[cfg(feature = "standard-magezero-fixtures")]
        "Restless Fortress" => &standard_lands_v2::FORTRESS,
        #[cfg(feature = "standard-magezero-fixtures")]
        "Restless Prairie" => &standard_lands_v2::PRAIRIE,
        #[cfg(feature = "standard-magezero-fixtures")]
        "Restless Vinestalk" => &standard_lands_v2::VINESTALK,
        #[cfg(feature = "standard-magezero-fixtures")]
        "Restless Reef" => &standard_lands_v2::REEF,
        #[cfg(feature = "standard-magezero-fixtures")]
        "Restless Ridgeline" => &standard_lands_v2::RIDGELINE,
        #[cfg(feature = "standard-magezero-fixtures")]
        "Novice Inspector" => &standard_family_g_v1::NOVICE_INSPECTOR_TRIGGERS,
        #[cfg(feature = "standard-magezero-fixtures")]
        "Sentinel of the Nameless City" => {
            &standard_family_g_v1::SENTINEL_OF_THE_NAMELESS_CITY_TRIGGERS
        }
        #[cfg(feature = "standard-magezero-fixtures")]
        "Cenote Scout" => &standard_family_g_v1::CENOTE_SCOUT_TRIGGERS,
        #[cfg(feature = "standard-magezero-fixtures")]
        "Gatekeeper of Malakir" => &standard_family_g_v1::GATEKEEPER_OF_MALAKIR_TRIGGERS,
        #[cfg(feature = "standard-magezero-fixtures")]
        "Deep-Cavern Bat" => &standard_family_g_v1::DEEP_CAVERN_BAT_TRIGGERS,
        #[cfg(feature = "standard-magezero-fixtures")]
        "Razorkin Needlehead" => &standard_family_g_v1::RAZORKIN_NEEDLEHEAD_TRIGGERS,
        #[cfg(feature = "standard-magezero-fixtures")]
        "Quirion Beastcaller" => &standard_family_g_v1::QUIRION_BEASTCALLER_TRIGGERS,
        #[cfg(feature = "standard-magezero-fixtures")]
        "Ascendant Packleader" => &standard_family_g_v1::ASCENDANT_PACKLEADER_TRIGGERS,
        #[cfg(feature = "standard-magezero-fixtures")]
        "Sharp-Eyed Rookie" => &standard_family_g_v1::SHARP_EYED_ROOKIE_TRIGGERS,
        #[cfg(feature = "standard-magezero-fixtures")]
        "Evolving Adaptive" => &standard_family_g_v1::EVOLVING_ADAPTIVE_TRIGGERS,
        #[cfg(feature = "standard-magezero-fixtures")]
        "Unstoppable Slasher" => &standard_family_g_v1::UNSTOPPABLE_SLASHER_TRIGGERS,
        #[cfg(feature = "standard-magezero-fixtures")]
        "Adeline, Resplendent Cathar" => &standard_family_g_v1::ADELINE_RESPLENDENT_CATHAR_TRIGGERS,
        #[cfg(feature = "standard-magezero-fixtures")]
        "Hired Claw" => &standard_family_g_v1::HIRED_CLAW_TRIGGERS,
        #[cfg(feature = "standard-magezero-fixtures")]
        "Extraction Specialist" => &standard_family_g_v1::EXTRACTION_SPECIALIST_TRIGGERS,
        #[cfg(feature = "standard-magezero-fixtures")]
        "Hullbreaker Horror" => &standard_family_g_v1::HULLBREAKER_HORROR_TRIGGERS,
        name => crate::standard_cards_v1::triggers_for(name),
    }
}

/// Definition-owned target specification for the pool's triggered abilities.
pub fn trigger_target_spec(card_def: u16) -> TargetSpec {
    let Some(card) = crate::card_def::CARD_DEFS.get(card_def as usize) else {
        return TargetSpec::None;
    };
    match card.name {
        "Thousand-Year Storm" => TargetSpec::None,
        "Sphinx's Tutelage" => TargetSpec::TargetOpponent,
        "Zimone, Paradox Sculptor" => TargetSpec::StandardV1(
            crate::standard_cards_v1::StandardTargetV1::UpToTwoControlledCreatures,
        ),
        "Extravagant Replication" => TargetSpec::AnotherControlledNonlandPermanent,
        "Drakuseth, Maw of Flames" => TargetSpec::StandardV1(
            crate::standard_cards_v1::StandardTargetV1::OneToThreeDistinctAnyTargetsV1,
        ),
        "Lagrella, the Magpie" => TargetSpec::UpToTwoOtherCreaturesDifferentControllers,
        "Halana and Alena, Partners" | "Ashroot Animist" => TargetSpec::AnotherControlledCreature,
        "Restless Bivouac" => TargetSpec::ControlledCreature,
        "Restless Cottage" => TargetSpec::UpToOneCardInGraveyards,
        "Restless Reef" => TargetSpec::AnyPlayer,
        "Restless Vinestalk" => TargetSpec::UpToOneOtherCreature,
        "Restless Ridgeline" => TargetSpec::AnotherAttackingCreature,
        "Celestial Armor" | "Embercleave" | "Needletooth Pack" => TargetSpec::ControlledCreature,
        "Sun-Blessed Healer" => TargetSpec::NonlandPermanentCardInOwnGraveyardManaValueAtMost(2),
        "Elvish Regrower" => TargetSpec::PermanentCardInOwnGraveyard,
        "Mischievous Pup" => TargetSpec::UpToOneOtherControlledPermanent,
        "Felidar Savior" => TargetSpec::UpToTwoOtherControlledCreatures,
        "Armasaur Guide" => TargetSpec::ControlledCreature,
        "Stromkirk Bloodthief" => crate::stromkirk_bloodthief_v1::target_spec(),
        "Vampire Soulcaller" => TargetSpec::CreatureCardInOwnGraveyard,
        "Affectionate Indrik" => TargetSpec::OpponentControlledCreature,
        "Ambush Wolf" => TargetSpec::UpToOneCardInGraveyards,
        "Balustrade Spy" => TargetSpec::AnyPlayer,
        "Lotleth Giant" | "Vengeful Bloodwitch" => TargetSpec::TargetOpponent,
        "Harrier Strix" => TargetSpec::AnyPermanent,
        "Bojuka Bog" | "Angel of Finality" => TargetSpec::AnyPlayer,
        "Bigfin Bouncer" | "Nova Hellkite" | "Tragic Banshee" | "Grappling Kraken" => {
            TargetSpec::OpponentControlledCreature
        }
        "Humbling Elder" => TargetSpec::OpponentControlledCreature,
        "Battlesong Berserker" => TargetSpec::ControlledCreature,
        "Meteor Golem" | "Banishing Light" => TargetSpec::OpponentNonlandPermanent,
        "Reclamation Sage" => TargetSpec::ArtifactOrEnchantmentPermanent,
        "Saiba Cryptomancer" | "Aloe Alchemist" | "Frenzied Goblin" => TargetSpec::Creature,
        "Spellstutter Sprite" => TargetSpec::SpellManaValueAtMostControlledSubtypes {
            first: Subtype::Faerie,
            second: Some(Subtype::FaerieAllCaps),
        },
        "Masked Vandal" | "Troublemaker Ouphe" => {
            TargetSpec::OpponentArtifactOrEnchantmentPermanent
        }
        "Vitu-Ghazi Inspector" => TargetSpec::Creature,
        #[cfg(feature = "standard-magezero-fixtures")]
        "Gatekeeper of Malakir" => TargetSpec::AnyPlayer,
        #[cfg(feature = "standard-magezero-fixtures")]
        "Deep-Cavern Bat" | "Hired Claw" => TargetSpec::TargetOpponent,
        #[cfg(feature = "standard-magezero-fixtures")]
        "Extraction Specialist" => TargetSpec::CreatureCardInOwnGraveyardManaValueAtMost(2),
        #[cfg(feature = "standard-magezero-fixtures")]
        "Floodpits Drowner" => TargetSpec::OpponentControlledCreature,
        #[cfg(feature = "standard-magezero-fixtures")]
        "Tishana's Tidebinder" => TargetSpec::UpToOneStackAbility,
        _ => TargetSpec::None,
    }
}

/// Per-trigger target specs for Standard cards whose triggers do not all
/// share one spec (`trigger_target_spec` is keyed by card name only).
fn standard_trigger_target_spec(name: &str, effect: &EffectOp) -> Option<TargetSpec> {
    if !cfg!(feature = "standard-magezero-fixtures") {
        return None;
    }
    match name {
        "Iridescent Vinelasher" | "Iridescent Vinelasher Offspring Token" => {
            Some(if *effect == iridescent_vinelasher_landfall_effect() {
                TargetSpec::TargetOpponent
            } else {
                TargetSpec::None
            })
        }
        "Pawpatch Recruit" | "Pawpatch Recruit Offspring Token" => Some(
            if matches!(
                effect,
                EffectOp::PutPlusOnePlusOneCounterOnTargetOtherThan { .. }
            ) {
                TargetSpec::AnotherControlledCreature
            } else {
                TargetSpec::None
            },
        ),
        "Manifold Mouse" | "Manifold Mouse Offspring Token" => {
            Some(if *effect == manifold_mouse_combat_effect() {
                TargetSpec::ControlledCreatureWithSubtype(crate::card_def::Subtype::Mouse)
            } else {
                TargetSpec::None
            })
        }
        "Quirion Beastcaller" => Some(
            if matches!(effect, EffectOp::DistributePlusOneCounters { .. }) {
                TargetSpec::CounterDistribution
            } else {
                TargetSpec::None
            },
        ),
        "Graveyard Trespasser" => Some(match effect {
            EffectOp::ExileGraveyardTargetsDrainPerCreature { max_targets: 1 } => {
                TargetSpec::UpToOneCardInGraveyards
            }
            EffectOp::ExileGraveyardTargetsDrainPerCreature { max_targets: 2 } => {
                TargetSpec::UpToTwoCardsInGraveyards
            }
            _ => TargetSpec::None,
        }),
        "Yotian Frontliner" => Some(if *effect == yotian_frontliner_attack_effect() {
            TargetSpec::AnotherControlledCreature
        } else {
            TargetSpec::None
        }),
        "Brutal Cathar" => Some(if *effect == journey_to_nowhere_etb_effect() {
            TargetSpec::OpponentControlledCreature
        } else {
            TargetSpec::None
        }),
        _ => None,
    }
}

pub(crate) fn required_optional_additional_cost_for_trigger(
    card_def: u16,
    effect: &EffectOp,
) -> Option<OptionalAdditionalCostDef> {
    let card = crate::card_def::CARD_DEFS.get(card_def as usize)?;
    match card.name {
        "Troublemaker Ouphe" if *effect == troublemaker_ouphe_etb_effect() => {
            Some(OptionalAdditionalCostDef::Bargain)
        }
        "Vitu-Ghazi Inspector" if *effect == vitu_ghazi_inspector_etb_effect() => {
            Some(OptionalAdditionalCostDef::CollectEvidence {
                minimum_mana_value: 6,
            })
        }
        _ => None,
    }
}

/// Authenticates the finite set of effects a definition-owned trigger can
/// place on the stack, including Moon-Circuit Hacker's event-frozen branch.
pub(crate) fn source_bound_trigger_program_matches(template: &EffectOp, effect: &EffectOp) -> bool {
    if *template == crate::engine::tinybones_v72::trigger_recipe()
        && matches!(effect, EffectOp::TinybonesStashV72 { .. })
    {
        return true;
    }
    if crate::snack_wide_life_v59::custody::binding(effect).is_some() {
        return *template == crate::bloodthirsty_conqueror_v49::recipe();
    }
    if crate::bloodthirsty_conqueror_v49::custody::binding(effect).is_some() {
        return *template == crate::bloodthirsty_conqueror_v49::recipe();
    }
    if let Some((_, attack)) = crate::high_society_hunter_custody_v45::binding(effect) {
        return *template == crate::high_society_hunter_custody_v45::recipe(attack);
    }
    if template == effect {
        return true;
    }
    if *template == crate::stromkirk_bloodthief_v1::root()
        && crate::stromkirk_dispatch_v1::capture_of(effect).is_some()
    {
        return true;
    }
    match (template, effect) {
        (EffectOp::BindSphinxLoreV1, EffectOp::SphinxLoreV1 { .. }) => true,
        (EffectOp::BindGreatwurmCountersV1, EffectOp::GreatwurmCountersV1 { .. }) => true,
        (EffectOp::BindLathrilCombatTokensV1, EffectOp::LathrilCombatTokensV1 { .. }) => true,
        // The actual row validator authenticates this capture's complete
        // enclosing combat operation and original source incarnation.
        (
            EffectOp::IncubationFromCombatDamageV1 { amount: None },
            EffectOp::DrakeIncubationFromCaptureV1 { .. },
        ) => true,
        (EffectOp::BindAshrootAttackBoostV1, EffectOp::AshrootAttackBoostV1 { .. }) => true,
        (EffectOp::BindAshrootAttackBoostV1, EffectOp::AshrootBoostFromCaptureV2 { .. }) => true,
        (
            EffectOp::Conditional { cond, then, else_ },
            EffectOp::Conditional {
                cond: actual_cond,
                then: actual_then,
                else_: actual_else,
            },
        ) => {
            cond == actual_cond
                && source_bound_trigger_program_matches(then, actual_then)
                && source_bound_trigger_program_matches(else_, actual_else)
        }
        (
            EffectOp::BindTemporaryBoostToTriggerSource { power, toughness },
            EffectOp::BoostBoundObjectUntilEndOfTurn {
                power: actual_power,
                toughness: actual_toughness,
                ..
            },
        ) => power == actual_power && toughness == actual_toughness,
        (EffectOp::Sequence(template_steps), EffectOp::Sequence(actual_steps)) => {
            template_steps.len() == actual_steps.len()
                && template_steps
                    .iter()
                    .zip(actual_steps)
                    .all(|(template, actual)| {
                        source_bound_trigger_program_matches(template, actual)
                    })
        }
        (
            EffectOp::BindEntrantOutgrowsSourceThen { then },
            EffectOp::IfEntrantOutgrowsSourceThen {
                then: actual_then, ..
            },
        ) => source_bound_trigger_program_matches(then, actual_then),
        (EffectOp::BindOilCounterToTriggerSource, EffectOp::PutOilCounterOnBoundObject { .. }) => {
            true
        }
        (EffectOp::BindAleshaRaidReturn, EffectOp::AleshaRaidReturn { .. }) => true,
        (EffectOp::BindValkyriesCallDeathV1, EffectOp::ReturnValkyriesCallCreatureV1 { .. }) => {
            true
        }
        (
            EffectOp::BindPlusOnePlusOneCounterToTriggerSource,
            EffectOp::PutPlusOnePlusOneCounterOnBoundObject { .. },
        )
        | (
            EffectOp::BindPlusOnePlusOneCounterToTriggerEventObject,
            EffectOp::PutPlusOnePlusOneCounterOnTriggerEventObject { .. },
        )
        | (
            EffectOp::BindDoublePlusOneCountersToTriggerSource,
            EffectOp::DoublePlusOneCountersOnBoundObject { .. },
        )
        | (EffectOp::BindWarpExileToTriggerSource, EffectOp::WarpExileBoundObject { .. })
        | (EffectOp::BindIncubateToTriggerSpell, EffectOp::Incubate { .. })
        | (
            EffectOp::BindPlusOneCounterOnAnotherTargetToTriggerTarget,
            EffectOp::PutPlusOnePlusOneCounterOnTargetOtherThan { .. },
        )
        | (
            EffectOp::BindDamageOpponentEqualToSourceLastPower,
            EffectOp::DealDamage {
                target: TargetRef::Opponent,
                ..
            },
        ) => true,
        (
            EffectOp::BindConvokedCreatureCountToLookTop { count, max_taken },
            EffectOp::LookTopTakeCreaturesManaValueAtMostThenShuffle {
                count: actual_count,
                max_taken: actual_max_taken,
                ..
            },
        ) => count == actual_count && max_taken == actual_max_taken,
        (EffectOp::BindAuthorityEntryGainLifeV1, EffectOp::AuthorityEntryGainLifeV1 { .. }) => true,
        (EffectOp::BindArahboCatEntryV1, EffectOp::ArahboTokenFromCaptureV1 { .. }) => true,
        (EffectOp::BindFishingPoleUntapV39, EffectOp::FishingPoleUntapV39 { .. }) => true,
        (
            EffectOp::BindGarrukEtbDrawV1 | EffectOp::BindGarrukPowerEntryDrawV1,
            EffectOp::GarrukDrawFromCaptureV1 { .. },
        ) => true,
        (template, EffectOp::CerberusUntapV1 { .. })
            if *template == crate::slumbering_cerberus_v1::program_v1() =>
        {
            true
        }
        _ => crate::standard_cards_v1::template_matches(template, effect),
    }
}

pub fn trigger_effect_matches(card_def: u16, effect: &EffectOp) -> bool {
    if crate::effect::kaito_cunning_v75::definition(card_def)
        && matches!(effect, EffectOp::KaitoCunningV75 { kind: 3 | 4, .. })
    {
        return true;
    }
    if crate::effect::sphinx_lore_v1::definition(card_def) {
        return crate::effect::sphinx_lore_v1::recipe(effect);
    }
    if crate::effect::greatwurm_v1::definition(card_def) {
        return crate::effect::greatwurm_v1::recipe(effect);
    }
    if crate::effect::kykar_v1::definition(card_def) && crate::effect::kykar_v1::recipe(effect) {
        return true;
    }
    if crate::standard_creature_choices_v1::trigger_target_spec(card_def, effect).is_some() {
        return true;
    }
    let Some(card) = crate::card_def::CARD_DEFS.get(card_def as usize) else {
        return false;
    };
    if card.name == "Nine-Lives Familiar"
        && matches!(
            effect,
            EffectOp::BindNineLivesFamiliarReturnV1
                | EffectOp::ScheduleNineLivesFamiliarReturnV1 { .. }
                | EffectOp::ReturnNineLivesFamiliarV1 { .. }
        )
    {
        return true;
    }
    if card.name == "Valkyrie's Call"
        && matches!(
            effect,
            EffectOp::BindValkyriesCallDeathV1 | EffectOp::ReturnValkyriesCallCreatureV1 { .. }
        )
    {
        return true;
    }
    if card.name == "Lathril, Blade of the Elves"
        && matches!(
            effect,
            EffectOp::BindLathrilCombatTokensV1 | EffectOp::LathrilCombatTokensV1 { .. }
        )
    {
        return true;
    }
    if card.name == "Sphinx's Tutelage"
        && matches!(
            effect,
            EffectOp::BindSphinxsTutelageMillV1 | EffectOp::SphinxsTutelageMillV1 { .. }
        )
    {
        return true;
    }
    if card.name == "Niv-Mizzet, Visionary"
        && matches!(effect, EffectOp::NivMizzetVisionaryDrawV1 { .. })
    {
        return true;
    }
    if card.name == "Wardens of the Cycle"
        && wardens_of_the_cycle_modes()
            .iter()
            .any(|(_, branch)| branch == effect)
    {
        return true;
    }
    if card.name == "Apothecary Stomper"
        && apothecary_stomper_modes()
            .iter()
            .any(|(_, branch)| branch == effect)
    {
        return true;
    }
    if card.name == "Sylvan Scavenging"
        && sylvan_scavenging_modes()
            .iter()
            .any(|(_, branch)| branch == effect)
    {
        return true;
    }
    if card.name == "Moon-Circuit Hacker"
        && [false, true].into_iter().any(|entered| {
            moon_circuit_hacker_combat_effect_for_entered_this_turn(entered) == *effect
        })
    {
        return true;
    }
    #[cfg(feature = "standard-magezero-fixtures")]
    if card.name == "Quirion Beastcaller"
        && standard_family_g_v1::is_quirion_beastcaller_dies_effect(effect)
    {
        return true;
    }
    #[cfg(feature = "standard-magezero-fixtures")]
    if card.name == "Hullbreaker Horror"
        && standard_family_g_v1::hullbreaker_horror_modes()
            .iter()
            .any(|(_, branch)| branch == effect)
    {
        return true;
    }
    #[cfg(feature = "standard-magezero-fixtures")]
    if card.name == "Ertai Resurrected"
        && standard_legends_v1::ertai_modes()
            .iter()
            .any(|(_, branch)| branch == effect)
    {
        return true;
    }
    if matches!(
        (card.name, effect),
        (
            "Melira, the Living Cure",
            EffectOp::StandardLegendV1(
                crate::standard_legends_v1::LegendEffectV1::ReturnBoundPermanent(_)
            )
        ) | (
            "Lagrella, the Magpie",
            EffectOp::StandardLegendV1(
                crate::standard_legends_v1::LegendEffectV1::CountersOnReturnedPermanent(_)
            )
        )
    ) {
        return true;
    }
    if triggers_for(card_def)
        .iter()
        .any(|trigger| source_bound_trigger_program_matches(&(trigger.effect)(), effect))
    {
        return true;
    }

    if (card.name == "Burnout Bashtronaut" || crate::eternal_e9b_v1::starts_engines(card.name))
        && matches!(effect, EffectOp::IncreaseSpeed { .. })
    {
        return true;
    }
    if matches!(
        card.optional_additional_cost,
        Some(crate::card_def::OptionalAdditionalCostDef::Casualty(_))
    ) && matches!(effect, EffectOp::CopySpellSnapshot { .. })
    {
        return true;
    }
    if crate::effect::thousand_year_storm_v1::definition(card_def)
        && crate::effect::thousand_year_storm_v1::capture(effect).is_some()
    {
        return true;
    }
    if crate::eternal_cards_v1::replicate_cost(card.name).is_some()
        && crate::engine::own_spell_copy_snapshot(effect).is_some()
    {
        return true;
    }
    #[cfg(feature = "popular-202612-fixtures")]
    if crate::popular_w05_v1::academy_mode_spec(card.name, effect).is_some() {
        return true;
    }
    #[cfg(feature = "eternal-fixtures")]
    if crate::eternal_cards_v1::delayed_effect_matches(card.name, effect) {
        return true;
    }
    if card.name == "Weather the Storm" && matches!(effect, EffectOp::CreateStormCopies { .. }) {
        return true;
    }
    if crate::eternal_vintage_v1::initiative_granter(card.name)
        && (matches!(effect, EffectOp::ResolveInitiativeTrigger { .. })
            || (cfg!(feature = "eternal-fixtures")
                && crate::eternal_cards_v1::e3::dungeons::occurrences::is_bound(effect)))
    {
        return true;
    }
    triggers_for(card_def)
        .iter()
        .any(|definition| (definition.effect)() == *effect)
        || card.saga.as_ref().is_some_and(|saga| {
            saga.chapter_effects
                .iter()
                .any(|chapter_effect| chapter_effect() == *effect)
        })
}

pub fn target_spec_for_trigger(card_def: u16, effect: &EffectOp) -> Option<TargetSpec> {
    if crate::engine::tinybones_v72::definition(card_def) {
        return matches!(effect, EffectOp::TinybonesStashV72 { .. }).then_some(TargetSpec::None);
    }
    if crate::effect::thousand_year_storm_v1::definition(card_def) {
        return crate::effect::thousand_year_storm_v1::recipe(effect).then_some(TargetSpec::None);
    }
    if crate::effect::sphinx_lore_v1::definition(card_def) {
        return crate::effect::sphinx_lore_v1::recipe(effect)
            .then_some(crate::effect::sphinx_lore_v1::target_spec());
    }
    if crate::effect::kaito_cunning_v75::definition(card_def)
        && matches!(effect, EffectOp::KaitoCunningV75 { kind: 3 | 4, .. })
    {
        return Some(TargetSpec::None);
    }
    if crate::effect::greatwurm_v1::definition(card_def) {
        return crate::effect::greatwurm_v1::recipe(effect).then_some(TargetSpec::None);
    }
    if crate::effect::kykar_v1::definition(card_def) {
        return match effect {
            EffectOp::KykarChooseModeV1
            | EffectOp::KykarSpiritV1
            | EffectOp::KykarReturnV1 { .. } => Some(TargetSpec::None),
            EffectOp::KykarExileV1 => Some(TargetSpec::AnotherControlledCreature),
            _ => None,
        };
    }
    if crate::event::is_lathril_v1(card_def) {
        return matches!(
            effect,
            EffectOp::BindLathrilCombatTokensV1 | EffectOp::LathrilCombatTokensV1 { .. }
        )
        .then_some(TargetSpec::None);
    }
    if crate::event::is_sphinxs_tutelage_v1(card_def) {
        return matches!(
            effect,
            EffectOp::BindSphinxsTutelageMillV1 | EffectOp::SphinxsTutelageMillV1 { .. }
        )
        .then_some(TargetSpec::TargetOpponent);
    }
    if crate::card_def::CARD_DEFS
        .get(usize::from(card_def))
        .is_some_and(|card| card.name == "Nine-Lives Familiar")
    {
        return matches!(
            effect,
            EffectOp::ScheduleNineLivesFamiliarReturnV1 { .. }
                | EffectOp::ReturnNineLivesFamiliarV1 { .. }
        )
        .then_some(TargetSpec::None);
    }
    if crate::card_def::CARD_DEFS
        .get(usize::from(card_def))
        .is_some_and(|card| card.name == "Valkyrie's Call")
    {
        return matches!(effect, EffectOp::ReturnValkyriesCallCreatureV1 { .. })
            .then_some(TargetSpec::None);
    }
    if crate::card_def::CARD_DEFS
        .get(usize::from(card_def))
        .is_some_and(|card| card.name == "Alesha, Who Laughs at Fate")
    {
        return match effect {
            EffectOp::AleshaRaidReturn { .. } => Some(
                crate::card_def::TargetSpec::CreatureCardInOwnGraveyardManaValueAtMostSourcePower,
            ),
            EffectOp::BindPlusOnePlusOneCounterToTriggerSource
            | EffectOp::PutPlusOnePlusOneCounterOnBoundObject { .. } => Some(TargetSpec::None),
            _ => None,
        };
    }
    if crate::snack_wide_life_v59::custody::binding(effect).is_some() {
        return crate::bloodthirsty_conqueror_v49::owns_definition(card_def)
            .then_some(TargetSpec::None);
    }
    if crate::bloodthirsty_conqueror_v49::custody::binding(effect).is_some() {
        return crate::bloodthirsty_conqueror_v49::owns_definition(card_def)
            .then_some(TargetSpec::None);
    }
    if matches!(
        effect,
        EffectOp::FiendishPandaCounterFromCaptureV1 { .. }
            | EffectOp::FiendishPandaReturnFromCaptureV1 { .. }
    ) {
        return crate::fiendish_panda_v1::target_spec(card_def, effect);
    }
    if crate::high_society_hunter_custody_v45::binding(effect).is_some() {
        return crate::high_society_hunter_v1::owns_definition(card_def)
            .then_some(TargetSpec::None);
    }
    if crate::high_society_hunter_v1::owns_definition(card_def)
        && (*effect == crate::high_society_hunter_v1::attack_program()
            || *effect == crate::high_society_hunter_v1::death_program())
    {
        return Some(TargetSpec::None);
    }
    if crate::faebloom_trick_v43::capture_of(effect).is_some() {
        return crate::faebloom_trick_v43::selected_definition(card_def)
            .then_some(TargetSpec::OpponentControlledCreature);
    }

    if matches!(effect, EffectOp::FishingPoleUntapV39 { .. }) {
        return crate::fishing_pole_v39::selected_definition(card_def).then_some(TargetSpec::None);
    }
    if matches!(effect, EffectOp::ArahboTokenFromCaptureV1 { .. }) {
        return crate::arahbo_v1::selected_definition(card_def).then_some(TargetSpec::None);
    }
    if matches!(effect, EffectOp::GarrukDrawFromCaptureV1 { .. }) {
        return crate::garruks_uprising_v1::selected_definition(card_def)
            .then_some(TargetSpec::None);
    }
    if matches!(effect, EffectOp::WildwoodCounterFromReceiptV1 { .. }) {
        return crate::wildwood_capture_v1::owns_definition(card_def).then_some(TargetSpec::None);
    }
    if let Some(spec) = crate::standard_creature_choices_v1::trigger_target_spec(card_def, effect) {
        return Some(spec);
    }
    // The monarch end-step draw trigger is engine-owned like Initiative's
    // Undercity trigger, but (unlike Avenging Hunter's fixed Initiative
    // source) its source is never one fixed card: Azure Fleet Admiral's ETB
    // grants it, but a later combat-damage transfer (`engine::
    // deal_combat_damage`) can rebind `EngineState::monarch_source` to
    // whichever creature's controller took the crown next. So this bypasses
    // the per-card `trigger_effect_matches`/`trigger_target_spec` dispatch
    // entirely rather than name-gating on one card the way the "Avenging
    // Hunter" branch below does -- the trigger never targets, regardless of
    // `card_def`.
    if matches!(effect, EffectOp::ResolveMonarchTrigger { .. }) {
        return Some(TargetSpec::None);
    }
    // Reflection of Kiki-Jiki's delayed "sacrifice it" trigger belongs to
    // whatever token it copied; `engine` checks that exact incarnation.
    #[cfg(feature = "standard-magezero-fixtures")]
    if matches!(
        effect,
        EffectOp::StandardV1(
            crate::standard_cards_v1::StandardOpV1::SacrificeSourceAtEndStep
                | crate::standard_cards_v1::StandardOpV1::SacrificeBoundAtEndStep { .. }
        )
    ) {
        return Some(TargetSpec::None);
    }
    if !trigger_effect_matches(card_def, effect) {
        return None;
    }
    // Warp's delayed exile never targets, whatever its card's other
    // triggers do.
    if matches!(effect, EffectOp::WarpExileBoundObject { .. }) {
        return Some(TargetSpec::None);
    }
    let card = crate::card_def::CARD_DEFS.get(card_def as usize)?;
    if card.name == "Essence Channeler" {
        return Some(
            if matches!(
                effect,
                EffectOp::CreatureUpgrade(
                    crate::standard_creatures_v1::CreatureEffectV1::EssenceTransferCounters
                )
            ) {
                TargetSpec::ControlledCreature
            } else {
                TargetSpec::None
            },
        );
    }
    if matches!(
        effect,
        EffectOp::StandardLegendV1(
            crate::standard_legends_v1::LegendEffectV1::ReturnBoundPermanent(_)
                | crate::standard_legends_v1::LegendEffectV1::CountersOnReturnedPermanent(_)
        )
    ) {
        return Some(TargetSpec::None);
    }
    #[cfg(feature = "standard-magezero-fixtures")]
    if card.name == "Ertai Resurrected" {
        return Some(
            standard_legends_v1::ertai_modes()
                .iter()
                .find(|(_, branch)| branch == effect)
                .map_or(TargetSpec::None, |(spec, _)| *spec),
        );
    }
    if card.name == "Apothecary Stomper" {
        return Some(
            apothecary_stomper_modes()
                .iter()
                .find(|(_, branch)| branch == effect)
                .map_or(TargetSpec::None, |(spec, _)| *spec),
        );
    }
    #[cfg(feature = "standard-magezero-fixtures")]
    if card.name == "Hullbreaker Horror" {
        return Some(
            standard_family_g_v1::hullbreaker_horror_modes()
                .iter()
                .find(|(_, branch)| branch == effect)
                .map_or(TargetSpec::None, |(spec, _)| *spec),
        );
    }
    if card.name == "Sylvan Scavenging" {
        return Some(
            sylvan_scavenging_modes()
                .iter()
                .find(|(_, branch)| branch == effect)
                .map_or(TargetSpec::None, |(spec, _)| *spec),
        );
    }
    Some(
        if let Some(spec) = standard_trigger_target_spec(card.name, effect) {
            spec
        } else if card.name == "Soul-Shackled Zombie" && *effect == soul_shackled_zombie_effect() {
            TargetSpec::UpToTwoCardsInSingleGraveyard
        } else if card.name == "Gorehorn Raider" && *effect == gorehorn_raider_effect() {
            TargetSpec::AnyTarget
        } else if card.name == "Mesmeric Fiend" && *effect == mesmeric_fiend_exile_effect() {
            TargetSpec::TargetOpponent
        } else if card.name == "Journey to Nowhere" && *effect == journey_to_nowhere_etb_effect() {
            TargetSpec::Creature
        } else if cfg!(feature = "eternal-fixtures")
            && (crate::eternal_vintage_v1::initiative_granter(card.name)
                || card.name == crate::eternal_cards_v1::e3::dungeons::ACERERAK)
            && crate::eternal_cards_v1::e3::dungeons::occurrences::is_bound(effect)
        {
            crate::eternal_cards_v1::e3::dungeons::trigger_target_spec(effect)
        } else if let Some(spec) = crate::standard_cards_v1::trigger_target_spec(card.name, effect)
        {
            spec
        } else if crate::eternal_vintage_v1::initiative_granter(card.name) {
            match effect {
                EffectOp::ResolveInitiativeTrigger { binding } => match binding.kind {
                    InitiativeTriggerKindV1::UndercityRoom(UndercityRoomV1::Forge)
                    | InitiativeTriggerKindV1::UndercityRoom(UndercityRoomV1::Arena) => {
                        TargetSpec::Creature
                    }
                    InitiativeTriggerKindV1::UndercityRoom(UndercityRoomV1::Trap) => {
                        TargetSpec::AnyPlayer
                    }
                    _ => TargetSpec::None,
                },

                _ => trigger_target_spec(card_def),
            }
        } else {
            trigger_target_spec(card_def)
        },
    )
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct PendingTrigger {
    pub controller: PlayerId,
    pub source: ObjectId,
    pub effect: EffectOp,
    /// True iff this is a Madness triggered-ability offer (`engine::
    /// apply_discard`'s Madness branch), not one of this module's
    /// card-def-matched triggers (`triggers_for`). Threaded through the
    /// same APNAP grouping/`Decision::OrderTriggers` machinery as any other
    /// trigger (603.3b makes no distinction), but `effect` is a meaningless
    /// placeholder (`EffectOp::Sequence(vec![])`) for one of these --
    /// `engine::push_trigger_onto_stack` reads this flag to leave the
    /// resulting `StackItem`'s `inline_effect` as `None` and set its own
    /// `madness_offer` instead (see that field's doc). Always `false` for a
    /// real `triggers_for`-matched trigger.
    pub is_madness_offer: bool,
    /// True iff this trigger's own `source` is the object that just
    /// resolved from a kicked cast (`engine::EngineState::
    /// pending_kicked_source`, consumed by `collect_and_process`) -- Goblin
    /// Bushwhacker's ETB trigger reads this via `engine::
    /// push_trigger_onto_stack` copying it onto the trigger's own
    /// `state::StackItem::kicked`, then `effect::ExecCtx::kicked` at
    /// resolution. `false` for every other trigger.
    pub kicked: bool,
    /// Definition-owned target shape selected while this trigger is put on
    /// the stack. Existing untargeted triggers retain `None`.
    #[serde(default)]
    pub target_spec: TargetSpec,
    /// Target prefix chosen while placing this trigger on the stack.
    #[serde(default)]
    pub targets: Vec<Target>,
    /// Exact target-incarnation contracts parallel to `targets`.
    #[serde(default)]
    pub target_contracts: Vec<StackTargetContractV4>,
    /// True after the trigger's simultaneous-controller group has either
    /// been ordered by its controller or proven singleton.
    #[serde(default)]
    pub placement_ordered: bool,
    /// Exact historical source incarnation captured when the trigger was
    /// created. This lets independent and linked abilities remain valid
    /// across later zone changes of the same physical card.
    #[serde(default)]
    pub source_contract: Option<AbilitySourceContractV4>,
    /// Exact source incarnation that granted this trigger, either attached
    /// Equipment or the host's own earlier upgrading activation.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub granted_by: Option<AbilitySourceContractV4>,
    /// Exact cast-scoped optional additional cost inherited by this ETB.
    /// This is absent for every trigger without an intervening-if cost gate.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub optional_additional_cost_paid: Option<OptionalAdditionalCostDef>,
    /// Historical physical-card payment provenance copied from the producing
    /// spell's stack incarnation.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub paid_cost_refs: Vec<PaidCostRefV4>,
}

pub(crate) fn creature_dies_to_state_based_actions(
    toughness: i32,
    marked_damage: i64,
    deathtouch_damage: bool,
    indestructible: bool,
) -> bool {
    toughness <= 0
        || ((marked_damage >= i64::from(toughness) || (marked_damage > 0 && deathtouch_damage))
            && !indestructible)
}

/// Runs state-based actions to a fixed point: repeat the full SBA sweep
/// until one pass makes no change (704.3).
pub fn sba_fixed_point(state: &mut GameState) {
    if crate::graveyard_order_v1::owns_operation(state) {
        crate::graveyard_order_v1::state_based_actions(state);
        return;
    }
    sba_fixed_point_with_protected_triggers(state, &[]);
}

pub(crate) fn saga_final_chapter_is_pending(
    state: &GameState,
    source: ObjectId,
    source_zone_change_count: u32,
    final_effect: &EffectOp,
    protected_triggers: &[PendingTrigger],
) -> bool {
    let matches_pending = |pending: &PendingTrigger| {
        pending.source == source
            && pending.effect == *final_effect
            && pending
                .source_contract
                .is_some_and(|contract| contract.zone_change_count == source_zone_change_count)
    };
    protected_triggers.iter().any(matches_pending)
        || state.engine.pending_triggers.iter().any(matches_pending)
        || state.stack.iter().any(|item| {
            item.source == source
                && item.kind == crate::state::StackItemKind::TriggeredAbility
                && item.inline_effect.as_ref() == Some(final_effect)
                && item
                    .v4
                    .ability_source_contract
                    .is_some_and(|contract| contract.zone_change_count == source_zone_change_count)
        })
        || state.engine.event_log.iter().any(|event| {
            matches!(
                event,
                CommittedEvent::SagaChapter {
                    source: event_source,
                    source_zone_change_count: event_generation,
                    chapter,
                    ..
                } if *event_source == source
                    && *event_generation == source_zone_change_count
                    && usize::from(*chapter)
                        == crate::card_def::CARD_DEFS[state.objects.get(source).card_def as usize]
                            .saga
                            .as_ref()
                            .map_or(0, |saga| saga.chapter_effects.len())
            )
        })
}

/// Whether the Saga `saga` still has its chapter abilities. 715.3c puts the
/// precombat main phase's lore counter only on "each Saga they control with
/// one or more chapter abilities", and 715.4 and 704.5s sacrifice only "a
/// Saga permanent with one or more chapter abilities"; the entry counter of
/// 715.3a is the Saga's own intrinsic ability. A Saga whose abilities were
/// removed (Dress Down on Summon: Bahamut, a Saga creature; Harbinger of the
/// Seas or a moon on Urza's Saga) has none. In the eternal build that is
/// `printed_abilities_active`; the Pauper, FDN and Standard builds keep their
/// earlier behavior, so the check is true there.
pub(crate) fn saga_has_chapter_abilities(state: &GameState, saga: ObjectId) -> bool {
    !cfg!(feature = "eternal-fixtures")
        || crate::continuous_characteristics_v1::printed_abilities_active(state, saga)
}

/// `CARD_DEFS[i].is_token`, packed densely so the per-SBA-pass token sweep
/// over every object does not stride through full `CardDef` entries.
fn token_card_defs() -> &'static [bool] {
    static TABLE: std::sync::OnceLock<Box<[bool]>> = std::sync::OnceLock::new();
    TABLE.get_or_init(|| {
        crate::card_def::CARD_DEFS
            .iter()
            .map(|card| card.is_token)
            .collect()
    })
}

/// Whether `id` is an Aura (or Bestow Aura) whose SBA handling belongs to
/// CR 704.5m (`invalid_sba_aura`) or CR 702.103e (`unattach_illegal_bestow`),
/// rather than CR 704.5n/704.5p Equipment / non-Aura detachment.
fn is_sba_aura_object(state: &GameState, id: ObjectId, live: &crate::state::GameObject) -> bool {
    let Some(definition) = crate::card_def::CARD_DEFS.get(usize::from(live.card_def)) else {
        return false;
    };
    if definition.attachment.is_some()
        || definition.bestow.is_some()
        || crate::standard_cards_v1::is_aura(definition)
        || crate::engine::has_effective_subtype(state, id, crate::card_def::Subtype::Aura)
    {
        return true;
    }
    #[cfg(feature = "eternal-fixtures")]
    if crate::eternal_cube_c5c_v1::is_necromancy_aura(state, id)
        || crate::eternal_legacy_e7a_v1::aura_waiting(state, id)
        || crate::eternal_sideboard_s1f_v1::invalid_player_aura(state, id).is_some()
    {
        return true;
    }
    false
}

/// CR 704.5n / 704.5p / 301.5c / 702.16c: whether an attached non-Aura
/// battlefield permanent must become unattached as a state-based action.
fn non_aura_attachment_illegal_for_sba(
    state: &GameState,
    id: ObjectId,
    live: &crate::state::GameObject,
    link: crate::state::ObjectLinkV4,
) -> bool {
    if live.zone != Zone::Battlefield || is_sba_aura_object(state, id, live) {
        return false;
    }
    if link.object == id
        || !crate::engine::has_effective_subtype(state, id, crate::card_def::Subtype::Equipment)
        || crate::engine::object_has_type(state, id, crate::card_def::CardType::Creature)
    {
        return true;
    }
    let host_valid = state.objects.try_get(link.object).is_some_and(|host| {
        host.zone == Zone::Battlefield
            && host.zone_change_count == link.zone_change_count
            && host.attachments.contains(&id)
    });
    if !host_valid
        || !crate::engine::object_has_type(state, link.object, crate::card_def::CardType::Creature)
        || crate::progenitus_v1::attachment_forbidden(state, id, link.object)
        || crate::controlled_creature_grants_v1::protects_from_colors(
            state,
            link.object,
            crate::engine::object_color_mask(state, id),
        )
    {
        return true;
    }
    #[cfg(feature = "eternal-fixtures")]
    if crate::eternal_pauper_e6b_v1::protection_removes_attachment(state, id, link.object) {
        return true;
    }
    false
}

/// Returns any attached non-Aura battlefield permanent that violates CR 704.5n /
/// 704.5p at a quiescent decision boundary (e.g. a forged snapshot).
pub(crate) fn illegal_non_aura_attachment(state: &GameState) -> Option<ObjectId> {
    state.objects.iter().find_map(|(id, live)| {
        let link = live.v4.attached_to?;
        non_aura_attachment_illegal_for_sba(state, id, live, link).then_some(id)
    })
}

/// CR 704.5n / 704.5p / 702.16c: unattach every attached non-Aura permanent on
/// the battlefield that lacks `Subtype::Equipment`, is a creature, or is
/// attached to itself or an illegal/protected host.
fn unattach_illegal_non_aura_attachments(state: &mut GameState) -> bool {
    let detach: Vec<(ObjectId, crate::state::ObjectLinkV4)> = state
        .objects
        .iter()
        .filter_map(|(id, live)| {
            let link = live.v4.attached_to?;
            non_aura_attachment_illegal_for_sba(state, id, live, link).then_some((id, link))
        })
        .collect();
    for &(id, link) in &detach {
        if state.objects.try_get(link.object).is_some() {
            state
                .objects
                .get_mut(link.object)
                .attachments
                .retain(|attachment| *attachment != id);
        }
        state.objects.get_mut(id).v4.attached_to = None;
    }
    !detach.is_empty()
}

/// 704.5m moves an unattached or illegally attached Aura to its owner's
/// graveyard. Both directions of the attachment must name the same incarnation.
/// A face-down permanent has no subtypes (708.2a), so it is no Aura, whatever
/// is printed on the card (#1716).
pub(crate) fn invalid_sba_aura(
    state: &GameState,
    id: ObjectId,
    aura: &crate::state::GameObject,
) -> bool {
    if aura.zone != Zone::Battlefield || aura.v4.face_down_v1.is_some() {
        return false;
    }
    // Overencumbered enchants a player (eternal wave S1f).
    #[cfg(feature = "eternal-fixtures")]
    if let Some(invalid) = crate::eternal_sideboard_s1f_v1::invalid_player_aura(state, id) {
        return invalid;
    }
    // Necromancy, once it has become an Aura (Vintage Cube wave C5c).
    #[cfg(feature = "eternal-fixtures")]
    if let Some(invalid) = crate::eternal_cube_c5c_v1::invalid_necromancy_aura(state, id) {
        return invalid;
    }
    let definition = &crate::card_def::CARD_DEFS[aura.card_def as usize];
    if aura.v4.attached_to.is_some_and(|link| {
        crate::progenitus_v1::attachment_forbidden(state, id, link.object)
            || crate::controlled_creature_grants_v1::protects_from_colors(
                state,
                link.object,
                crate::engine::object_color_mask(state, id),
            )
    }) && (definition.attachment.is_some() || crate::standard_cards_v1::is_aura(definition))
    {
        return true;
    }
    #[cfg(feature = "eternal-fixtures")]
    if aura.v4.attached_to.is_some_and(|link| {
        crate::eternal_pauper_e6b_v1::protection_removes_attachment(state, id, link.object)
    }) && (definition.attachment.is_some() || crate::standard_cards_v1::is_aura(definition))
    {
        return true;
    }
    // Animate Dead enchants a creature card in a graveyard until
    // its entry trigger returns the card.
    if cfg!(feature = "eternal-fixtures") && crate::eternal_legacy_e7a_v1::aura_waiting(state, id) {
        return false;
    }
    if crate::standard_cards_v1::is_aura(definition) {
        // This module's Auras: the enchant restriction includes
        // control ("enchant creature you control").
        let valid = aura.v4.attached_to.is_some_and(|link| {
            state.objects.try_get(link.object).is_some_and(|host| {
                host.zone_change_count == link.zone_change_count && host.attachments.contains(&id)
            }) && crate::standard_cards_v1::aura_host_legal(
                definition,
                aura.controller,
                link.object,
                state,
            ) == Some(true)
        });
        return !valid;
    }
    let Some(attachment) = definition.attachment else {
        return false;
    };
    let valid = aura.v4.attached_to.is_some_and(|link| {
        state.objects.try_get(link.object).is_some_and(|host| {
            host.zone == Zone::Battlefield
                && host.zone_change_count == link.zone_change_count
                && attachment.host_matches(state, link.object)
                && host.attachments.contains(&id)
        })
    });
    !valid
}

// A replacement choice leaves the affected permanent on the battlefield, and so
// does a question from a card that an earlier departure of the sweep returns.
// Stop before reporting a departure or starting another sweep. The linked
// operation will replay this checkpoint once the player answers.
fn sba_departure_suspended(state: &GameState) -> bool {
    cfg!(feature = "eternal-fixtures")
        && crate::linked_aura_operation_v1::entry_checkpoint_in_flight_v1(state)
}

/// 704.5a: a player with 0 or less life loses. 704.5b: a player who attempted to
/// draw from an empty library loses. 704.5c: a player with ten or more poison
/// counters loses. Returns whether someone does, or nothing at the step limit.
fn mark_losing_players(state: &mut GameState, protected_players: [bool; 2]) -> Option<bool> {
    let mut lost = false;
    for p in [PlayerId::P0, PlayerId::P1] {
        let ps = &state.players[p.index()];
        if !protected_players[p.index()]
            && !ps.has_lost
            && (ps.life <= 0 || ps.drew_from_empty || ps.poison_counters.0 >= 10)
        {
            if !crate::step_bound_v1::allow_natural_terminal_v1(state) {
                return None;
            }
            state.players[p.index()].has_lost = true;
            lost = true;
        }
    }
    Some(lost)
}

fn sba_fixed_point_with_protected_triggers(
    state: &mut GameState,
    protected_triggers: &[PendingTrigger],
) -> bool {
    let mut any_changed = false;
    loop {
        // Every sweep counts against the driver call's step budget
        // (`step_bound_v1`): a sweep that keeps reporting a change halts
        // there instead of spinning.
        if crate::step_bound_v1::inner_pass(state).is_err() {
            return any_changed;
        }
        // Refuse the entire sweep before legend/death/detachment mutations.
        if crate::engine::halt_on_invalid_battlefield_pt(state) {
            return any_changed;
        }
        #[cfg(feature = "standard-magezero-fixtures")]
        {
            crate::standard_cards_v1::refresh_aegis_copies(state);
            if crate::engine::halt_on_invalid_battlefield_pt(state) {
                return any_changed;
            }
        }
        let protected_players = crate::game_outcome_protection_v1::protected_players(state);
        let protected_draws_consumed =
            crate::game_outcome_protection_v1::consume_protected_empty_draws(
                state,
                protected_players,
            );
        if crate::legend_rule_v1::stage(state, protected_triggers) {
            return true;
        }
        #[cfg(feature = "standard-magezero-fixtures")]
        {
            crate::standard_keywords_v1::start_your_engines(state);
            crate::standard_keywords_v1::sync_day_night(state);
        }
        let mut changed = protected_draws_consumed;
        changed |= crate::eternal_cards_v1::e3::dungeons::occurrences::complete_ready(
            state,
            protected_triggers,
        );
        if crate::step_bound_v1::work_exceeded_v1(state) {
            return true;
        }
        #[cfg(test)]
        crate::step_bound_v1::late_writes_v1::note_if_crossed(state, "post-dungeon death scan");

        // 704.5g: a creature with toughness 0 or less is put into its
        // owner's graveyard. 704.5h: a creature with lethal damage marked
        // is destroyed.
        let mut dying = Vec::new();
        for (id, obj) in state.objects.iter() {
            if obj.zone != Zone::Battlefield {
                continue;
            }
            if crate::planeswalker_v1::zero_loyalty(state, id) {
                dying.push(id);
                continue;
            }
            if !crate::engine::object_has_type(state, id, crate::card_def::CardType::Creature) {
                continue;
            }
            let Ok((_, toughness)) = crate::engine::checked_effective_pt(state, id) else {
                state.engine.halted = Some((
                    crate::engine::UnsupportedMechanic::InvalidEffectContinuation,
                    id,
                ));
                return any_changed;
            };
            let indestructible = crate::engine::has_effective_keyword(
                state,
                id,
                crate::card_def::Keywords::INDESTRUCTIBLE,
            );
            // 704.5g is a put-into-graveyard action and ignores
            // indestructible. 704.5h destroys for lethal damage, so
            // indestructible prevents only that branch.
            if creature_dies_to_state_based_actions(
                toughness,
                i64::from(obj.damage),
                obj.v4.deathtouch_damage,
                indestructible,
            ) {
                dying.push(id);
            }
        }
        // Regeneration (eternal wave E7b): a creature destroyed by lethal
        // damage regenerates instead when it has a shield.
        #[cfg(feature = "eternal-fixtures")]
        if !dying.is_empty() {
            let before = dying.len();
            if crate::effect::retain_unregenerated_v1(&mut dying, |id| {
                crate::eternal_vintage_e7b_v1::statics::regenerate_from_damage(state, id)
            })
            .is_err()
            {
                return true;
            }
            changed |= dying.len() != before;
        }
        let ordered_graveyard = crate::graveyard_order_v1::enabled(state);
        if ordered_graveyard {
            // All moves already required by this pass are simultaneous.
            // An Aura made illegal by these deaths belongs to a later pass.
            dying.extend(
                state
                    .objects
                    .iter()
                    .filter_map(|(id, aura)| invalid_sba_aura(state, id, aura).then_some(id)),
            );
            dying.sort_unstable();
            dying.dedup();
        }
        // A loss and the deaths of one pass are one event (704.3). A Meddling Mage
        // that a death returns must know of the loss: it then asks for no name.
        if crate::eternal_sideboard_s1b_v1::meddling_mage_entry::held_in_exile(state) {
            let Some(lost) = mark_losing_players(state, protected_players) else {
                return any_changed || changed;
            };
            changed |= lost;
        }
        if !dying.is_empty() {
            crate::equipment_damage_source_v4::before_protected_departures(
                state,
                &dying,
                protected_triggers,
            );
            if crate::step_bound_v1::work_exceeded_v1(state) {
                return true;
            }
            #[cfg(test)]
            crate::step_bound_v1::late_writes_v1::note_if_crossed(state, "equipment death batch");
            crate::event::commit_sba_death_batch_v1(state, dying, protected_triggers);
            // A departure may be the crossing: the sweep stops there (no
            // counter, attachment, Role, Saga, loss or token step follows);
            // the enclosing boundary returns the terminal.
            if crate::step_bound_v1::work_exceeded_v1(state) {
                return true;
            }
            if (cfg!(feature = "eternal-fixtures") || crate::graveyard_order_v1::enabled(state))
                && state.engine.halted.is_some()
            {
                return any_changed;
            }
            if crate::graveyard_order_v1::paused(state) {
                return true;
            }
            if sba_departure_suspended(state) {
                return any_changed || changed;
            }
            changed = true;
        }

        // 704.5q: if a permanent has both a +1/+1 counter and a -1/-1 counter
        // on it, N +1/+1 and N -1/-1 counters are removed from it, where N is
        // the smaller of the number of +1/+1 and -1/-1 counters on it.
        // Run after lethal/zero-toughness departures so simultaneous deaths
        // preserve their exact counter LKI (704.8).
        #[cfg(feature = "eternal-fixtures")]
        {
            let cancelling: Vec<(ObjectId, i16)> = state
                .objects
                .iter()
                .filter_map(|(id, obj)| {
                    if obj.zone == Zone::Battlefield
                        && obj.counters.plus1_plus1 > 0
                        && obj.counters.minus1_minus1 > 0
                    {
                        i16::try_from(
                            obj.counters
                                .plus1_plus1
                                .min(i32::from(obj.counters.minus1_minus1)),
                        )
                        .ok()
                        .map(|cancel| (id, cancel))
                    } else {
                        None
                    }
                })
                .collect();
            for (id, cancel) in cancelling {
                let counters = &mut state.objects.get_mut(id).counters;
                counters.plus1_plus1 -= i32::from(cancel);
                counters.minus1_minus1 -= cancel;
                changed = true;
            }
        }

        changed |= crate::controlled_creature_grants_v1::detach_illegal_nonauras(state);
        #[cfg(feature = "eternal-fixtures")]
        {
            // Bestow Auras detach back into creatures when their host ceases to
            // be a legal creature (CR 702.103e, Vintage Cube wave C8b).
            changed |= crate::eternal_cube_c8b_v1::unattach_illegal_bestow(state);
        }
        // CR 704.5n / 704.5p / 702.16c: detach any attached non-Aura permanent
        // that lacks Equipment, is a creature, or is attached to itself or an
        // illegal/protected host.
        changed |= unattach_illegal_non_aura_attachments(state);
        if crate::step_bound_v1::work_exceeded_v1(state) {
            return true;
        }
        if !ordered_graveyard {
            let invalid_auras = state
                .objects
                .iter()
                .filter_map(|(id, aura)| invalid_sba_aura(state, id, aura).then_some(id))
                .collect::<Vec<_>>();
            for id in invalid_auras {
                crate::event::commit(
                    state,
                    crate::event::ProposedEvent::zone_change(id, Zone::Graveyard),
                );
                if sba_departure_suspended(state) {
                    return any_changed || changed;
                }
                changed = true;
                if crate::step_bound_v1::work_exceeded_v1(state) {
                    return true;
                }
                #[cfg(feature = "eternal-fixtures")]
                if crate::full_text_v1::donor_refusal_at(
                    state,
                    crate::full_text_v1::DonorCheckSiteV1::SbaBatch,
                )
                .is_some()
                {
                    return true;
                }
            }
        }

        // 704.5: one Role per controller may enchant a permanent. Keep the
        // newest timestamp, independently for each controller, at the SBA
        // checkpoint after the resolving effect has finished.
        let obsolete_roles = state
            .objects
            .iter()
            .filter_map(|(id, role)| {
                if role.zone != Zone::Battlefield
                    || !crate::card_def::CARD_DEFS[role.card_def as usize]
                        .subtypes
                        .contains(&crate::card_def::Subtype::Role)
                {
                    return None;
                }
                let host = role.v4.attached_to?;
                let timestamp = role.v4.layer_timestamp.unwrap_or(0);
                state
                    .objects
                    .iter()
                    .any(|(other_id, other)| {
                        other_id != id
                            && other.zone == Zone::Battlefield
                            && other.controller == role.controller
                            && other.v4.attached_to == Some(host)
                            && crate::card_def::CARD_DEFS[other.card_def as usize]
                                .subtypes
                                .contains(&crate::card_def::Subtype::Role)
                            && other.v4.layer_timestamp.unwrap_or(0) > timestamp
                    })
                    .then_some(id)
            })
            .collect::<Vec<_>>();
        for id in obsolete_roles {
            crate::event::commit(
                state,
                crate::event::ProposedEvent::zone_change(id, Zone::Graveyard),
            );
            if sba_departure_suspended(state) {
                return any_changed || changed;
            }
            changed = true;
            if crate::step_bound_v1::work_exceeded_v1(state) {
                return true;
            }
            #[cfg(feature = "eternal-fixtures")]
            if crate::full_text_v1::donor_refusal_at(
                state,
                crate::full_text_v1::DonorCheckSiteV1::SbaBatch,
            )
            .is_some()
            {
                return true;
            }
        }

        // 704.5s: after a Saga's final chapter ability leaves the stack, its
        // controller sacrifices it. The chapter trigger is protected across
        // the pre-placement SBA checkpoint by its exact source incarnation.
        // Only a Saga with one or more chapter abilities is sacrificed
        // (`saga_has_chapter_abilities`).
        let completed_sagas = state
            .objects
            .iter()
            .filter_map(|(id, object)| {
                if object.zone != Zone::Battlefield || object.v4.face_index != 0 {
                    return None;
                }
                let saga = crate::card_def::CARD_DEFS[object.card_def as usize]
                    .saga
                    .as_ref()?;
                if object.counters.lore < saga.chapter_effects.len() as i16
                    || !saga_has_chapter_abilities(state, id)
                {
                    return None;
                }
                let final_effect = (saga.chapter_effects.last().copied()?)();
                (!saga_final_chapter_is_pending(
                    state,
                    id,
                    object.zone_change_count,
                    &final_effect,
                    protected_triggers,
                ))
                .then_some(id)
            })
            .collect::<Vec<_>>();
        for id in completed_sagas {
            crate::event::commit(
                state,
                crate::event::ProposedEvent::zone_change(id, Zone::Graveyard),
            );
            if sba_departure_suspended(state) {
                return any_changed || changed;
            }
            changed = true;
            if crate::step_bound_v1::work_exceeded_v1(state) {
                return true;
            }
            #[cfg(feature = "eternal-fixtures")]
            if crate::full_text_v1::donor_refusal_at(
                state,
                crate::full_text_v1::DonorCheckSiteV1::SbaBatch,
            )
            .is_some()
            {
                return true;
            }
        }

        let Some(lost) = mark_losing_players(state, protected_players) else {
            return any_changed || changed;
        };
        changed |= lost;

        // 111.8/704.5d: a token in any zone other than the battlefield
        // ceases to exist -- most commonly a sacrificed/died Blood Token
        // ending up back in the graveyard's card-count for the rest of the
        // game, which it never does in a real game (root-caused against
        // the real v3 corpus: `kernel_gy` carrying a stray "Blood Token"
        // entry the trace's own graveyard snapshot never has, many turns
        // after the token was created and then activated/sacrificed).
        let token_defs = token_card_defs();
        let leaving: Vec<ObjectId> = state
            .objects
            .iter()
            .filter(|(id, obj)| {
                obj.zone != Zone::Battlefield
                    && (token_defs[obj.card_def as usize] || obj.v4.is_token)
                    // A phased-out token still exists (702.26).
                    && !(cfg!(feature = "eternal-fixtures")
                        && crate::eternal_e5a_v1::phasing::phased_out(state, *id))
            })
            .map(|(id, _)| id)
            .collect();
        for id in leaving {
            if crate::step_bound_v1::work_exceeded_v1(state) {
                return true;
            }
            if crate::event::cease_to_exist(state, id) {
                changed = true;
                #[cfg(feature = "eternal-fixtures")]
                if crate::full_text_v1::donor_refusal_at(
                    state,
                    crate::full_text_v1::DonorCheckSiteV1::SbaBatch,
                )
                .is_some()
                {
                    return true;
                }
            }
        }

        #[cfg(test)]
        {
            changed |= crate::step_bound_v1::injected_loop_v1(
                state,
                crate::step_bound_v1::InjectedLoopV1::SbaFixedPoint,
            );
        }
        any_changed |= changed;
        if !changed {
            break;
        }
    }
    any_changed
}

/// Matches the events already in `state.engine.event_log`, runs SBAs to a
/// fixed point, then matches any events created by those SBAs. Returns the
/// combined newly-triggered abilities in APNAP order (active player's
/// triggers first).
pub fn collect_and_process(state: &mut GameState) -> Vec<PendingTrigger> {
    collect_and_process_with_waiting(state, Vec::new())
}

/// Capture events at their current characteristics without checking SBAs or
/// placing abilities on the stack. A resolving instruction may cast several
/// spells; each cast must capture its triggers before the next one changes
/// spell counts, source membership, or other trigger conditions.
pub(crate) fn capture_triggers_without_sba(state: &mut GameState) -> Vec<PendingTrigger> {
    // A crossed interval captures nothing: no event or object scan.
    if crate::step_bound_v1::work_exceeded_v1(state) {
        return Vec::new();
    }
    crate::engine::refresh_face_down_lookers(state);
    let mut waiting = crate::wildwood_scourge_v1::take_captures(state);
    waiting.extend(crate::raid_entry_custody_v1::take_captures(state));
    match crate::life_gain_turn_v1::take_captures(state) {
        Ok(captures) => waiting.extend(captures),
        Err(source) => {
            state.engine.halted = Some((
                crate::engine::UnsupportedMechanic::InvalidFirstLifeGainHistory,
                source,
            ));
            return Vec::new();
        }
    }
    let events: Vec<CommittedEvent> = state.engine.event_log.drain(..).collect();
    // The resolution owner retains this marker until its final checkpoint.
    // Events are drained once, so keeping it through a partial capture cannot
    // duplicate any trigger.
    let kicked_source = state.engine.pending_kicked_source;
    #[cfg(feature = "standard-magezero-fixtures")]
    waiting.extend(crate::standard_keywords_v1::note_life_loss(state, &events));

    // Trigger conditions are evaluated at the moment their event happens,
    // before the following SBA check (603.2/704.3). In particular, an ETB
    // trigger must not disappear merely because its source dies during that
    // check, so match the pre-SBA batch while its sources still occupy the
    // zones from which their abilities function.
    let collected = triggers_from_events(state, &events, kicked_source);
    if crate::step_bound_v1::work_exceeded_v1(state) {
        return Vec::new();
    }
    #[cfg(feature = "eternal-fixtures")]
    crate::engine::refresh_staged_eternal_entry_v1(state);
    #[cfg(test)]
    crate::step_bound_v1::late_writes_v1::note_if_crossed(state, "partial collector tail");
    waiting.extend(collected);
    #[cfg(feature = "eternal-fixtures")]
    crate::eternal_cube_c6a_v1::clear_collected_exile_batches(state);
    waiting
}

/// `capture_triggers_without_sba` inside a resolution whose interpreter
/// holds `resolving` outside the public stack. The row is loaned back at the
/// position it returns to when the resolution suspends, so stack-identity
/// bookkeeping read during collection (a Commandeered spell's original
/// caster, a prepared copy's exile permission) sees the same stack as at a
/// suspended prompt. A row already on the stack is not loaned again.
pub(crate) fn capture_triggers_without_sba_owning(
    state: &mut GameState,
    resolving: &crate::state::StackItem,
) -> Vec<PendingTrigger> {
    if let Err(crossed) = crate::step_bound_v1::crossed_v1(state) {
        crossed.settle_at(state, resolving.source);
        return Vec::new();
    }
    if state.stack.iter().any(|row| row == resolving) {
        let captures = capture_triggers_without_sba(state);
        if let Err(crossed) = crate::step_bound_v1::crossed_v1(state) {
            crossed.settle_at(state, resolving.source);
            return Vec::new();
        }
        return captures;
    }
    let remaining_stack = state.stack.clone();
    let index = crate::engine::resolution_cast_v1::restore_index(state, resolving.v4.stack_item_id);
    state.stack.insert(index, resolving.clone());
    let captures = capture_triggers_without_sba(state);
    if let Err(crossed) = crate::step_bound_v1::crossed_v1(state) {
        state.stack = remaining_stack;
        crossed.settle_at(state, resolving.source);
        return Vec::new();
    }
    if state.stack.len() != remaining_stack.len() + 1
        || state.stack[index] != *resolving
        || state.stack[..index] != remaining_stack[..index]
        || state.stack[index + 1..] != remaining_stack[index..]
    {
        state.engine.halted.get_or_insert((
            crate::engine::UnsupportedMechanic::InvalidEffectContinuation,
            resolving.source,
        ));
        if let Some(position) = state.stack.iter().position(|row| row == resolving) {
            state.stack.remove(position);
        }
        return Vec::new();
    }
    state.stack.remove(index);
    captures
}

pub(crate) fn collect_and_process_with_waiting(
    state: &mut GameState,
    waiting: Vec<PendingTrigger>,
) -> Vec<PendingTrigger> {
    collect_and_process_with_sba_result_v1(state, waiting).0
}

/// Same complete checkpoint, also exposing whether its SBA pass acted. Cleanup
/// uses this native fact for CR 514.3a even when the action creates no trigger.
pub(crate) fn collect_and_process_with_sba_result_v1(
    state: &mut GameState,
    mut waiting: Vec<PendingTrigger>,
) -> (Vec<PendingTrigger>, bool, bool) {
    if crate::step_bound_v1::work_exceeded_v1(state)
        || state.pending_legend_rule_v1.is_some()
        || crate::engine::halt_on_invalid_battlefield_pt(state)
    {
        return (Vec::new(), false, false);
    }
    #[cfg(feature = "eternal-fixtures")]
    let dredge_deferred = crate::eternal_vintage_e7b_v1::dredge::deferring_captures(state);
    #[cfg(not(feature = "eternal-fixtures"))]
    let dredge_deferred = false;
    #[cfg(feature = "eternal-fixtures")]
    let eternal_checkpoint_hold = dredge_deferred || !waiting.is_empty();
    #[cfg(not(feature = "eternal-fixtures"))]
    let eternal_checkpoint_hold = false;
    #[cfg(feature = "eternal-fixtures")]
    if eternal_checkpoint_hold {
        crate::eternal_vintage_e7b_v1::dredge::stop_deferring(state);
        if !waiting.is_empty() {
            crate::eternal_vintage_e7b_v1::dredge::prepend_checkpoint_captures(
                state,
                std::mem::take(&mut waiting),
            );
        }
    }
    let pre_sba = capture_triggers_without_sba(state);
    // A crossing in the capture ends the checkpoint: no SBA sweep, second
    // capture or target scan; the caller leaves its queue as it stood.
    if crate::step_bound_v1::work_exceeded_v1(state) {
        return (Vec::new(), false, false);
    }
    // This checkpoint ends the resolving item's ownership of its kick marker.
    state.engine.pending_kicked_source = None;
    state.engine.battlemage_entry_v1.0 = None;
    if state.engine.halted.is_some() {
        #[cfg(feature = "eternal-fixtures")]
        if eternal_checkpoint_hold {
            let _ = crate::eternal_vintage_e7b_v1::dredge::take_captures(state);
        }
        return (Vec::new(), false, false);
    }
    if eternal_checkpoint_hold {
        #[cfg(feature = "eternal-fixtures")]
        waiting.extend(crate::eternal_vintage_e7b_v1::dredge::take_captures(state));
        if dredge_deferred {
            waiting.append(&mut state.engine.pending_triggers);
        }
    }
    waiting.extend(pre_sba);
    let mut new_triggers = waiting;

    // Conversely, SBAs can create new trigger events themselves. Lethal
    // combat damage, for example, moves Clockwork Percussionist to the
    // graveyard here; its dies trigger belongs to this same trigger-placement
    // checkpoint, not some later action. Match that second batch only after
    // the fixed point, then order both batches together under 603.3b.
    let sba_changed = sba_fixed_point_with_protected_triggers(state, &new_triggers);
    if state.engine.halted.is_some()
        || sba_departure_suspended(state)
        || state.pending_legend_rule_v1.is_some()
        || crate::step_bound_v1::work_exceeded_v1(state)
    {
        return (Vec::new(), sba_changed, !new_triggers.is_empty());
    }
    // SBA entry/replacement work can itself commit counters. Merge those
    // immediate captures before the same checkpoint's one APNAP ordering.
    new_triggers.extend(crate::wildwood_scourge_v1::take_captures(state));
    new_triggers.extend(crate::raid_entry_custody_v1::take_captures(state));
    let sba_events: Vec<CommittedEvent> = state.engine.event_log.drain(..).collect();
    #[cfg(feature = "standard-magezero-fixtures")]
    new_triggers.extend(crate::standard_keywords_v1::note_life_loss(
        state,
        &sba_events,
    ));
    #[cfg(feature = "eternal-fixtures")]
    if eternal_checkpoint_hold {
        crate::eternal_vintage_e7b_v1::dredge::store_checkpoint_captures(
            state,
            std::mem::take(&mut new_triggers),
        );
    }
    let post_sba = triggers_from_events(state, &sba_events, None);
    if crate::step_bound_v1::work_exceeded_v1(state) {
        return (Vec::new(), sba_changed, false);
    }
    #[cfg(feature = "eternal-fixtures")]
    crate::engine::refresh_staged_eternal_entry_v1(state);
    #[cfg(feature = "eternal-fixtures")]
    if eternal_checkpoint_hold {
        new_triggers = crate::eternal_vintage_e7b_v1::dredge::take_captures(state);
    }
    new_triggers.extend(post_sba);
    #[cfg(feature = "eternal-fixtures")]
    crate::eternal_cube_c6a_v1::clear_collected_exile_batches(state);
    if dredge_deferred {
        new_triggers.append(&mut state.engine.pending_triggers);
    }

    // 603.3d: a triggered ability requiring targets is removed from the
    // stack-placement queue when no complete legal target assignment exists.
    // This check belongs after the SBA fixed point, at the actual placement
    // checkpoint, rather than at the earlier event-matching snapshot. The
    // targets must be legal for the trigger's own source (protection,
    // "other than this"), the same set its target decision will offer.
    let triggered = !new_triggers.is_empty();
    let mut kept = Vec::with_capacity(new_triggers.len());
    for pending in new_triggers {
        // A drop receipt may be the crossing: no later trigger is visited,
        // checked or dropped, and placement keeps nothing.
        if crate::step_bound_v1::work_exceeded_v1(state) {
            break;
        }
        #[cfg(test)]
        crate::step_bound_v1::late_writes_v1::note_if_crossed(state, "trigger placement visit");
        if crate::engine::pending_trigger_targets_can_complete(&pending, state) {
            kept.push(pending);
            continue;
        }
        crate::banishing_light_v1::discard_without_targets(state, &pending);
        if crate::engine::stop_crossed_at_v1(state, pending.source) {
            break;
        }
        // Round 22: a crossing string arrives latched (the guard).
        use crate::step_bound_v1::is_err_latched_v1 as latched;
        let refused = latched(
            crate::faebloom_trick_v43::drop_unavailable(state, &pending),
            state,
        ) || crate::step_bound_v1::work_exceeded_v1(state)
            || latched(
                crate::stromkirk_dispatch_v1::unavailable(state, &pending),
                state,
            )
            || crate::step_bound_v1::work_exceeded_v1(state)
            || latched(
                crate::ashroot_dispatch_v2::unavailable(state, &pending),
                state,
            )
            || crate::step_bound_v1::work_exceeded_v1(state)
            || latched(
                crate::raid_entry_custody_v1::record_drop(state, &pending),
                state,
            )
            || crate::step_bound_v1::work_exceeded_v1(state)
            || latched(
                crate::fiendish_panda_v1::custody::unavailable(state, &pending),
                state,
            );
        // A drop row may be the crossing: it settles with the dropped
        // trigger's source (held here, outside the queue), and no later
        // trigger is visited.
        if crate::engine::stop_crossed_at_v1(state, pending.source) {
            break;
        }
        if refused {
            state.engine.halted = Some((
                crate::engine::UnsupportedMechanic::InvalidEffectContinuation,
                pending.source,
            ));
        }
    }
    let new_triggers = kept;
    if state.engine.halted.is_some() || crate::step_bound_v1::work_exceeded_v1(state) {
        return (Vec::new(), false, false);
    }

    (
        order_apnap(new_triggers, state.active_player),
        sba_changed,
        triggered,
    )
}

/// Per-definition flag: whether an object of this definition can produce a
/// trigger in `triggers_from_events`'s per-object pass (a Saga chapter, a
/// definition-owned triggered ability, or a generic ward cost). Indexed like
/// `CARD_DEFS`.
fn card_defs_with_event_triggers() -> &'static [bool] {
    static TABLE: std::sync::OnceLock<Box<[bool]>> = std::sync::OnceLock::new();
    TABLE.get_or_init(|| {
        crate::card_def::CARD_DEFS
            .iter()
            .enumerate()
            .map(|(index, card)| {
                card.is_executable()
                    && (card.saga.is_some()
                        || !triggers_for(index as u16).is_empty()
                        || card.ward_cost.is_some())
            })
            .collect()
    })
}

/// The printed Ward ability currently active on one live battlefield object.
/// Public successor observations share this predicate with trigger capture.
pub(crate) fn active_printed_ward_cost(
    state: &GameState,
    source: ObjectId,
) -> Option<crate::card_def::WardCostDef> {
    let object = state.objects.try_get(source)?;
    let card = crate::card_def::CARD_DEFS.get(usize::from(object.card_def))?;
    if object.zone != Zone::Battlefield
        || !card.is_executable()
        || !crate::continuous_characteristics_v1::printed_abilities_active(state, source)
    {
        return None;
    }
    card.ward_cost.filter(|cost| match cost {
        crate::card_def::WardCostDef::BackFacePayLife(_) => object.v4.face_index == 1,
        crate::card_def::WardCostDef::DiscardCard => true,
        _ => object.v4.face_index == 0,
    })
}

/// Whether `id`'s own card, beneath any copy, has a morph cost.
fn has_morph(state: &GameState, id: ObjectId) -> bool {
    let printing = crate::standard_cards_v1::printing_beneath_copies(state, id);
    let name = crate::card_def::CARD_DEFS[usize::from(printing)].name;
    crate::eternal_premodern_p1a_v1::statics::is_morph(name)
        || crate::eternal_premodern_p2a_v1::statics::is_morph(name)
}

fn triggers_from_events(
    state: &mut GameState,
    events: &[CommittedEvent],
    kicked_source: Option<ObjectId>,
) -> Vec<PendingTrigger> {
    if crate::step_bound_v1::work_exceeded_v1(state) {
        return Vec::new();
    }
    let mut uses = state.trigger_uses_v1.clone().unwrap_or_default();
    uses.retain(|entry| {
        entry.turn == state.turn_key_v1()
            && entry.active_player == state.active_player
            && state
                .objects
                .try_get(entry.source.object)
                .is_some_and(|object| {
                    object.zone == Zone::Battlefield
                        && object.zone_change_count == entry.source.zone_change_count
                })
    });
    let mut new_triggers = state.legend_pending_v1.take().unwrap_or_default();
    // Collection can spend the last step in a receipt while returning a
    // native result. Check the meter before accepting it or calling another
    // collector.
    macro_rules! collect {
        ($collector:path, $error_source:expr) => {{
            let result = $collector(state, events);
            if crate::step_bound_v1::work_exceeded_v1(state) {
                return Vec::new();
            }
            #[cfg(test)]
            crate::step_bound_v1::late_writes_v1::note_if_crossed(
                state,
                "trigger collector result",
            );
            match result {
                Ok(pending) => new_triggers.extend(pending),
                Err(error) => {
                    state.engine.halted = Some((
                        crate::engine::UnsupportedMechanic::InvalidEffectContinuation,
                        ($error_source)(error),
                    ));
                    return Vec::new();
                }
            }
        }};
        ($collector:path) => {
            collect!($collector, |source| source)
        };
    }
    collect!(crate::effect::curator_v1::collect, |_| ObjectId(0));
    collect!(
        crate::event::collect_copied_token_end_step_v1,
        |_| ObjectId(0)
    );
    collect!(crate::effect::sphinx_lore_v1::collect, |_| ObjectId(0));
    collect!(crate::effect::kaito_cunning_v75::collect, |_| ObjectId(0));
    collect!(crate::effect::greatwurm_v1::collect, |_| ObjectId(0));
    collect!(crate::event::collect_lathril_v1, |_| ObjectId(0));
    collect!(
        crate::effect::thousand_year_storm_v1::collect,
        |_| ObjectId(0)
    );
    collect!(crate::event::collect_tutelage_v1, |_| ObjectId(0));
    collect!(crate::event::niv_mizzet_visionary_triggers_v1);
    collect!(crate::drake_hatcher_v1::custody::collect, |_| ObjectId(0));
    collect!(crate::ashroot_dispatch_v2::collect);
    collect!(crate::vampire_gourmand_dispatch_v2::collect);
    collect!(crate::bloodthirsty_conqueror_v49::collect);
    collect!(crate::snack_wide_life_v59::collect);
    collect!(crate::high_society_hunter_v1::collect_attacks);
    collect!(crate::faebloom_trick_v43::collect);
    collect!(crate::stromkirk_dispatch_v1::collect);
    collect!(crate::banishing_light_v1::collect);
    collect!(crate::cerberus_capture_v1::collect);
    collect!(crate::fiendish_panda_v1::collect);
    collect!(crate::fake_your_own_death_v50::death_custody::collect);
    collect!(crate::authority_of_the_consuls_v1::collect);
    collect!(crate::garruks_uprising_v1::collect);
    collect!(crate::fishing_pole_v39::lifecycle::collect);
    collect!(crate::arahbo_v1::collect);
    if events.is_empty() {
        // Guide of Souls pays energy without committing an event. Its
        // reflexive ability joins this checkpoint before priority (603.12).
        #[cfg(feature = "eternal-fixtures")]
        new_triggers.extend(crate::eternal_legacy_e5b_v1::take_queued_triggers(state));
        // Goblin Vandal queues "attacks and isn't blocked" as blockers
        // are declared, also without a committed event (Premodern wave P1a).
        #[cfg(feature = "eternal-fixtures")]
        new_triggers.extend(crate::eternal_premodern_p1a_v1::delayed_triggers(
            state, events,
        ));
        // Bane of the Living queues its trigger as its X is paid, which may
        // be from floating mana alone (Premodern wave P2a).
        #[cfg(feature = "eternal-fixtures")]
        new_triggers.extend(crate::eternal_premodern_p2a_v1::delayed_triggers(
            state, events,
        ));
        // A resolving Acererak trigger can venture after its source left the
        // battlefield, without returning anything to hand in this batch.
        #[cfg(feature = "eternal-fixtures")]
        new_triggers.extend(crate::eternal_cards_v1::e3::dungeons::room_triggers(state));
        // Coveted Jewel also queues its unblocked-attack trigger when
        // blockers are declared, without adding a committed event.
        #[cfg(feature = "eternal-fixtures")]
        new_triggers.extend(crate::eternal_vintage_v1::delayed_triggers(state, events));
        // Magecraft's copy half sees the copies a resolving storm trigger puts
        // on the stack without committing any event (Vintage Cube wave C4b).
        #[cfg(feature = "eternal-fixtures")]
        new_triggers.extend(crate::eternal_cube_c4b_v1::delayed_triggers(state, events));
        // Garruk observes declarations even when vigilance produces no tap event.
        new_triggers.extend(crate::eternal_cube_c6c_v1::delayed_triggers(state, events));
        // Wan Shi Tong, Librarian queues opponent-search triggers even when a
        // library search finds nothing and commits no zone-change event (C8c).
        #[cfg(feature = "eternal-fixtures")]
        new_triggers.extend(crate::eternal_cube_c8c_v1::delayed_triggers(state, events));
        uses.sort_by_key(|entry| (entry.source.object, entry.ability_index));
        state.trigger_uses_v1 = (!uses.is_empty()).then_some(uses);
        return new_triggers;
    }
    let draws_this_turn_at = draws_this_turn_snapshot(events, state);
    let mut death_capture_authorities = Vec::new();
    let mut death_captures_seen = std::collections::BTreeSet::new();
    for (index, event) in events.iter().enumerate() {
        if let CommittedEvent::ControlledCreatureDeathCaptureV1 {
            source,
            ability_index,
            died,
            ..
        } = event
        {
            if !death_captures_seen.insert((
                source.source,
                source.zone_change_count,
                *ability_index,
                died.object,
                died.zone_change_count,
            )) {
                state.engine.halted = Some((
                    crate::engine::UnsupportedMechanic::InvalidEffectContinuation,
                    source.source,
                ));
                return Vec::new();
            }
        }
        match crate::creature_death_capture_v1::pending(state, events, index) {
            Ok(Some((pending, history_index))) => {
                new_triggers.push(pending);
                death_capture_authorities.push(history_index);
            }
            Ok(None) => {}
            Err(source) => {
                state.engine.halted = Some((
                    crate::engine::UnsupportedMechanic::InvalidEffectContinuation,
                    source,
                ));
                return Vec::new();
            }
        }
    }
    let kykar = crate::effect::kykar_v1::collect(state, events);
    if crate::step_bound_v1::work_exceeded_v1(state) {
        return Vec::new();
    }
    match kykar {
        Ok(pending) => new_triggers.extend(pending),
        Err(_error) => {
            #[cfg(test)]
            eprintln!("Kykar delayed collection rejected: {_error}");
            let source = state
                .engine
                .event_history
                .iter()
                .find_map(|e| match e {
                    CommittedEvent::KykarExiledV1 { source, .. } => Some(source.source),
                    _ => None,
                })
                .unwrap_or(ObjectId(0));
            state.engine.halted = Some((
                crate::engine::UnsupportedMechanic::InvalidEffectContinuation,
                source,
            ));
            return Vec::new();
        }
    }
    // A resolved Nine-Lives death trigger creates exactly one future
    // beginning-of-end-step trigger. Consume its schedule when collected so
    // repeated collection cannot duplicate it; a card moved out of that exact
    // graveyard incarnation still gets a trigger whose resolution is a no-op.
    if let Some(mut delayed) = state.nine_lives_delayed_v1.take() {
        let mut retained = Vec::with_capacity(delayed.len());
        for scheduled in delayed.drain(..) {
            let due = events.iter().any(|event| {
                if !matches!(event, CommittedEvent::BeginningEndStep { .. }) {
                    return false;
                }
                state
                    .engine
                    .event_history
                    .iter()
                    .enumerate()
                    .skip(
                        usize::try_from(scheduled.created_after_history_len).unwrap_or(usize::MAX),
                    )
                    .any(|(history_index, historical)| {
                        history_index
                            >= usize::try_from(scheduled.created_after_history_len)
                                .unwrap_or(usize::MAX)
                            && historical == event
                            && matches!(historical, CommittedEvent::BeginningEndStep { .. })
                    })
            });
            if due {
                new_triggers.push(PendingTrigger {
                    controller: scheduled.source.controller,
                    source: scheduled.source.source,
                    effect: EffectOp::ReturnNineLivesFamiliarV1 {
                        graveyard: scheduled.graveyard,
                        revival_counters: scheduled.revival_counters,
                    },
                    is_madness_offer: false,
                    kicked: false,
                    target_spec: TargetSpec::None,
                    targets: Vec::new(),
                    target_contracts: Vec::new(),
                    placement_ordered: false,
                    source_contract: Some(scheduled.source),
                    granted_by: None,
                    optional_additional_cost_paid: None,
                    paid_cost_refs: Vec::new(),
                });
            } else {
                retained.push(scheduled);
            }
        }
        state.nine_lives_delayed_v1 = (!retained.is_empty()).then_some(retained);
    }
    // Consume only after every new capture in this batch validates. Refusal
    // leaves committed history intact, and a replay cannot collect again.
    for history_index in death_capture_authorities {
        // A collection receipt may be the crossing: no further receipt and
        // no event or object scan follows it.
        if state
            .engine
            .event_history
            .push(CommittedEvent::ControlledCreatureDeathCaptureCollectedV1 {
                capture_history_index: u64::try_from(history_index).expect("bounded event history"),
            })
            .is_err()
        {
            return Vec::new();
        }
    }
    let may_trigger = card_defs_with_event_triggers();
    let mut copied_definitions = Vec::new();
    for event in events {
        if let CommittedEvent::LeftBattlefieldCopyV1 { source, .. } = event {
            let key = (source.source, source.card_def);
            if !copied_definitions.contains(&key) {
                copied_definitions.push(key);
            }
        }
    }
    for (id, live_obj) in state.objects.iter() {
        // Resolution-granted abilities belong to the host incarnation, even
        // after it stops copying the definition that supplied the activation.
        if let Some(grant) = crate::standard_creatures_v1::combat_impulse_grant(state, id) {
            for (index, event) in events.iter().enumerate() {
                if trigger_matches(
                    TriggerCondition::DealsCombatDamageToPlayer,
                    event,
                    id,
                    live_obj.controller,
                    state,
                    draws_this_turn_at[index],
                ) {
                    new_triggers.push(PendingTrigger {
                        controller: live_obj.controller,
                        source: id,
                        source_contract: Some(AbilitySourceContractV4::capture(state, id)),
                        granted_by: Some(grant),
                        effect: kellan_impulse_effect(),
                        is_madness_offer: false,
                        kicked: false,
                        target_spec: TargetSpec::None,
                        targets: Vec::new(),
                        target_contracts: Vec::new(),
                        placement_ordered: false,
                        optional_additional_cost_paid: None,
                        paid_cost_refs: Vec::new(),
                    });
                }
            }
        }
        for definition in
            std::iter::once(live_obj.card_def).chain(copied_definitions.iter().filter_map(
                |(source, definition)| {
                    (*source == id && *definition != live_obj.card_def).then_some(*definition)
                },
            ))
        {
            let snapshot;
            let obj = if definition == live_obj.card_def {
                live_obj
            } else {
                snapshot = crate::state::GameObject {
                    card_def: definition,
                    ..live_obj.clone()
                };
                &snapshot
            };
            // Most objects (lands, vanilla creatures, every library card of a
            // definition with no triggered ability) can never match; skip them
            // without touching their large `CardDef` entry.
            if !may_trigger[obj.card_def as usize]
                && !crate::copy_entry_v1::has_disguise_ward(obj)
                && (obj.attachments.is_empty()
                    || crate::standard_cards_v1::granted_wards(state, id).is_empty())
            {
                continue;
            }
            let card = &crate::card_def::CARD_DEFS[obj.card_def as usize];
            if !card.is_executable() {
                continue;
            }
            if let Some(saga) = card.saga.as_ref() {
                for ev in events {
                    let CommittedEvent::SagaChapter {
                        source,
                        source_zone_change_count,
                        controller,
                        chapter,
                    } = ev
                    else {
                        continue;
                    };
                    if *source != id
                        || *chapter == 0
                        || usize::from(*chapter) > saga.chapter_effects.len()
                        || obj.zone_change_count < *source_zone_change_count
                        || (obj.zone_change_count == *source_zone_change_count
                            && (obj.zone != Zone::Battlefield || obj.v4.face_index != 0))
                    {
                        continue;
                    }
                    let effect = (saga.chapter_effects[usize::from(*chapter - 1)])();
                    new_triggers.push(PendingTrigger {
                        controller: *controller,
                        source: id,
                        target_spec: target_spec_for_trigger(obj.card_def, &effect)
                            .expect("Saga chapter effect is definition-owned"),
                        effect,
                        is_madness_offer: false,
                        kicked: false,
                        targets: Vec::new(),
                        target_contracts: Vec::new(),
                        placement_ordered: false,
                        source_contract: Some(AbilitySourceContractV4 {
                            source: id,
                            card_def: obj.card_def,
                            owner: obj.owner,
                            controller: *controller,
                            zone: Zone::Battlefield,
                            zone_change_count: *source_zone_change_count,
                            attached_to: None,
                        }),
                        granted_by: None,
                        optional_additional_cost_paid: None,
                        paid_cost_refs: Vec::new(),
                    });
                }
            }
            for (ability_index, def) in triggers_for(obj.card_def).iter().enumerate() {
                if crate::effect::sphinx_lore_v1::definition(obj.card_def) {
                    continue;
                }
                if crate::effect::curator_v1::definition(obj.card_def) {
                    continue;
                }
                if crate::fiendish_panda_v1::owns_definition(obj.card_def) {
                    continue; // Both roots are captured at actual commit, before later operations/SBA.
                }
                if crate::high_society_hunter_v1::owns_definition(obj.card_def)
                    && def.condition == TriggerCondition::Attacks
                {
                    continue; // The genuine attack capture owns this occurrence and full publication.
                }
                if (def.effect)() == EffectOp::BindAshrootAttackBoostV1 {
                    continue;
                }
                if def.condition == TriggerCondition::Etb
                    && crate::banishing_light_v1::owns_definition(obj.card_def)
                {
                    continue;
                }
                if crate::raid_entry_v1::owns_definition(obj.card_def)
                    && def.condition == TriggerCondition::EtbAfterControllerAttackedThisTurn
                {
                    continue; // Genuine event-time eligibility already owns the exact occurrence.
                }
                if def.condition == TriggerCondition::BeginningAnyEndStepIfCreatureDied
                    && crate::card_def::CARD_DEFS[usize::from(obj.card_def)].name
                        == "Slumbering Cerberus"
                {
                    continue;
                }
                // Kept in the definition table for mechanical description;
                // its runtime producer is the persisted grant above.
                if crate::standard_creatures_v1::grants_combat_impulse(obj.card_def)
                    && (def.effect)() == kellan_impulse_effect()
                {
                    continue;
                }
                if (def.effect)() == crate::drake_hatcher_v1::combat_binder() {
                    // Exact positive final damage and original source were captured
                    // before this batch's later membership/controller changes.
                    continue;
                }
                // Tutelage observes each successful draw at event commit, not this later scene.
                if crate::effect::thousand_year_storm_v1::definition(definition)
                    || crate::event::is_sphinxs_tutelage_v1(definition)
                    || crate::event::is_lathril_v1(definition)
                {
                    continue;
                }
                // These abilities were captured at the actual life-gain commit,
                // before later operations can change battlefield membership.
                if matches!(
                    def.condition,
                    TriggerCondition::ControllerFirstLifeGain { .. }
                        | TriggerCondition::ThisOrControlledCreatureDies
                        | TriggerCondition::DiesWithRevivalCounterV1
                        | TriggerCondition::DiesUnlessSubtype(_)
                        | TriggerCondition::OtherNontokenCreatureDies
                        | TriggerCondition::OtherControlledNontokenCreatureDiesV1
                        | TriggerCondition::ControlledNontokenCreatureDiesWithoutSubtypeV1(_)
                        | TriggerCondition::OpponentLosesLifeBatchV49
                        | TriggerCondition::AnotherControlledNonHydraCreatureGetsPlusOneCounters
                ) {
                    continue;
                }
                let uses_leave_lki = matches!(
                    def.condition,
                    TriggerCondition::LeftBattlefieldToGraveyard
                        | TriggerCondition::LeftBattlefield
                        | TriggerCondition::DiesWithoutCounters
                        | TriggerCondition::DiesIfWasCreature
                        | TriggerCondition::StandardV1(_)
                );
                // Enduring keeps a graveyard-incarnation binding for its return,
                // but its death ability and controller come from the battlefield.
                let uses_death_lki =
                    uses_leave_lki || def.condition == TriggerCondition::DiesIfWasCreature;
                let ability_active =
                    crate::continuous_characteristics_v1::printed_abilities_active(state, id);
                if !uses_leave_lki && (obj.zone != def.home_zone || !ability_active) {
                    continue;
                }
                // cease_to_exist keeps an inert arena object's last zone
                // marker for historical source contracts. A new graveyard
                // trigger needs actual current owner-zone membership, unlike
                // a leave trigger already captured from its departing scene.
                if !uses_leave_lki
                    && def.home_zone == Zone::Graveyard
                    && !state.players[obj.owner.index()].graveyard.contains(&id)
                {
                    continue;
                }
                // A `TriggeredAbilityDef` names one printed face's ability text
                // (Delver of Secrets: the trigger prints on the front half only,
                // Insectile Aberration carries none). `face_index` can only be
                // nonzero for a battlefield permanent with a `transform_face`,
                // and any zone change resets it to 0 (`reset_for_zone_change`),
                // so this is a no-op for every `uses_leave_lki`/non-battlefield
                // home zone case; it mirrors the same "front face only"
                // exclusion the Saga chapter/completion paths already apply
                // unconditionally (`obj.v4.face_index != 0` at this file's own
                // SBA and chapter-matching sites).
                // Leave triggers check the face that left (per event, below).
                let printed_face = def.face_index;
                // "Transforms into" its front face looks at the turn itself:
                // the permanent may have turned over again since then.
                let turns_to_front = def.condition == TriggerCondition::TransformsIntoFrontFace;
                if !uses_leave_lki && !turns_to_front && obj.v4.face_index != printed_face {
                    continue;
                }
                for (i, ev) in events.iter().enumerate() {
                    // Torpor Orb and Karn, Argent Defender (eternal wave
                    // E7b): these permanents entering cause no triggers.
                    #[cfg(feature = "eternal-fixtures")]
                    if crate::eternal_vintage_e7b_v1::statics::entry_event_suppressed(state, ev) {
                        continue;
                    }
                    let copied_departure =
                        crate::standard_cards_v1::copied_departure_at(events, i, id);
                    let event_definition = if matches!(ev,CommittedEvent::ZoneChange { object, from: Zone::Battlefield, .. } if *object == id)
                    {
                        copied_departure.map_or(live_obj.card_def, |source| source.card_def)
                    } else {
                        live_obj.card_def
                    };
                    if definition != event_definition {
                        continue;
                    }
                    // A permanent that left after it turned over is not the one
                    // that is here now.
                    if turns_to_front
                        && events[i + 1..].iter().any(|later| {
                            matches!(later, CommittedEvent::ZoneChange { object, .. } if *object == id)
                        })
                    {
                        continue;
                    }
                    if let TriggerCondition::StandardV1(condition) = def.condition {
                        if !crate::standard_cards_v1::trigger_matches(
                            condition, events, i, id, state,
                        ) {
                            continue;
                        }
                    } else if uses_leave_lki
                        && crate::standard_cards_v1::departure_face(events, i, id)
                            .unwrap_or(obj.v4.face_index)
                            != printed_face
                    {
                        continue;
                    }
                    let previous = i.checked_sub(1).and_then(|index| events.get(index));
                    let printed_removed = match previous {
                        Some(CommittedEvent::PrintedAbilitiesRemovedBeforeZoneChange {
                            object,
                            ..
                        }) => *object == id,
                        Some(CommittedEvent::ProtectionSourceColorDepartureV1 {
                            snapshot, ..
                        }) if snapshot.source.source == id
                            && snapshot.source.zone == Zone::Battlefield
                            && matches!(ev, CommittedEvent::ZoneChange {
                                object, from: Zone::Battlefield, to, controller_before
                            } if *object == id && *to != Zone::Battlefield
                                && *controller_before == snapshot.source.controller) =>
                        {
                            matches!(i.checked_sub(2).and_then(|index| events.get(index)),
                                Some(CommittedEvent::PrintedAbilitiesRemovedBeforeZoneChange {
                                    object, zone_change_count
                                }) if *object == id
                                    && *zone_change_count == snapshot.source.zone_change_count)
                        }
                        _ => false,
                    };
                    if uses_leave_lki && printed_removed {
                        continue;
                    }
                    let event_controller = match ev {
                        CommittedEvent::ZoneChange {
                            object,
                            from: Zone::Battlefield,
                            controller_before,
                            ..
                        } if *object == id && uses_death_lki => *controller_before,
                        _ => obj.controller,
                    };
                    if trigger_matches(
                        def.condition,
                        ev,
                        id,
                        event_controller,
                        state,
                        draws_this_turn_at[i],
                    ) {
                        let kicked = Some(id) == kicked_source;
                        if def.intervening_if_kicked && !kicked {
                            continue;
                        }
                        if crate::eternal_cube_c6b_v1::suppress_token_death_copy(
                            card.name,
                            def.condition,
                            obj.v4.is_token,
                        ) || (cfg!(feature = "eternal-fixtures")
                            && crate::eternal_cube_c8b_v1::suppress_token_death_copy(
                                card.name,
                                def.condition,
                                obj.v4.is_token,
                            ))
                        {
                            continue;
                        }
                        // Triumph of Saint Katherine (eternal wave S1l): "put
                        // into your graveyard" -- a card goes to its owner's
                        // graveyard, so its owner controlled it as it left.
                        if event_controller != obj.owner
                            && crate::eternal_sideboard_s1l_v1::requires_owner_controller(
                                card.name,
                                &(def.effect)(),
                            )
                        {
                            continue;
                        }
                        if crate::eternal_premodern_p2b_v1::is_thornscape(card)
                            && !crate::eternal_premodern_p2b_v1::thornscape_etb_is_enabled(
                                state.engine.battlemage_entry_v1,
                                id,
                                &(def.effect)(),
                            )
                        {
                            continue;
                        }
                        if def.intervening_if_controls_another_source_card {
                            let source_def = obj.card_def;
                            let controls_another = state.players[event_controller.index()]
                                .battlefield
                                .iter()
                                .copied()
                                .any(|other| {
                                    other != id && state.objects.get(other).card_def == source_def
                                });
                            if !controls_another {
                                continue;
                            }
                        }
                        let effect = if card.name == "Moon-Circuit Hacker"
                            && matches!(def.condition, TriggerCondition::DealsCombatDamageToPlayer)
                        {
                            // `entered_battlefield_turn` is a round number, so
                            // it would also count an entry in the opponent's
                            // turn of the same round. Builds with the Standard
                            // catalog keep the exact per-turn flag (cleared at
                            // every untap step); the Pauper build keeps the
                            // round comparison byte for byte. Both agree when
                            // Hacker entered in its controller's own turn, the
                            // only way the Pauper pool can make it enter.
                            moon_circuit_hacker_combat_effect_for_entered_this_turn(
                                if cfg!(feature = "standard-magezero-fixtures") {
                                    obj.v4.entered_battlefield_this_turn
                                } else {
                                    obj.v4.entered_battlefield_turn == Some(state.turn_key_v1())
                                },
                            )
                        } else {
                            #[cfg(feature = "standard-magezero-fixtures")]
                            if card.name == "Quirion Beastcaller"
                                && matches!(
                                    def.condition,
                                    TriggerCondition::LeftBattlefieldToGraveyard
                                )
                            {
                                standard_family_g_v1::quirion_beastcaller_dies_effect(
                                    state,
                                    id,
                                    event_controller,
                                )
                            } else {
                                materialize_trigger_event_effect(def, id, state, ev)
                            }
                            #[cfg(not(feature = "standard-magezero-fixtures"))]
                            materialize_trigger_event_effect(def, id, state, ev)
                        };
                        let required_optional_cost =
                            required_optional_additional_cost_for_trigger(obj.card_def, &effect);
                        let (paid_optional_cost, paid_cost_refs) =
                            if let Some(required) = required_optional_cost {
                                let matching = events
                                    .iter()
                                    .filter_map(|event| match event {
                                        CommittedEvent::OptionalAdditionalCostPaid {
                                            source,
                                            kind,
                                            paid_cost_refs,
                                        } if *source == id => Some((*kind, paid_cost_refs.clone())),
                                        _ => None,
                                    })
                                    .collect::<Vec<_>>();
                                let [(kind, refs)] = matching.as_slice() else {
                                    continue;
                                };
                                if *kind != required {
                                    continue;
                                }
                                (Some(required), refs.clone())
                            } else {
                                (None, Vec::new())
                            };
                        let target_spec = target_spec_for_trigger(obj.card_def, &effect)
                            .unwrap_or(TargetSpec::None);
                        let limit = per_turn_trigger_cap(def.condition);
                        if let Some(maximum) = limit {
                            let ability_index =
                                u16::try_from(ability_index).expect("bounded definition abilities");
                            let source = crate::state::ObjectLinkV4 {
                                object: id,
                                zone_change_count: obj.zone_change_count,
                            };
                            if let Some(entry) = uses.iter_mut().find(|entry| {
                                entry.source == source && entry.ability_index == ability_index
                            }) {
                                if entry.uses >= maximum {
                                    continue;
                                }
                                entry.uses += 1;
                            } else {
                                if maximum == 0 {
                                    continue;
                                }
                                uses.push(crate::state::TriggerUseV1 {
                                    source,
                                    ability_index,
                                    turn: state.turn_key_v1(),
                                    active_player: state.active_player,
                                    uses: 1,
                                });
                            }
                        }
                        let source_contract = match ev {
                            CommittedEvent::ZoneChange {
                                object,
                                from,
                                to,
                                controller_before,
                                ..
                            } if *object == id
                                && uses_leave_lki
                                && (def.condition != TriggerCondition::DiesIfWasCreature
                                    || copied_departure.is_some())
                                && !(*to == obj.zone
                                    && crate::eternal_cards_v1::arrival_condition(
                                        def.condition,
                                    )) =>
                            {
                                let contract = if let Some(source) = copied_departure {
                                    source
                                } else {
                                    let Some(zone_change_count) = generation_before_move(
                                        id,
                                        obj.zone_change_count,
                                        &events[i..],
                                    ) else {
                                        continue;
                                    };
                                    AbilitySourceContractV4 {
                                        source: id,
                                        card_def: obj.card_def,
                                        owner: obj.owner,
                                        controller: *controller_before,
                                        zone: *from,
                                        zone_change_count,
                                        attached_to: None,
                                    }
                                };
                                // Check the counters on the same incarnation that
                                // supplies the ability, even after a second death.
                                if def.condition == TriggerCondition::DiesWithoutCounters
                                    && state
                                        .counter_lki_for(id, contract.zone_change_count)
                                        .is_some()
                                {
                                    continue;
                                }
                                Some(contract)
                            }
                            _ if obj.zone == Zone::Stack => None,
                            _ => {
                                let mut contract = AbilitySourceContractV4::capture(state, id);
                                contract.controller = event_controller;
                                Some(contract)
                            }
                        };
                        new_triggers.push(PendingTrigger {
                            controller: event_controller,
                            source: id,
                            granted_by: None,
                            effect,
                            is_madness_offer: false,
                            kicked,
                            target_spec,
                            targets: Vec::new(),
                            target_contracts: Vec::new(),
                            placement_ordered: false,
                            source_contract,
                            optional_additional_cost_paid: paid_optional_cost,
                            paid_cost_refs,
                        });
                    }
                }
            }
            if definition == live_obj.card_def
                && obj.zone == Zone::Battlefield
                && obj.v4.face_down_v1.is_none_or(|face| face.disguised)
            {
                use crate::continuous_characteristics_v1::{
                    keeps_wards_after_dress_down, removal_timestamp,
                };
                let removed_at = removal_timestamp(state, id);
                if removed_at.is_some() && !keeps_wards_after_dress_down(state, id) {
                    continue;
                }
                let ward_cost = if removed_at.is_some() {
                    None
                } else if obj.v4.face_down_v1.is_some_and(|face| face.disguised) {
                    // Only disguise gives a face-down creature ward. Manifest
                    // dread and morph don't.
                    let unwarded = cfg!(feature = "eternal-fixtures")
                        && (crate::eternal_legacy_e7a_v1::manifested(state, id)
                            || has_morph(state, id));
                    (!unwarded).then_some(crate::card_def::WardCostDef::Generic(2))
                } else if crate::copy_entry_v1::has_disguise_ward(obj) {
                    // A face-up copy of a disguised creature.
                    Some(crate::card_def::WardCostDef::Generic(2))
                } else {
                    card.ward_cost.filter(|cost| match cost {
                        crate::card_def::WardCostDef::BackFacePayLife(_) => obj.v4.face_index == 1,
                        crate::card_def::WardCostDef::DiscardCard => true,
                        _ => obj.v4.face_index == 0,
                    })
                };
                for ward_cost in ward_cost.into_iter().chain(
                    crate::standard_cards_v1::granted_wards_after(state, id, removed_at)
                        .into_iter()
                        .map(crate::card_def::WardCostDef::Generic),
                ) {
                    for event in events {
                        let CommittedEvent::Targeted {
                            target,
                            target_zone_change_count,
                            targeting_stack_item,
                            targeting_controller,
                        } = event
                        else {
                            continue;
                        };
                        if *target != id
                            || *target_zone_change_count != obj.zone_change_count
                            || *targeting_controller == obj.controller
                        {
                            continue;
                        }
                        let ward_target = crate::state::StackTargetContractV4::of_object(state, id);
                        new_triggers.push(PendingTrigger {
                            controller: obj.controller,
                            source: id,
                            granted_by: None,
                            effect: match ward_cost {
                                crate::card_def::WardCostDef::Generic(generic) => {
                                    EffectOp::CounterUnlessPaysGeneric {
                                        ward_target,
                                        targeting_stack_item: *targeting_stack_item,
                                        generic,
                                    }
                                }
                                crate::card_def::WardCostDef::CollectEvidence(
                                    minimum_mana_value,
                                ) => EffectOp::CounterUnlessCollectsEvidence {
                                    ward_target,
                                    targeting_stack_item: *targeting_stack_item,
                                    minimum_mana_value,
                                },
                                crate::card_def::WardCostDef::DiscardCard => {
                                    EffectOp::CounterUnlessDiscardsCard {
                                        ward_target,
                                        targeting_stack_item: *targeting_stack_item,
                                    }
                                }
                                crate::card_def::WardCostDef::BackFacePayLife(life) => {
                                    EffectOp::CounterUnlessPaysLife {
                                        ward_target,
                                        targeting_stack_item: *targeting_stack_item,
                                        life,
                                    }
                                }
                                crate::card_def::WardCostDef::PayLife(life) => {
                                    EffectOp::CounterUnlessPaysLifeWithChoice {
                                        ward_target,
                                        targeting_stack_item: *targeting_stack_item,
                                        life,
                                    }
                                }
                            },
                            is_madness_offer: false,
                            kicked: false,
                            target_spec: TargetSpec::None,
                            targets: Vec::new(),
                            target_contracts: Vec::new(),
                            placement_ordered: false,
                            source_contract: Some(AbilitySourceContractV4::capture(state, id)),
                            optional_additional_cost_paid: None,
                            paid_cost_refs: Vec::new(),
                        });
                    }
                }
            }
        }
    }

    // Ward granted by another permanent (Coppercoat Vanguard) is the
    // warded creature's own ability, one trigger per grant.
    #[cfg(feature = "standard-magezero-fixtures")]
    for event in events {
        let CommittedEvent::Targeted {
            target,
            target_zone_change_count,
            targeting_stack_item,
            targeting_controller,
        } = event
        else {
            continue;
        };
        let Some(live) = state.objects.try_get(*target) else {
            continue;
        };
        if live.zone != Zone::Battlefield
            || live.zone_change_count != *target_zone_change_count
            || *targeting_controller == live.controller
        {
            continue;
        }
        let controller = live.controller;
        for generic in crate::standard_statics_v1::granted_ward_generics(state, *target) {
            let ward_target = crate::state::StackTargetContractV4::of_object(state, *target);
            new_triggers.push(PendingTrigger {
                controller,
                source: *target,
                granted_by: None,
                effect: EffectOp::CounterUnlessPaysGeneric {
                    ward_target,
                    targeting_stack_item: *targeting_stack_item,
                    generic,
                },
                is_madness_offer: false,
                kicked: false,
                target_spec: TargetSpec::None,
                targets: Vec::new(),
                target_contracts: Vec::new(),
                placement_ordered: false,
                source_contract: Some(AbilitySourceContractV4::capture(state, *target)),
                optional_additional_cost_paid: None,
                paid_cost_refs: Vec::new(),
            });
        }
    }

    // Hexing Squelcher: 'Other creatures you control have "Ward--Pay 2
    // life."' The warded creature's own ability, one trigger per grant.
    #[cfg(feature = "eternal-fixtures")]
    for event in events {
        let CommittedEvent::Targeted {
            target,
            target_zone_change_count,
            targeting_stack_item,
            targeting_controller,
        } = event
        else {
            continue;
        };
        let Some(live) = state.objects.try_get(*target) else {
            continue;
        };
        if live.zone != Zone::Battlefield
            || live.zone_change_count != *target_zone_change_count
            || *targeting_controller == live.controller
        {
            continue;
        }
        let controller = live.controller;
        for _ in 0..crate::eternal_lurrus_v1::granted_life_wards(state, *target) {
            let ward_target = crate::state::StackTargetContractV4::of_object(state, *target);
            new_triggers.push(PendingTrigger {
                controller,
                source: *target,
                granted_by: None,
                effect: EffectOp::CounterUnlessPaysLifeWithChoice {
                    ward_target,
                    targeting_stack_item: *targeting_stack_item,
                    life: 2,
                },
                is_madness_offer: false,
                kicked: false,
                target_spec: TargetSpec::None,
                targets: Vec::new(),
                target_contracts: Vec::new(),
                placement_ordered: false,
                source_contract: Some(AbilitySourceContractV4::capture(state, *target)),
                optional_additional_cost_paid: None,
                paid_cost_refs: Vec::new(),
            });
        }
    }

    // Attachment-granted abilities belong to the equipped creature. Each
    // Equipment grants a separate trigger, and its exact incarnation is
    // carried independently as provenance.
    for event in events {
        let CommittedEvent::SpellCast {
            spell,
            controller: caster,
        } = event
        else {
            continue;
        };
        if selected_spell_types(state, *spell).contains(&CardType::Creature) {
            continue;
        }
        for (host, host_live) in state.objects.iter() {
            if host_live.controller != *caster
                || host_live.zone != Zone::Battlefield
                || !crate::engine::object_has_type(state, host, CardType::Creature)
            {
                continue;
            }
            for &equipment in &host_live.attachments {
                let equipment_live = state.objects.get(equipment);
                let exact_relation = equipment_live.v4.attached_to.is_some_and(|link| {
                    link.object == host
                        && link.zone_change_count == host_live.zone_change_count
                        && equipment_live.zone == Zone::Battlefield
                });
                let Some(profile) =
                    crate::card_def::CARD_DEFS[equipment_live.card_def as usize].equipment
                else {
                    continue;
                };
                if !exact_relation
                    || profile.noncreature_spell_damage_to_each_opponent == 0
                    || !crate::continuous_characteristics_v1::grant_survives(
                        state,
                        host,
                        equipment_live.v4.layer_timestamp.unwrap_or(0),
                    )
                {
                    continue;
                }
                new_triggers.push(PendingTrigger {
                    controller: *caster,
                    source: host,
                    source_contract: Some(AbilitySourceContractV4::capture(state, host)),
                    granted_by: Some(AbilitySourceContractV4::capture(state, equipment)),
                    effect: EffectOp::DealDamage {
                        target: TargetRef::Opponent,
                        amount: i32::from(profile.noncreature_spell_damage_to_each_opponent),
                    },
                    is_madness_offer: false,
                    kicked: false,
                    target_spec: TargetSpec::None,
                    targets: Vec::new(),
                    target_contracts: Vec::new(),
                    placement_ordered: false,
                    optional_additional_cost_paid: None,
                    paid_cost_refs: Vec::new(),
                });
            }
        }
    }

    for event in events {
        let CommittedEvent::InitiativeTrigger { binding } = event else {
            continue;
        };
        let binding = *binding;
        let effect = EffectOp::ResolveInitiativeTrigger { binding };
        let target_spec =
            target_spec_for_trigger(binding.source.card_def, &effect).unwrap_or(TargetSpec::None);
        new_triggers.push(PendingTrigger {
            controller: binding.player,
            source: binding.source.source,
            effect,
            is_madness_offer: false,
            kicked: false,
            target_spec,
            targets: Vec::new(),
            target_contracts: Vec::new(),
            placement_ordered: false,
            source_contract: Some(binding.source),
            granted_by: None,
            optional_additional_cost_paid: None,
            paid_cost_refs: Vec::new(),
        });
    }

    for event in events {
        let CommittedEvent::MonarchTrigger { binding } = event else {
            continue;
        };
        let binding = *binding;
        new_triggers.push(PendingTrigger {
            controller: binding.player,
            source: binding.source.source,
            effect: EffectOp::ResolveMonarchTrigger { binding },
            is_madness_offer: false,
            kicked: false,
            target_spec: TargetSpec::None,
            targets: Vec::new(),
            target_contracts: Vec::new(),
            placement_ordered: false,
            source_contract: Some(binding.source),
            granted_by: None,
            optional_additional_cost_paid: None,
            paid_cost_refs: Vec::new(),
        });
    }

    #[cfg(feature = "standard-magezero-fixtures")]
    new_triggers.extend(crate::standard_cards_v1::end_step_delayed_triggers(
        state, events,
    ));
    #[cfg(feature = "eternal-fixtures")]
    {
        let delayed = crate::eternal_cards_v1::delayed_triggers(state, events);
        if crate::step_bound_v1::work_exceeded_v1(state) {
            return Vec::new();
        }
        new_triggers.extend(delayed);
        if events
            .iter()
            .any(|event| matches!(event, CommittedEvent::BeginningEndStep { .. }))
        {
            // Unearth creates a delayed ability. Phasing and ability loss do
            // not prevent it from triggering at the due step. The effect
            // checks battlefield presence and incarnation on resolution.
            let phased = crate::eternal_e5a_v1::phasing::records(state)
                .into_iter()
                .map(|row| {
                    (
                        row.object.object,
                        row.object.zone_change_count,
                        row.controller,
                    )
                });
            let without_abilities = state.players.iter().flat_map(|player| {
                player.battlefield.iter().copied().filter_map(|object| {
                    let card = state.objects.get(object);
                    (card.v4.unearthed_v1
                        && !crate::continuous_characteristics_v1::printed_abilities_active(
                            state, object,
                        ))
                    .then_some((
                        object,
                        card.zone_change_count,
                        card.controller,
                    ))
                })
            });
            for (object, zone_change_count, controller) in phased.chain(without_abilities) {
                if state.objects.get(object).v4.unearthed_v1
                    && first_unearth_end_step(state, object)
                {
                    let mut source = AbilitySourceContractV4::capture(state, object);
                    source.zone = Zone::Battlefield;
                    new_triggers.push(crate::eternal_cards_v1::delayed_trigger(
                        source,
                        controller,
                        EffectOp::WarpExileBoundObject {
                            object: EffectObjectBinding {
                                object,
                                expected_zone: Zone::Battlefield,
                                expected_zone_change_count: zone_change_count,
                            },
                        },
                    ));
                }
            }
        }
    }

    uses.sort_by_key(|entry| (entry.source.object, entry.ability_index));
    state.trigger_uses_v1 = (!uses.is_empty()).then_some(uses);
    new_triggers
}

pub(crate) fn selected_spell_types(state: &GameState, spell: ObjectId) -> &'static [CardType] {
    let object = state.objects.get(spell);
    let definition = &crate::card_def::CARD_DEFS[object.card_def as usize];
    if object
        .v4
        .spell_cast_origin
        .and_then(|origin| origin.finalized_method)
        == Some(crate::state::CastMethodV4::Omen)
    {
        // `CastMethodV4::Omen` is shared between a real Omen card's
        // alternative form and an Adventure card's named spell (Fang
        // Dragon's Forktail Sweep) -- see `engine::supported_adventure`'s
        // doc. `CardDef::adventure`/`CardDef::omen` are mutually exclusive
        // per card, so check the Adventure definition first.
        crate::engine::supported_adventure(definition)
            .map(|adventure| adventure.types)
            .or_else(|| crate::engine::supported_omen(definition).map(|omen| omen.types))
            .unwrap_or(&[])
    } else if cfg!(feature = "eternal-fixtures")
        && object
            .v4
            .spell_cast_origin
            .and_then(|origin| origin.finalized_method)
            == Some(crate::state::CastMethodV4::Bestow)
    {
        // CR 702.103b: a bestowed spell on the stack is an Aura enchantment,
        // not a creature spell.
        &[CardType::Enchantment]
    } else if cfg!(feature = "eternal-fixtures")
        && crate::eternal_cube_c9c_v1::is_grist_card(definition.name)
    {
        // Grist, the Hunger Tide CDA (CR 604.3): Creature in addition to
        // Planeswalker in every non-battlefield zone, including the stack.
        &[CardType::Planeswalker, CardType::Creature]
    } else {
        definition.types
    }
}

fn selected_spell_has_subtype(state: &GameState, spell: ObjectId, subtype: Subtype) -> bool {
    let object = state.objects.get(spell);
    if object
        .v4
        .spell_cast_origin
        .and_then(|origin| origin.finalized_method)
        == Some(crate::state::CastMethodV4::Omen)
    {
        // Supported Adventure/Omen spell faces have no subtypes. Their
        // printed creature face must not supply subtype authority.
        false
    } else if cfg!(feature = "eternal-fixtures")
        && object
            .v4
            .spell_cast_origin
            .and_then(|origin| origin.finalized_method)
            == Some(crate::state::CastMethodV4::Bestow)
    {
        subtype == Subtype::Aura
    } else {
        subtype.is_in_subtype_ids(&crate::engine::effective_subtype_ids(state, spell))
    }
}

/// For each event in `events` (already committed, in commit order), the
/// value `draws_this_turn` genuinely held *at the moment that specific
/// event was committed* -- not `state`'s current (post-batch) value.
///
/// Root-caused against `game_20260713_002147_0002.txt`: `EffectOp::
/// DrawCards`'s loop (Faithless Looting's "draw two cards") commits both
/// draws into `event_log` before `collect_and_process` ever runs (both
/// resolve as one atomic ability, 608.2h -- correctly so; a trigger check
/// belongs *after* the whole ability resolves, not spliced mid-resolution,
/// 603.3/704.3), so by the time this function inspects `state`, `draws_
/// this_turn` already reflects *both* draws. Checking every event in the
/// batch against that single final value made `TriggerCondition::
/// DrawNth(3)` (Sneaky Snacker) miss entirely whenever a 2-draw batch
/// jumped straight over 3 (2 -> 4): neither event's *own* moment (3, then
/// 4) was ever actually tested, only the batch's final value (4) tested
/// twice. 608.2h itself settles that each drawn card is still a distinct,
/// sequential event ("the player draws that many cards, in that order"),
/// so a "your Nth draw this turn" condition must see each one's own true
/// historical count -- reconstructed here (not threaded through
/// `CommittedEvent::Draw` itself, which stays a plain, serializable
/// snapshot-free record) by walking `events` forward per player: the
/// count immediately *before* this batch is `state`'s current value minus
/// however many of this player's own `Draw` events are in this same
/// batch, then each of that player's `Draw` events in commit order adds
/// exactly 1.
fn draws_this_turn_snapshot(events: &[CommittedEvent], state: &GameState) -> Vec<u32> {
    let batch_draws = |p: PlayerId| {
        events
            .iter()
            .filter(
                |e| matches!(e, CommittedEvent::Draw { player, object: Some(_) } if *player == p),
            )
            .count() as u32
    };
    let mut running = [
        state.players[0].draws_this_turn - batch_draws(PlayerId::P0),
        state.players[1].draws_this_turn - batch_draws(PlayerId::P1),
    ];
    events
        .iter()
        .map(|ev| match ev {
            CommittedEvent::Draw {
                player,
                object: Some(_),
            } => {
                running[player.index()] += 1;
                running[player.index()]
            }
            _ => 0, // unused by any non-DrawNth trigger_matches arm
        })
        .collect()
}

/// `draws_this_turn_at_event`: only meaningful for a `CommittedEvent::Draw`
/// (see `draws_this_turn_snapshot`'s doc for why this can't just read
/// `state` live) -- unused, and irrelevant, for every other event/condition
/// pairing.
/// How many times per turn a triggered ability may trigger, tracked in
/// `GameState::trigger_uses_v1`. `None` means unlimited.
pub(crate) fn per_turn_trigger_cap(condition: TriggerCondition) -> Option<u16> {
    match condition {
        TriggerCondition::ControllerAddedPlusOneCountersToSelf { max_per_turn } => max_per_turn,
        TriggerCondition::BecomesTargetOfControllerSpellOrAbilityFirstTimeEachTurn => Some(1),
        TriggerCondition::OtherControlledCreatureWithPowerAtMostEntersOncePerTurn(_) => Some(1),
        TriggerCondition::StandardV1(condition) => {
            crate::standard_cards_v1::trigger_limit_per_turn(condition)
        }
        _ => None,
    }
}

/// Rewind this move and all later moves of the same object in the undrained
/// batch. A flicker changes zones twice before the next trigger collection.
/// Draws and casts move the physical card without a separate ZoneChange.
pub(crate) fn generation_before_move(
    source: ObjectId,
    live_generation: u32,
    from_move: &[CommittedEvent],
) -> Option<u32> {
    let moves = from_move
        .iter()
        .filter(|event| match event {
            CommittedEvent::ZoneChange { object, .. }
            | CommittedEvent::Draw {
                object: Some(object),
                ..
            }
            | CommittedEvent::SpellCast { spell: object, .. } => *object == source,
            _ => false,
        })
        .count();
    live_generation.checked_sub(u32::try_from(moves).ok()?)
}

fn trigger_matches(
    cond: TriggerCondition,
    ev: &CommittedEvent,
    source: ObjectId,
    controller: PlayerId,
    state: &GameState,
    draws_this_turn_at_event: u32,
) -> bool {
    if cond == TriggerCondition::Attacks
        && (crate::vampire_gourmand_dispatch_v2::owns_definition(
            state.objects.get(source).card_def,
        ) || crate::high_society_hunter_v1::owns_definition(state.objects.get(source).card_def))
    {
        return false;
    }

    match (cond, ev) {
        // The shared discard transaction captures each original observer once.
        (TriggerCondition::OpponentDiscardsV72, _) => false,
        (TriggerCondition::ControllerDiscardsCardV1, _) => false,
        (
            TriggerCondition::TurnedFaceUp,
            CommittedEvent::TurnedFaceUp {
                object,
                zone_change_count,
            },
        ) => *object == source && state.objects.get(source).zone_change_count == *zone_change_count,
        (TriggerCondition::EtbAfterControllerAttackedThisTurn, event) => {
            battlefield_entry_object(event) == Some(source)
                && state.player_attacked_this_turn_v1(controller)
        }
        (TriggerCondition::ControllerGainsLife, event) => {
            crate::snack_wide_life_v59::positive_gain(event)
                .is_some_and(|(player, _)| player == controller)
        }
        (
            TriggerCondition::ControllerAddedPlusOneCountersToSelf { .. },
            CommittedEvent::PlusOneCountersAdded {
                object,
                zone_change_count,
                player,
                count,
                ..
            },
        ) => {
            *object == source
                && *zone_change_count == state.objects.get(source).zone_change_count
                && *player == controller
                && *count > 0
        }
        (TriggerCondition::AnotherControlledNonHydraCreatureGetsPlusOneCounters, event) => {
            crate::wildwood_scourge_v1::matches_counter_event(state, source, controller, event)
        }
        (TriggerCondition::ControlledLandEnters, event) => battlefield_entry_object(event)
            .is_some_and(|object| {
                state.objects.get(object).controller == controller
                    && crate::engine::object_has_type(state, object, CardType::Land)
            }),
        (
            TriggerCondition::ControllerDraws,
            CommittedEvent::Draw {
                player,
                object: Some(_),
            },
        ) => *player == controller,
        (
            TriggerCondition::CastCreatureSpellPowerAtLeast(minimum),
            CommittedEvent::SpellCast {
                spell,
                controller: caster,
            },
        ) => {
            *caster == controller
                && selected_spell_types(state, *spell).contains(&CardType::Creature)
                && crate::engine::effective_power(state, *spell) >= minimum
        }
        (
            TriggerCondition::CastCreatureSpell,
            CommittedEvent::SpellCast {
                spell,
                controller: caster,
            },
        ) => {
            *caster == controller
                && selected_spell_types(state, *spell)
                    .contains(&crate::card_def::CardType::Creature)
        }
        (
            TriggerCondition::OpponentCastsSpellV1,
            CommittedEvent::SpellCast {
                controller: caster, ..
            },
        ) => *caster == controller.opponent(),
        (
            TriggerCondition::CastSpell,
            CommittedEvent::SpellCast {
                controller: caster, ..
            },
        ) => *caster == controller,
        (
            TriggerCondition::CastSpellWithAnyColor(mask),
            CommittedEvent::SpellCast {
                spell,
                controller: caster,
            },
        ) => {
            let effective_mask = crate::text_color_change_v1::text_color_mask(state, source, mask);
            *caster == controller
                && crate::engine::object_color_mask(state, *spell) & effective_mask != 0
        }
        (
            TriggerCondition::CastSpellDuringOpponentsTurn,
            CommittedEvent::SpellCast {
                controller: caster, ..
            },
        ) => *caster == controller && state.active_player != controller,
        (
            TriggerCondition::CastSpellManaValueAtLeast(minimum),
            CommittedEvent::SpellCast {
                spell,
                controller: caster,
            },
        ) => {
            *caster == controller
                && state
                    .stack
                    .iter()
                    .find(|item| {
                        item.kind == crate::state::StackItemKind::Spell && item.source == *spell
                    })
                    .is_some_and(|item| {
                        crate::engine::stack_spell_mana_value(state, item) >= minimum
                    })
        }
        (TriggerCondition::AttacksIfControllerMostLife, event) => {
            trigger_matches(
                TriggerCondition::Attacks,
                event,
                source,
                controller,
                state,
                draws_this_turn_at_event,
            ) && state.players[controller.index()].life
                >= state.players[controller.opponent().index()].life
        }
        (TriggerCondition::AttacksPlayerWithMostLife, event) => {
            trigger_matches(
                TriggerCondition::Attacks,
                event,
                source,
                controller,
                state,
                draws_this_turn_at_event,
            ) && crate::standard_creatures_v1::attacks_player(state, source)
                && state.players[controller.opponent().index()].life
                    >= state.players[controller.index()].life
        }
        (TriggerCondition::ControlledArtifactEnters, event) => battlefield_entry_object(event)
            .is_some_and(|object| {
                state.objects.get(object).controller == controller
                    && crate::engine::object_has_type(state, object, CardType::Artifact)
            }),
        (TriggerCondition::ControlledCreatureEntersOutgrowingSource { another }, event) => {
            let Some(object) = battlefield_entry_object(event) else {
                return false;
            };
            let entrant = state.objects.get(object);
            (!another || object != source)
                && entrant.zone == Zone::Battlefield
                && entrant.controller == controller
                && crate::engine::object_has_type(state, object, CardType::Creature)
                && (crate::engine::effective_power(state, object)
                    > crate::engine::effective_power(state, source)
                    || crate::engine::effective_toughness(state, object)
                        > crate::engine::effective_toughness(state, source))
        }
        (
            TriggerCondition::OpponentDraws,
            CommittedEvent::Draw {
                player,
                object: Some(_),
            },
        ) => *player != controller,
        (TriggerCondition::OtherControlledCreatureEnters { subtype }, event) => {
            let Some(object) = battlefield_entry_object(event) else {
                return false;
            };
            let entrant = state.objects.get(object);
            object != source
                && entrant.controller == controller
                && crate::engine::object_has_type(state, object, CardType::Creature)
                && subtype.is_none_or(|subtype| {
                    subtype.is_in_subtype_ids(&crate::engine::effective_subtype_ids(state, object))
                })
        }
        (TriggerCondition::Etb, event) => battlefield_entry_object(event) == Some(source),
        (
            TriggerCondition::EtbControlsOtherSubtypeCount {
                subtype,
                minimum_count,
            },
            CommittedEvent::ZoneChange {
                object,
                to: Zone::Battlefield,
                ..
            },
        ) => {
            if *object != source {
                return false;
            }
            let count = state.players[controller.index()]
                .battlefield
                .iter()
                .copied()
                .filter(|candidate| *candidate != source)
                .filter(|candidate| {
                    subtype
                        .is_in_subtype_ids(&crate::engine::effective_subtype_ids(state, *candidate))
                })
                .count();
            count >= usize::from(minimum_count)
        }
        (
            TriggerCondition::EtbIfGraveyardCreatureCardsAtLeast(minimum_count),
            CommittedEvent::ZoneChange {
                object,
                to: Zone::Battlefield,
                ..
            },
        ) => {
            if *object != source {
                return false;
            }
            let count = state.players[controller.index()]
                .graveyard
                .iter()
                .filter(|&&id| {
                    let candidate = state.objects.get(id);
                    !candidate.v4.is_token
                        && crate::card_def::CARD_DEFS[candidate.card_def as usize]
                            .has_type(crate::card_def::CardType::Creature)
                })
                .count();
            count >= usize::from(minimum_count)
        }
        (
            TriggerCondition::ControlledCreatureWithSubtypeAttacks(subtype),
            CommittedEvent::DeclaredAttacker {
                source: attacker,
                source_zone_change_count,
                controller: event_controller,
            },
        ) => {
            *event_controller == controller
                && state.objects.try_get(*attacker).is_some_and(|o| {
                    o.zone == Zone::Battlefield
                        && o.zone_change_count == *source_zone_change_count
                        && crate::engine::has_effective_subtype(state, *attacker, subtype)
                })
        }
        (
            TriggerCondition::Attacks,
            CommittedEvent::DeclaredAttacker {
                source: event_source,
                source_zone_change_count,
                controller: event_controller,
            },
        ) => {
            *event_source == source
                && *event_controller == controller
                && state.objects.get(source).zone_change_count == *source_zone_change_count
        }
        (
            TriggerCondition::ControllerAttacks,
            CommittedEvent::ControllerAttacked {
                source: event_source,
                source_zone_change_count,
                controller: event_controller,
            },
        ) => {
            *event_source == source
                && *event_controller == controller
                && state.objects.get(source).zone_change_count == *source_zone_change_count
        }
        (
            TriggerCondition::ControllerAttacksWithAtLeastCreatures(minimum),
            CommittedEvent::ControllerAttacked {
                source: event_source,
                source_zone_change_count,
                controller: event_controller,
            },
        ) => {
            *event_source == source
                && *event_controller == controller
                && state.objects.get(source).zone_change_count == *source_zone_change_count
                && state.engine.combat.attackers.len() >= usize::from(minimum)
        }
        (
            TriggerCondition::ControllerAttacksWithSubtype(subtype),
            CommittedEvent::ControllerAttacked {
                source: event_source,
                source_zone_change_count,
                controller: event_controller,
            },
        ) => {
            *event_source == source
                && *event_controller == controller
                && state.objects.get(source).zone_change_count == *source_zone_change_count
                && state.engine.combat.attackers.iter().any(|&attacker| {
                    state.objects.get(attacker).controller == controller
                        && crate::engine::has_effective_subtype(state, attacker, subtype)
                })
        }
        (
            TriggerCondition::BeginningControllerEndStepIfCreatureDied,
            CommittedEvent::BeginningEndStep {
                active_player,
                creature_died_this_turn,
            },
        ) => *active_player == controller && *creature_died_this_turn,
        (
            TriggerCondition::BeginningAnyEndStepIfCreatureDied,
            CommittedEvent::BeginningEndStep {
                creature_died_this_turn,
                ..
            },
        ) => *creature_died_this_turn,
        (
            TriggerCondition::BeginningControllerEndStep,
            CommittedEvent::BeginningEndStep { active_player, .. },
        ) => *active_player == controller,
        (
            TriggerCondition::BeginningControllerEndStepAfterControllerAttackedThisTurn,
            CommittedEvent::BeginningEndStep { active_player, .. },
        ) => *active_player == controller && state.player_attacked_this_turn_v1(controller),
        (
            TriggerCondition::BeginningControllerEndStepIfOpponentLostLife,
            CommittedEvent::BeginningEndStep { active_player, .. },
        ) => {
            let _ = (active_player, controller);
            // Exact observers are captured before SBA and collected through their own journal.
            false
        }
        (TriggerCondition::BeginningEndStepAfterWarp, CommittedEvent::BeginningEndStep { .. }) => {
            state.objects.get(source).v4.warped_v1
        }
        (TriggerCondition::DealsDamage, CommittedEvent::Damage { source: s, .. }) => *s == source,
        (
            TriggerCondition::AttacksWithControllerGraveyardCardCountAtLeast(minimum),
            CommittedEvent::DeclaredAttacker {
                source: event_source,
                source_zone_change_count,
                controller: event_controller,
            },
        ) => {
            *event_source == source
                && *event_controller == controller
                && state.objects.get(source).zone_change_count == *source_zone_change_count
                && crate::effect::controller_graveyard_card_count(state, controller)
                    >= usize::from(minimum)
        }
        (
            TriggerCondition::AttacksWhileControllerHasPowerFourCreature,
            CommittedEvent::DeclaredAttacker {
                source: event_source,
                source_zone_change_count,
                controller: event_controller,
            },
        ) => {
            *event_source == source
                && *event_controller == controller
                && state.objects.get(source).zone_change_count == *source_zone_change_count
                && state.players[controller.index()]
                    .battlefield
                    .iter()
                    .copied()
                    .any(|object| {
                        let live = state.objects.get(object);
                        live.zone == Zone::Battlefield
                            && live.controller == controller
                            && crate::engine::object_has_type(state, object, CardType::Creature)
                            && crate::engine::effective_power(state, object) >= 4
                    })
        }
        (
            TriggerCondition::DealsCombatDamageToPlayer,
            CommittedEvent::CombatDamageToPlayer {
                source: event_source,
                source_zone_change_count,
                ..
            },
        ) => {
            *event_source == source
                && state.objects.get(source).zone_change_count == *source_zone_change_count
        }
        (
            TriggerCondition::EquippedCreatureDealsCombatDamageToPlayer,
            CommittedEvent::CombatDamageToPlayer {
                source: event_source,
                source_zone_change_count,
                ..
            },
        ) => {
            state.objects.get(source).v4.attached_to
                == Some(crate::state::ObjectLinkV4 {
                    object: *event_source,
                    zone_change_count: *source_zone_change_count,
                })
        }
        (
            TriggerCondition::CastInstantOrSorcery,
            CommittedEvent::SpellCast {
                spell,
                controller: caster,
            },
        ) => {
            *caster == controller && {
                let types = selected_spell_types(state, *spell);
                types.contains(&crate::card_def::CardType::Instant)
                    || types.contains(&crate::card_def::CardType::Sorcery)
            }
        }
        (
            TriggerCondition::CastNoncreatureSpell,
            CommittedEvent::SpellCast {
                spell,
                controller: caster,
            },
        ) => {
            *caster == controller
                && !selected_spell_types(state, *spell)
                    .contains(&crate::card_def::CardType::Creature)
        }
        (
            TriggerCondition::CastNoncreatureOrSubtype(subtype),
            CommittedEvent::SpellCast {
                spell,
                controller: caster,
            },
        ) => {
            *caster == controller
                && (!selected_spell_types(state, *spell).contains(&CardType::Creature)
                    || selected_spell_has_subtype(state, *spell, subtype))
        }
        (
            TriggerCondition::CastSelf,
            CommittedEvent::SpellCast {
                spell,
                controller: caster,
            },
        ) => *spell == source && *caster == controller,
        (
            TriggerCondition::DrawNth(n),
            CommittedEvent::Draw {
                player,
                object: Some(_),
            },
        ) => *player == controller && draws_this_turn_at_event == n,
        (
            // DiesWithoutCounters checks its counter snapshot when the
            // source contract for this particular death is built.
            TriggerCondition::LeftBattlefieldToGraveyard | TriggerCondition::DiesWithoutCounters,
            CommittedEvent::ZoneChange {
                object,
                from: Zone::Battlefield,
                to: Zone::Graveyard,
                ..
            },
        ) => *object == source,
        (
            TriggerCondition::LeftBattlefield,
            CommittedEvent::ZoneChange {
                object,
                from: Zone::Battlefield,
                ..
            },
        ) => *object == source,
        (TriggerCondition::DiesUnlessSubtype(_), _) => false,
        (
            TriggerCondition::SacrificeAnotherWithSubtype(subtype),
            CommittedEvent::Sacrificed {
                object,
                controller_before,
                effective_subtype_ids_before,
            },
        ) => {
            *object != source
                && *controller_before == controller
                && subtype.is_in_subtype_ids(effective_subtype_ids_before)
        }
        (
            TriggerCondition::SacrificeAnotherPermanent,
            CommittedEvent::Sacrificed {
                object,
                controller_before,
                ..
            },
        ) => *object != source && *controller_before == controller,
        (
            TriggerCondition::BeginningOfUpkeep { controller_only },
            CommittedEvent::UpkeepBegan { player },
        ) => !controller_only || *player == controller,
        (
            TriggerCondition::ControllerCommitsCrime,
            CommittedEvent::CrimeCommitted { player, .. },
        ) => *player == controller,
        (
            TriggerCondition::ControlledCreatureOrCreatureSpellBecomesTargetOfOpponent,
            CommittedEvent::Targeted {
                target,
                target_zone_change_count,
                targeting_controller,
                ..
            },
        ) => {
            *targeting_controller != controller
                && state.objects.try_get(*target).is_some_and(|object| {
                    object.controller == controller
                        && object.zone_change_count == *target_zone_change_count
                        && match object.zone {
                            Zone::Battlefield => {
                                crate::engine::object_has_type(state, *target, CardType::Creature)
                            }
                            Zone::Stack => {
                                selected_spell_types(state, *target).contains(&CardType::Creature)
                            }
                            _ => false,
                        }
                })
        }
        (
            TriggerCondition::ControlledCreatureBecomesTargetOfOpponent,
            CommittedEvent::Targeted {
                target,
                target_zone_change_count,
                targeting_controller,
                ..
            },
        ) => {
            *targeting_controller != controller
                && state.objects.try_get(*target).is_some_and(|object| {
                    object.zone == Zone::Battlefield
                        && object.controller == controller
                        && object.zone_change_count == *target_zone_change_count
                })
                && crate::engine::object_has_type(
                    state,
                    *target,
                    crate::card_def::CardType::Creature,
                )
        }
        (
            TriggerCondition::ControllerCastsSecondSpellEachTurn,
            CommittedEvent::SpellCast {
                controller: caster, ..
            },
        ) => *caster == controller && state.players[caster.index()].spells_cast_this_turn == 2,
        (
            TriggerCondition::BeginningControllerEndStepWithTimeCounter,
            CommittedEvent::BeginningEndStep { active_player, .. },
        ) => *active_player == controller && state.objects.get(source).v4.time_counters_v1 > 0,
        (
            TriggerCondition::DiesIfWasCreature,
            CommittedEvent::ZoneChange {
                object,
                from: Zone::Battlefield,
                to: Zone::Graveyard,
                ..
            },
        ) => *object == source && source_was_creature_before_leaving(state, source),
        (
            TriggerCondition::ControlledCreatureDealsCombatDamageToPlayer,
            CommittedEvent::CombatDamageToPlayer {
                source: damage_source,
                ..
            },
        ) => state.objects.try_get(*damage_source).is_some_and(|object| {
            object.controller == controller
                && crate::engine::object_has_type(
                    state,
                    *damage_source,
                    crate::card_def::CardType::Creature,
                )
        }),
        (
            TriggerCondition::OtherControlledCreatureWithPowerAtMostEntersOncePerTurn(maximum),
            event,
        ) => battlefield_entry_object(event).is_some_and(|object| {
            object != source
                && state.objects.get(object).controller == controller
                && state.objects.get(object).zone == Zone::Battlefield
                && crate::engine::object_has_type(
                    state,
                    object,
                    crate::card_def::CardType::Creature,
                )
                && crate::engine::effective_power(state, object) <= maximum
        }),
        (
            TriggerCondition::BeginningOfControllerCombat,
            CommittedEvent::BeginningOfCombat { active_player },
        ) => *active_player == controller,
        (
            TriggerCondition::BeginningControllerCombatWithCreaturePowerAtLeast(minimum),
            CommittedEvent::BeginningOfCombat { active_player },
        ) => {
            *active_player == controller
                && state.players[controller.index()]
                    .battlefield
                    .iter()
                    .copied()
                    .any(|object| {
                        crate::engine::object_has_type(state, object, CardType::Creature)
                            && crate::engine::effective_power(state, object) >= minimum
                    })
        }
        (
            TriggerCondition::BeginningControllerCombatWithOtherCreaturePowerAtLeast(minimum),
            CommittedEvent::BeginningOfCombat { active_player },
        ) => {
            *active_player == controller
                && crate::effect::controls_other_incarnation_creature_power_at_least(
                    state,
                    controller,
                    source,
                    state.objects.get(source).zone_change_count,
                    minimum,
                )
        }
        (
            TriggerCondition::BeginningEndStepAfterUnearth,
            CommittedEvent::BeginningEndStep { .. },
        ) => state.objects.get(source).v4.unearthed_v1 && first_unearth_end_step(state, source),
        (
            TriggerCondition::BeginningControllerEndStepIfDescended,
            CommittedEvent::BeginningEndStep { active_player, .. },
        ) => *active_player == controller && controller_descended_this_turn(state, controller),
        (
            TriggerCondition::TransformsIntoFrontFace,
            CommittedEvent::Transformed {
                object,
                face_index: 0,
            },
        ) => *object == source,
        (
            TriggerCondition::AttacksWithGreaterPowerAttacker,
            CommittedEvent::DeclaredAttacker {
                source: event_source,
                source_zone_change_count,
                controller: event_controller,
            },
        ) => {
            *event_source == source
                && *event_controller == controller
                && state.objects.get(source).zone_change_count == *source_zone_change_count
                && {
                    let power = crate::engine::effective_power(state, source);
                    state.engine.combat.attackers.iter().any(|&other| {
                        other != source && crate::engine::effective_power(state, other) > power
                    })
                }
        }
        (
            TriggerCondition::BecomesPlotted,
            CommittedEvent::ZoneChange {
                object,
                from: Zone::Hand,
                to: Zone::Exile,
                ..
            },
        ) => {
            *object == source && state.objects.get(source).plotted_turn == Some(state.turn_key_v1())
        }
        (
            TriggerCondition::BecomesTargetOfControllerSpellOrAbilityFirstTimeEachTurn,
            CommittedEvent::Targeted {
                target,
                target_zone_change_count,
                targeting_controller,
                ..
            },
        ) => {
            *target == source
                && *target_zone_change_count == state.objects.get(source).zone_change_count
                && *targeting_controller == controller
        }
        // Matched against the whole event batch before this is called.
        (TriggerCondition::StandardV1(_), _) => true,
        _ => false,
    }
}

/// 603.3b: each player puts triggered abilities they control on the stack
/// in an order of their choice, in APNAP order (active player's group
/// first). This only groups; a real per-player choice within a group of 2+
/// is `engine::Decision::OrderTriggers`.
pub fn order_apnap(triggers: Vec<PendingTrigger>, active_player: PlayerId) -> Vec<PendingTrigger> {
    let (mut active, mut other): (Vec<_>, Vec<_>) = triggers
        .into_iter()
        .partition(|t| t.controller == active_player);
    active.append(&mut other);
    active
}

/// An `actor_visible_ordinal`/registry `visible_ordinal` value that is
/// provably greater than any ordinal a *real* `HistoricalPublicSource` row
/// can carry for this exact state, on both the action side
/// (`rl_session/flat_action_v3.rs`'s `extension_object`, which assigns a
/// `PendingEffect`-context row the position of its entry within
/// `PolicyObservationExtensionsV6::historical_public_sources`, 0-based) and
/// the registry side (`flat_policy_v2.rs`'s `register_extensions_v3`,
/// which assigns `add_validated_historical_source_v3` the row's *raw*
/// `Stack { stack_index }` -- up to `state.stack.len() - 1`, with possible
/// gaps wherever an intervening item is a spell -- or, for the single
/// `PendingEffect` row, `state.stack.len()` itself).
///
/// The real ordinals used by either mechanism therefore never exceed
/// `state.stack.len()`; `1 + state.stack.len()` is strictly greater than
/// every one of them regardless of stack shape (how many real rows exist,
/// which raw stack indices they occupy, or whether a `PendingEffect` row
/// is present), so a pending-trigger-derived row built from it can never
/// collide -- neither in the registry's own `(group, visible_ordinal)`
/// uniqueness the tensorizer enforces
/// (`native_flat_tensorizer_v2.rs`'s `build_object_projection_for_rows_v2`,
/// `NativeFlatTensorErrorV2::ObjectOrder`) nor in the action-side
/// `v3_action_objects` authority match. This is a safe upper bound, not an
/// attempt to reproduce `rl.rs`'s `policy_observation_extensions_v6` row
/// count: it does not need to match the real ordinal namespace, only to
/// stay outside it.
pub(crate) fn historical_public_source_ordinal_ceiling_v1(
    state: &crate::state::GameState,
) -> Option<u32> {
    u32::try_from(state.stack.len()).ok()?.checked_add(1)
}

/// V4 fresh-lineage helper, additive beside [`pending_trigger_choose_targets_gate_v1`]
/// (which stays exactly as committed for the V3/frozen path). Factors out
/// only the *hiddenness* half of that gate's predicate -- the trigger's live
/// `source` sits in a zone `pending.controller` cannot resolve it from
/// without prior knowledge, and carries no matching knowledge entry for its
/// exact live incarnation -- without the ChooseTargets-only decision-shape
/// constraints (`pending_triggers[0]`, `target_spec`/`targets` length, APNAP
/// group ordering). The V7 observation-extensions producer
/// (`policy_observation_v7::policy_observation_extensions_v7`) and the V4
/// action-slice component resolver (`rl_session::flat_action_v4`) both call
/// this instead of re-deriving the check, so the two layers cannot
/// independently drift, mirroring how both V3 layers already share
/// [`pending_trigger_choose_targets_gate_v1`] itself.
///
/// Two hidden shapes are recognized:
///
/// - `Zone::Library`: `EffectOp::ShuffleTriggerSourceIntoOwnersLibrary`'s
///   shape (the original case this helper covered). Checked against
///   `state.library_knowledge[pending.controller][live.owner]`.
/// - `Zone::Hand` with `live.owner != pending.controller`: the Initiative
///   mechanic's shape (real gameplay: campaign yardstick-cumulative3-b-001,
///   chunk-13-end-seat0, matches[10], Elves vs Terror, match seed
///   3641832355271763964, game 2, step 414). `event::log_initiative_trigger`
///   freezes the granting permanent's identity into `PendingTrigger::source`/
///   `source_contract` but reassigns `controller` to whichever player
///   currently holds the initiative (its own `source.controller = player`),
///   which can differ from the granting permanent's owner once the
///   initiative transfers to an opponent via combat damage
///   (`engine::deal_combat_damage`'s `InitiativeTriggerKindV1::CombatTransfer`).
///   The granting permanent itself is free to return to its owner's hand
///   through any unrelated effect in the meantime, which is exactly the
///   production shape: Avenging Hunter granted the initiative, Terror later
///   took it via combat damage, and Avenging Hunter itself was back in
///   Elves' hand by the time Terror's own frozen-source Undercity trigger
///   needed a target. Checked against
///   `state.hand_knowledge[pending.controller][live.owner]`, the same
///   knowledge table the ordinary `KnownOpponentHand` action-object arm
///   already consults (`rl_session::known_opponent_hand_canonical_ordinal_v1`),
///   so a genuinely revealed hand card still resolves through the ordinary
///   path instead of this fallback.
///
/// A same-controller hand (`live.owner == pending.controller`) is never
/// hidden: that is the ordinary `SelfHand` arm's business, which needs no
/// knowledge table at all.
///
/// Returns `false` (never hidden) when `pending.source` is not a live
/// object at all -- a defensive default, not a case any real caller should
/// ever hit for a `PendingTrigger` still present in `state.engine.pending_triggers`.
pub(crate) fn pending_trigger_hidden_source_v1(
    state: &crate::state::GameState,
    pending: &PendingTrigger,
) -> bool {
    let Some(live) = state.objects.try_get(pending.source) else {
        return false;
    };
    match live.zone {
        Zone::Library => !state.library_knowledge[pending.controller.index()][live.owner.index()]
            .iter()
            .any(|entry| {
                entry.object == pending.source && entry.zone_change_count == live.zone_change_count
            }),
        Zone::Hand if live.owner != pending.controller => !state.hand_knowledge
            [pending.controller.index()][live.owner.index()]
        .iter()
        .any(|entry| {
            entry.object == pending.source && entry.zone_change_count == live.zone_change_count
        }),
        _ => false,
    }
}

/// Whether `pending.source` has ceased to exist (111.8/704.5d: a token that
/// left the battlefield, for example by dying before its triggers were
/// placed). `event::cease_to_exist` removes the object from its zone list but
/// keeps its record and zone, so no ordinary zone lookup can name it, and the
/// observation already projects the source as unknown (`rl.rs`'s
/// `visible_card_ref` requires zone-list membership). The stack is excluded:
/// its membership rules (a resolving spell popped before an optional cost)
/// belong to the stack-ordinal resolver.
///
/// Real gameplay (V4 self-play, Wildfire vs Affinity, seed
/// 7167950909562342456, step 219): two Black Mage's Rods on one Hero token,
/// both granted triggers from one noncreature spell, the token dead before
/// `Decision::OrderTriggers`.
pub(crate) fn pending_trigger_ceased_source_v1(
    state: &crate::state::GameState,
    pending: &PendingTrigger,
) -> bool {
    let Some(live) = state.objects.try_get(pending.source) else {
        return false;
    };
    let id = pending.source;
    let member = match live.zone {
        Zone::Library => state.players[live.owner.index()].library.contains(&id),
        Zone::Hand => state.players[live.owner.index()].hand.contains(&id),
        Zone::Battlefield => state.players[live.controller.index()]
            .battlefield
            .contains(&id),
        Zone::Graveyard => state.players[live.owner.index()].graveyard.contains(&id),
        Zone::Exile => state.exile.contains(&id),
        Zone::Command => state.command.contains(&id),
        Zone::Stack => true,
    };
    !member
}

/// V4 only: a pending trigger whose live source no ordinary zone lookup can
/// name, hidden ([`pending_trigger_hidden_source_v1`]) or ceased
/// ([`pending_trigger_ceased_source_v1`]). Such a source is named by its
/// frozen `source_contract` and gets a `PendingTrigger { position }` row.
/// The frozen V3 gate keeps using the hidden predicate alone.
pub(crate) fn pending_trigger_frozen_source_v4(
    state: &crate::state::GameState,
    pending: &PendingTrigger,
) -> bool {
    pending_trigger_hidden_source_v1(state, pending)
        || pending_trigger_ceased_source_v1(state, pending)
}

/// Whether the currently active decision is `Decision::ChooseTargets` for
/// `pending_triggers[0]` (`engine.rs`'s `drain_pending_triggers_or_decide`
/// never surfaces that decision for any other pending trigger), and, if
/// so, that trigger's live `source`, its frozen `source_contract`
/// (`PendingTrigger::source_contract` -- the identity
/// `EffectOp::ShuffleTriggerSourceIntoOwnersLibrary`, `effect.rs`, leaves
/// behind once the live object has moved into its owner's library), and
/// the exact ordinal a `HistoricalPublicSource`-tagged reference to it
/// must carry: [`historical_public_source_ordinal_ceiling_v1`] (an ordinal
/// no real historical row can ever carry, for any stack shape) plus this
/// trigger's own position in `pending_triggers` (always `0` today, since
/// only `pending_triggers[0]` can ever reach this gate, but named
/// explicitly so a second simultaneous, equally-hidden trigger could not
/// silently collide with the first if a future change ever let this gate
/// consider a later position).
///
/// This is the single gate predicate shared by the V3 action-slice
/// encoder (`rl_session.rs`'s `flat_visible_action_object_components_v1`,
/// layer A, which describes the hidden reference using the returned
/// contract and ordinal) and the V3 scoring reconciliation
/// (`flat_policy_v2.rs`'s
/// `append_pending_trigger_frozen_source_authority_v3`, layer B, which
/// registers and authorizes that description against the registry). Both
/// call this helper instead of re-deriving the gate or the ordinal
/// themselves, so the two layers cannot independently drift.
///
/// Returns `None` when there is no pending trigger, when the leading
/// same-controller group still needs `Decision::OrderTriggers` instead
/// (2+ pending triggers, not yet placement-ordered), when
/// `pending_triggers[0]` already has enough targets (so whatever decision
/// is active, it is not this one), when that trigger lost its
/// `source_contract`, or -- critically -- when the trigger's live source
/// is not actually hidden: its live object must be in `Zone::Library`
/// *and* `state.library_knowledge[controller][owner]` must carry no entry
/// for its exact live incarnation. Decision shape alone (a `ChooseTargets`
/// for `pending_triggers[0]` with a `source_contract`) is not enough --
/// every pending trigger with any targeted effect carries a
/// `source_contract` (`PendingTrigger::source_contract`'s doc), including
/// ordinary triggers whose source never left the battlefield and
/// leaves-the-battlefield triggers whose frozen contract deliberately
/// freezes the zone and generation immediately before that particular
/// departure even though the source is now public in the graveyard. Only
/// `pending_triggers[0]` is ever considered, so no previously-succeeding
/// decision -- an `OrderTriggers` decision, a `ChooseTargets` for a
/// trigger whose source is still visible on the battlefield or in the
/// graveyard, or a `ChooseTargets` for a trigger whose source is in the
/// library but already known to its controller through
/// `library_knowledge` -- can gain a row through this gate.
pub(crate) fn pending_trigger_choose_targets_gate_v1(
    state: &crate::state::GameState,
) -> Option<(crate::ids::ObjectId, AbilitySourceContractV4, u32)> {
    let pending_triggers = &state.engine.pending_triggers;
    let first = pending_triggers.first()?;
    let controller = first.controller;
    let group_len = pending_triggers
        .iter()
        .take_while(|trigger| trigger.controller == controller)
        .count();
    let group_is_ordered = pending_triggers[..group_len]
        .iter()
        .all(|trigger| trigger.placement_ordered);
    if group_len >= 2 && !group_is_ordered {
        // `Decision::OrderTriggers` is active instead, not `ChooseTargets`.
        return None;
    }
    let trigger_position: u32 = 0;
    let pending = &pending_triggers[0];
    let need = crate::engine::target_count(pending.target_spec);
    if pending.targets.len() >= usize::from(need) {
        return None;
    }
    let contract = pending.source_contract?;
    let live = state.objects.try_get(pending.source)?;
    if live.zone != Zone::Library {
        // Resolvable through the ordinary path (battlefield, graveyard,
        // exile, stack, or a revealed hand) -- not this gate's business.
        return None;
    }
    let known = state.library_knowledge[pending.controller.index()][live.owner.index()]
        .iter()
        .any(|entry| {
            entry.object == pending.source && entry.zone_change_count == live.zone_change_count
        });
    if known {
        // In the library, but the controller already knows exactly where
        // -- the ordinary `KnownSelfLibrary`/`KnownOpponentLibrary` path
        // resolves it without help.
        return None;
    }
    let ordinal =
        historical_public_source_ordinal_ceiling_v1(state)?.checked_add(trigger_position)?;
    Some((pending.source, contract, ordinal))
}

pub(crate) fn kellan_impulse_effect() -> EffectOp {
    EffectOp::ImpulseDraw {
        count: 1,
        duration: crate::effect::ImpulseDuration::EndOfTurn,
    }
}
/// This definition is active only while Kellan retains its granted ability.
const KELLAN_TRIGGERS: [TriggeredAbilityDef; 1] = [TriggeredAbilityDef {
    condition: TriggerCondition::DealsCombatDamageToPlayer,
    ..etb_trigger(kellan_impulse_effect)
}];

#[cfg(all(
    test,
    feature = "limited-fdn-fixtures",
    not(feature = "standard-magezero-fixtures")
))]
#[path = "searslicer_goblin_tests.rs"]
mod searslicer_goblin_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ids::PlayerId;
    use crate::state::GameState;

    #[test]
    #[cfg(all(
        feature = "limited-fdn-fixtures",
        not(feature = "standard-magezero-fixtures")
    ))]
    fn raid_entry_predicate_uses_actual_declarations_and_the_captured_controller() {
        use crate::engine::{self, Action};
        use crate::policy_observation_v6::tests::{put, ready_state_for};
        use crate::state::Step;
        for actor in [PlayerId::P0, PlayerId::P1] {
            let mut state = ready_state_for(actor);
            let attacker = put(&mut state, actor, "Guttersnipe", Zone::Battlefield);
            let entrant = put(&mut state, actor, "Guttersnipe", Zone::Hand);
            state.step = Step::DeclareAttackers;
            engine::issue_and_step_for_test(&mut state, Action::DeclareAttackers(vec![attacker]))
                .unwrap();
            crate::event::propose_and_commit(
                &mut state,
                crate::event::ProposedEvent::zone_change(entrant, Zone::Battlefield),
            );
            let entry = state
                .engine
                .event_log
                .iter()
                .find(|event| battlefield_entry_object(event) == Some(entrant))
                .unwrap();
            let condition = TriggerCondition::EtbAfterControllerAttackedThisTurn;
            assert!(trigger_matches(condition, entry, entrant, actor, &state, 0));
            assert!(!trigger_matches(
                condition, entry, attacker, actor, &state, 0
            ));
            assert!(!trigger_matches(
                condition,
                entry,
                entrant,
                actor.opponent(),
                &state,
                0
            ));
            state.players[actor.index()]
                .battlefield
                .retain(|&id| id != entrant);
            state.players[actor.opponent().index()]
                .battlefield
                .push(entrant);
            state.objects.get_mut(entrant).controller = actor.opponent();
            put(&mut state, actor, "Forest", Zone::Library);
            put(&mut state, actor, "Forest", Zone::Library);
            put(&mut state, actor.opponent(), "Forest", Zone::Library);
            let before = state.players[actor.index()].hand.len();
            let ctx = crate::effect::ExecCtx::no_targets(entrant, actor);
            crate::effect::execute(&skyship_buccaneer_effect(), &ctx, &mut state);
            assert_eq!(state.players[actor.index()].hand.len(), before + 1);
            let mut stale: GameState =
                serde_json::from_slice(&serde_json::to_vec(&state).unwrap()).unwrap();
            let original_turn = stale.turn;
            let original_attack = stale.attack_declaration_turn_v1;
            for _ in 0..48 {
                match engine::advance_until_decision(&mut stale) {
                    engine::Decision::CastSpellOrPass { .. } => {}
                    engine::Decision::DeclareBlockers { .. } => {
                        engine::issue_and_step_for_test(
                            &mut stale,
                            Action::DeclareBlockers(Vec::new()),
                        )
                        .unwrap();
                        continue;
                    }
                    engine::Decision::DeclareAttackers { .. } => {
                        engine::issue_and_step_for_test(
                            &mut stale,
                            Action::DeclareAttackers(Vec::new()),
                        )
                        .unwrap();
                        continue;
                    }
                    other => panic!("unexpected real Raid turn transition {other:?}"),
                }
                if stale.turn != original_turn {
                    break;
                }
                engine::issue_and_step_for_test(&mut stale, Action::Pass).unwrap();
            }
            assert_ne!(stale.turn, original_turn);
            assert!(stale.attack_declaration_turn_v1.is_none());
            // Only stale Raid evidence is restored. The genuine life-loss and
            // turn ledgers must remain valid at this actual new turn.
            stale.attack_declaration_turn_v1 = original_attack;
            let before = stale.diagnostic_state_hash();
            crate::effect::execute(&skyship_buccaneer_effect(), &ctx, &mut stale);
            assert_eq!(stale.diagnostic_state_hash(), before);
        }
    }

    #[test]
    #[cfg(feature = "limited-fdn-fixtures")]
    fn raid_empty_declaration_cannot_capture_or_resolve_a_draw() {
        use crate::engine::{self, Action};
        use crate::policy_observation_v6::tests::{put, ready_state_for};
        use crate::state::Step;
        for actor in [PlayerId::P0, PlayerId::P1] {
            let mut state = ready_state_for(actor);
            state.step = Step::DeclareAttackers;
            engine::issue_and_step_for_test(&mut state, Action::DeclareAttackers(vec![])).unwrap();
            let source = put(&mut state, actor, "Guttersnipe", Zone::Hand);
            crate::event::propose_and_commit(
                &mut state,
                crate::event::ProposedEvent::zone_change(source, Zone::Battlefield),
            );
            let entry = state
                .engine
                .event_log
                .iter()
                .find(|event| battlefield_entry_object(event) == Some(source))
                .unwrap();
            assert!(!trigger_matches(
                TriggerCondition::EtbAfterControllerAttackedThisTurn,
                entry,
                source,
                actor,
                &state,
                0
            ));
            let before = state.diagnostic_state_hash();
            let ctx = crate::effect::ExecCtx::no_targets(source, actor);
            crate::effect::execute(&skyship_buccaneer_effect(), &ctx, &mut state);
            assert_eq!(state.diagnostic_state_hash(), before);
        }
    }

    #[test]
    #[cfg(any(
        feature = "standard-magezero-fixtures",
        feature = "limited-fdn-fixtures"
    ))]
    fn other_power_combat_event_is_emitted_by_real_step_progression() {
        let forest = crate::card_def::card_id_by_name("Forest").unwrap();
        for player in [PlayerId::P0, PlayerId::P1] {
            let mut state = GameState::new_from_libraries_with_starting_player_v1(
                &[forest; 40],
                &[forest; 40],
                |_| "Forest".into(),
                1113,
                player,
            );
            state.step = crate::state::Step::Main1;
            for _ in 0..8 {
                let decision = crate::engine::advance_until_decision(&mut state);
                if state.step == crate::state::Step::BeginCombat {
                    break;
                }
                assert!(matches!(
                    decision,
                    crate::engine::Decision::CastSpellOrPass { .. }
                ));
                crate::engine::issue_and_step_for_test(&mut state, crate::engine::Action::Pass)
                    .unwrap();
            }
            assert_eq!(state.step, crate::state::Step::BeginCombat);
            assert_eq!(state.engine.event_history.iter().filter(|event| {
                matches!(event, CommittedEvent::BeginningOfCombat { active_player } if *active_player == player)
            }).count(), 1);
        }
    }

    #[test]
    fn other_power_combat_gate_uses_live_control_and_source_incarnation() {
        let elf = crate::card_def::card_id_by_name("Llanowar Elves").unwrap();
        for controller in [PlayerId::P0, PlayerId::P1] {
            let mut state =
                GameState::new_from_libraries(&[elf; 4], &[elf; 4], |_| "elf".into(), 1112);
            let source = state.players[controller.index()].library[0];
            let own = state.players[controller.index()].library[1];
            let opposing = state.players[controller.opponent().index()].library[0];
            for object in [source, own, opposing] {
                crate::event::propose_and_commit(
                    &mut state,
                    crate::event::ProposedEvent::zone_change(object, Zone::Battlefield),
                );
            }
            state.objects.get_mut(source).counters.plus1_plus1 = 3;
            state.objects.get_mut(opposing).counters.plus1_plus1 = 3;
            let event = CommittedEvent::BeginningOfCombat {
                active_player: controller,
            };
            let condition =
                TriggerCondition::BeginningControllerCombatWithOtherCreaturePowerAtLeast(4);
            assert!(!trigger_matches(
                condition, &event, source, controller, &state, 0
            ));
            state.objects.get_mut(own).counters.plus1_plus1 = 2;
            assert!(!trigger_matches(
                condition, &event, source, controller, &state, 0
            ));
            state.objects.get_mut(own).counters.plus1_plus1 = 3;
            assert!(trigger_matches(
                condition, &event, source, controller, &state, 0
            ));
            assert!(!trigger_matches(
                condition,
                &CommittedEvent::BeginningOfCombat {
                    active_player: controller.opponent()
                },
                source,
                controller,
                &state,
                0
            ));
            // Arena state is authoritative even when a cached battlefield list is stale.
            state.players[controller.index()]
                .battlefield
                .retain(|id| *id != own);
            assert!(trigger_matches(
                condition, &event, source, controller, &state, 0
            ));
            state.objects.get_mut(own).controller = controller.opponent();
            assert!(!trigger_matches(
                condition, &event, source, controller, &state, 0
            ));
            state.objects.get_mut(own).controller = controller;
            state.players[controller.index()].battlefield.push(own);
            crate::event::propose_and_commit(
                &mut state,
                crate::event::ProposedEvent::zone_change(own, Zone::Graveyard),
            );
            assert!(!trigger_matches(
                condition, &event, source, controller, &state, 0
            ));
            let generation = state.objects.get(source).zone_change_count;
            crate::event::propose_and_commit(
                &mut state,
                crate::event::ProposedEvent::zone_change(source, Zone::Hand),
            );
            crate::event::propose_and_commit(
                &mut state,
                crate::event::ProposedEvent::zone_change(source, Zone::Battlefield),
            );
            state.objects.get_mut(source).counters.plus1_plus1 = 3;
            assert!(
                crate::effect::controls_other_incarnation_creature_power_at_least(
                    &state, controller, source, generation, 4
                )
            );
            assert!(!trigger_matches(
                condition, &event, source, controller, &state, 0
            ));
            let replay: GameState =
                serde_json::from_slice(&serde_json::to_vec(&state).unwrap()).unwrap();
            assert!(
                crate::effect::controls_other_incarnation_creature_power_at_least(
                    &replay, controller, source, generation, 4
                )
            );
        }
    }

    #[test]
    fn ferocious_attack_gate_counts_live_controlled_effective_power_including_source() {
        let elf = crate::card_def::card_id_by_name("Llanowar Elves").unwrap();
        for controller in [PlayerId::P0, PlayerId::P1] {
            let mut state =
                GameState::new_from_libraries(&[elf; 4], &[elf; 4], |_| "elf".into(), 1110);
            let source = state.players[controller.index()].library[0];
            let own = state.players[controller.index()].library[1];
            let opposing = state.players[controller.opponent().index()].library[0];
            for object in [source, own, opposing] {
                crate::event::propose_and_commit(
                    &mut state,
                    crate::event::ProposedEvent::zone_change(object, Zone::Battlefield),
                );
            }
            let event = CommittedEvent::DeclaredAttacker {
                source,
                source_zone_change_count: state.objects.get(source).zone_change_count,
                controller,
            };
            state.objects.get_mut(opposing).counters.plus1_plus1 = 3;
            for (source_counters, own_counters, expected) in
                [(0, 0, false), (0, 2, false), (0, 3, true), (3, 0, true)]
            {
                state.objects.get_mut(source).counters.plus1_plus1 = source_counters;
                state.objects.get_mut(own).counters.plus1_plus1 = own_counters;
                let replay: GameState =
                    serde_json::from_slice(&serde_json::to_vec(&state).unwrap()).unwrap();
                for candidate in [&state, &replay] {
                    assert_eq!(
                        trigger_matches(
                            TriggerCondition::AttacksWhileControllerHasPowerFourCreature,
                            &event,
                            source,
                            controller,
                            candidate,
                            0
                        ),
                        expected
                    );
                    assert!(!trigger_matches(
                        TriggerCondition::AttacksWhileControllerHasPowerFourCreature,
                        &event,
                        own,
                        controller,
                        candidate,
                        0
                    ));
                    assert!(!trigger_matches(
                        TriggerCondition::AttacksWhileControllerHasPowerFourCreature,
                        &event,
                        source,
                        controller.opponent(),
                        candidate,
                        0
                    ));
                }
            }
            state.objects.get_mut(source).counters.plus1_plus1 = 0;
            state.objects.get_mut(own).counters.plus1_plus1 = 3;
            // Control changes are represented in both physical battlefield vectors.
            state.players[controller.index()]
                .battlefield
                .retain(|id| *id != own);
            state.players[controller.opponent().index()]
                .battlefield
                .push(own);
            state.objects.get_mut(own).controller = controller.opponent();
            assert!(!trigger_matches(
                TriggerCondition::AttacksWhileControllerHasPowerFourCreature,
                &event,
                source,
                controller,
                &state,
                0
            ));
            state.objects.get_mut(source).counters.plus1_plus1 = 3;
            crate::event::propose_and_commit(
                &mut state,
                crate::event::ProposedEvent::zone_change(source, Zone::Hand),
            );
            crate::event::propose_and_commit(
                &mut state,
                crate::event::ProposedEvent::zone_change(source, Zone::Battlefield),
            );
            state.objects.get_mut(source).counters.plus1_plus1 = 3;
            assert!(!trigger_matches(
                TriggerCondition::AttacksWhileControllerHasPowerFourCreature,
                &event,
                source,
                controller,
                &state,
                0
            ));
        }
    }

    #[test]
    fn ferocious_attack_effects_keep_trigger_time_gate_and_original_source_after_restore() {
        let elf = crate::card_def::card_id_by_name("Llanowar Elves").unwrap();
        for controller in [PlayerId::P0, PlayerId::P1] {
            for (recipe, power, toughness, menace) in [
                (ruby_daring_tracker_effect as fn() -> EffectOp, 2, 2, false),
                (courageous_goblin_effect as fn() -> EffectOp, 1, 0, true),
            ] {
                let mut state =
                    GameState::new_from_libraries(&[elf; 4], &[elf; 4], |_| "elf".into(), 1111);
                let source = state.players[controller.index()].library[0];
                let qualifier = state.players[controller.index()].library[1];
                for object in [source, qualifier] {
                    crate::event::propose_and_commit(
                        &mut state,
                        crate::event::ProposedEvent::zone_change(object, Zone::Battlefield),
                    );
                }
                state.objects.get_mut(qualifier).counters.plus1_plus1 = 3;
                let event = CommittedEvent::DeclaredAttacker {
                    source,
                    source_zone_change_count: state.objects.get(source).zone_change_count,
                    controller,
                };
                assert!(trigger_matches(
                    TriggerCondition::AttacksWhileControllerHasPowerFourCreature,
                    &event,
                    source,
                    controller,
                    &state,
                    0
                ));
                let effect = materialize_trigger_source_program(recipe(), source, &state);
                let mut ctx = crate::effect::ExecCtx::no_targets(source, controller);
                ctx.ability_source_contract =
                    Some(AbilitySourceContractV4::capture(&state, source));
                crate::event::propose_and_commit(
                    &mut state,
                    crate::event::ProposedEvent::zone_change(qualifier, Zone::Graveyard),
                );
                state.objects.get_mut(source).controller = controller.opponent();
                state.players[controller.index()]
                    .battlefield
                    .retain(|id| *id != source);
                state.players[controller.opponent().index()]
                    .battlefield
                    .push(source);
                let mut replay: GameState =
                    serde_json::from_slice(&serde_json::to_vec(&state).unwrap()).unwrap();
                for current in [&mut state, &mut replay] {
                    crate::effect::execute(&effect, &ctx, current);
                    assert!(current.engine.halted.is_none());
                    assert_eq!(crate::engine::effective_power(current, source), 1 + power);
                    assert_eq!(
                        crate::engine::effective_toughness(current, source),
                        1 + toughness
                    );
                    assert_eq!(
                        crate::engine::has_effective_keyword(current, source, Keywords::MENACE),
                        menace
                    );
                    crate::event::propose_and_commit(
                        current,
                        crate::event::ProposedEvent::zone_change(source, Zone::Hand),
                    );
                    crate::event::propose_and_commit(
                        current,
                        crate::event::ProposedEvent::zone_change(source, Zone::Battlefield),
                    );
                    crate::effect::execute(&effect, &ctx, current);
                    assert!(current.engine.halted.is_none());
                    assert_eq!(crate::engine::effective_power(current, source), 1);
                    assert!(!crate::engine::has_effective_keyword(
                        current,
                        source,
                        Keywords::MENACE
                    ));
                }
                assert_eq!(
                    serde_json::to_value(&state).unwrap(),
                    serde_json::to_value(&replay).unwrap()
                );
            }
        }
    }

    #[test]
    fn opponent_turn_cast_condition_counts_all_spell_types_for_both_seats() {
        let elf = crate::card_def::card_id_by_name("Llanowar Elves").unwrap();
        let instant = crate::card_def::CARD_DEFS
            .iter()
            .position(|definition| definition.has_type(CardType::Instant))
            .unwrap() as u16;
        for controller in [PlayerId::P0, PlayerId::P1] {
            let mut state = GameState::new_from_libraries(
                &[elf, instant],
                &[elf, instant],
                |id| crate::card_def::CARD_DEFS[id as usize].name.into(),
                958,
            );
            let source = state.players[controller.index()].library[0];
            for active_player in [PlayerId::P0, PlayerId::P1] {
                state.active_player = active_player;
                for caster in [PlayerId::P0, PlayerId::P1] {
                    for spell in state.players[caster.index()].library.iter().copied() {
                        let event = CommittedEvent::SpellCast {
                            spell,
                            controller: caster,
                        };
                        let replay: GameState =
                            serde_json::from_slice(&serde_json::to_vec(&state).unwrap()).unwrap();
                        for candidate in [&state, &replay] {
                            assert_eq!(
                                trigger_matches(
                                    TriggerCondition::CastSpellDuringOpponentsTurn,
                                    &event,
                                    source,
                                    controller,
                                    candidate,
                                    0,
                                ),
                                caster == controller && active_player != controller,
                            );
                        }
                    }
                }
            }
            assert!(!trigger_matches(
                TriggerCondition::CastSpellDuringOpponentsTurn,
                &CommittedEvent::LifeGain {
                    player: controller,
                    amount: 1
                },
                source,
                controller,
                &state,
                0,
            ));
        }
    }

    #[test]
    fn opponent_turn_counter_keeps_original_source_after_restore_and_zone_change() {
        let elf = crate::card_def::card_id_by_name("Llanowar Elves").unwrap();
        for controller in [PlayerId::P0, PlayerId::P1] {
            let mut state =
                GameState::new_from_libraries(&[elf; 4], &[elf; 4], |_| "elf".into(), 959);
            let source = state.players[controller.index()].library[0];
            crate::event::propose_and_commit(
                &mut state,
                crate::event::ProposedEvent::zone_change(source, Zone::Battlefield),
            );
            let effect = materialize_trigger_source_program(
                (BRINEBORN_CUTTHROAT_TRIGGERS[0].effect)(),
                source,
                &state,
            );
            let ctx = crate::effect::ExecCtx::no_targets(source, controller);
            let mut replay: GameState =
                serde_json::from_slice(&serde_json::to_vec(&state).unwrap()).unwrap();
            // The turn restriction has already been evaluated. Neither a
            // subsequent control change nor a turn change cancels the counter.
            state.active_player = controller;
            state.objects.get_mut(source).controller = controller.opponent();
            replay.active_player = state.active_player;
            replay.objects.get_mut(source).controller = controller.opponent();
            for candidate in [&mut state, &mut replay] {
                candidate.players[controller.index()]
                    .battlefield
                    .retain(|object| *object != source);
                candidate.players[controller.opponent().index()]
                    .battlefield
                    .push(source);
            }
            crate::effect::execute(&effect, &ctx, &mut state);
            crate::effect::execute(&effect, &ctx, &mut replay);
            assert_eq!(state.objects.get(source).counters.plus1_plus1, 1);
            assert_eq!(
                serde_json::to_value(&state).unwrap(),
                serde_json::to_value(&replay).unwrap()
            );
            for candidate in [&mut state, &mut replay] {
                crate::event::propose_and_commit(
                    candidate,
                    crate::event::ProposedEvent::zone_change(source, Zone::Hand),
                );
                crate::effect::execute(&effect, &ctx, candidate);
                assert_eq!(candidate.objects.get(source).counters.plus1_plus1, 0);
                crate::event::propose_and_commit(
                    candidate,
                    crate::event::ProposedEvent::zone_change(source, Zone::Battlefield),
                );
                crate::effect::execute(&effect, &ctx, candidate);
                assert_eq!(candidate.objects.get(source).counters.plus1_plus1, 0);
                assert!(candidate.engine.halted.is_none());
            }
            assert_eq!(
                serde_json::to_value(&state).unwrap(),
                serde_json::to_value(&replay).unwrap()
            );
        }
    }

    #[test]
    fn attack_count_condition_uses_declaration_and_source_incarnation() {
        let elf = crate::card_def::card_id_by_name("Llanowar Elves").unwrap();
        for controller in [PlayerId::P0, PlayerId::P1] {
            let mut state =
                GameState::new_from_libraries(&[elf; 5], &[elf; 5], |_| "elf".into(), 1);
            let objects = state.players[controller.index()].library.clone();
            let source = objects[0];
            state.objects.get_mut(source).zone_change_count = 7;
            let marker = CommittedEvent::ControllerAttacked {
                source,
                source_zone_change_count: 7,
                controller,
            };
            let condition = TriggerCondition::ControllerAttacksWithAtLeastCreatures(3);
            // The source is deliberately absent from the declared set.
            for count in 0..=4 {
                state.engine.combat.attackers = objects[1..1 + count].to_vec();
                assert_eq!(
                    trigger_matches(condition, &marker, source, controller, &state, 0),
                    count >= 3
                );
            }
            assert!(!trigger_matches(
                condition,
                &marker,
                source,
                controller.opponent(),
                &state,
                0
            ));
            state.objects.get_mut(source).zone_change_count = 8;
            assert!(!trigger_matches(
                condition, &marker, source, controller, &state, 0
            ));
            state.objects.get_mut(source).zone_change_count = 7;
            // Being put into combat alone supplies no declaration marker.
            assert!(!trigger_matches(
                condition,
                &CommittedEvent::DeclaredAttacker {
                    source,
                    source_zone_change_count: 7,
                    controller
                },
                source,
                controller,
                &state,
                0
            ));
            let replay: GameState =
                serde_json::from_slice(&serde_json::to_vec(&state).unwrap()).unwrap();
            assert!(trigger_matches(
                condition, &marker, source, controller, &replay, 0
            ));
        }
    }

    #[test]
    fn cast_union_is_one_predicate_and_selected_face_does_not_inherit_subtypes() {
        let note = crate::card_def::card_id_by_name("Mental Note").unwrap();
        let fang = crate::card_def::card_id_by_name("Fang Dragon").unwrap();
        let mut state = GameState::new_from_libraries(
            &[note, fang],
            &[note],
            |id| crate::card_def::CARD_DEFS[id as usize].name.into(),
            1,
        );
        let note_object = state.players[0].library[0];
        let dragon = state.players[0].library[1];
        // A synthetic noncreature Dragon deliberately satisfies both terms.
        state.objects.get_mut(note_object).v4.effective_subtype_ids =
            vec![Subtype::Dragon.stable_id()];
        assert!(selected_spell_has_subtype(
            &state,
            note_object,
            Subtype::Dragon
        ));
        assert!(trigger_matches(
            TriggerCondition::CastNoncreatureOrSubtype(Subtype::Dragon),
            &CommittedEvent::SpellCast {
                spell: note_object,
                controller: PlayerId::P0
            },
            dragon,
            PlayerId::P0,
            &state,
            0,
        ));
        assert!(selected_spell_has_subtype(&state, dragon, Subtype::Dragon));
        state.objects.get_mut(dragon).v4.spell_cast_origin =
            Some(crate::state::SpellCastOriginV4 {
                origin_zone: Zone::Hand,
                origin_zone_change_count: 0,
                route: crate::state::SpellCastRouteV4::Hand,
                finalized_method: Some(crate::state::CastMethodV4::Omen),
            });
        assert!(!selected_spell_has_subtype(&state, dragon, Subtype::Dragon));
        assert_eq!(selected_spell_types(&state, dragon), &[CardType::Sorcery]);
    }

    // Lethal-damage creature death is exercised end-to-end in
    // `engine::tests::lethal_damage_kills_creature_via_sba`, using a real
    // `CARD_DEFS` creature (card-def ids here are synthetic and don't map
    // to real cards).

    #[test]
    fn sba_declares_loss_at_zero_life() {
        let mut state = GameState::new_from_libraries(&[1], &[2], |c| format!("card-{c}"), 1);
        state.players[0].life = 0;
        sba_fixed_point(&mut state);
        assert!(state.players[0].has_lost);
    }

    #[test]
    fn sba_declares_loss_on_drew_from_empty() {
        let mut state = GameState::new_from_libraries(&[1], &[2], |c| format!("card-{c}"), 1);
        state.players[1].drew_from_empty = true;
        sba_fixed_point(&mut state);
        assert!(state.players[1].has_lost);
    }

    #[test]
    fn indestructible_prevents_lethal_destruction_but_not_zero_toughness() {
        assert!(!creature_dies_to_state_based_actions(3, 3, false, true));
        assert!(creature_dies_to_state_based_actions(3, 3, false, false));
        assert!(creature_dies_to_state_based_actions(0, 0, false, true));
        assert!(creature_dies_to_state_based_actions(3, 1, true, false));
        assert!(!creature_dies_to_state_based_actions(3, 1, true, true));
    }

    /// Root-cause regression for the V4 action-encoder gap found via
    /// yardstick-cumulative3-b-001 chunk-13-end-seat0 matches[10] (Elves vs
    /// Terror, match seed 3641832355271763964, game 2, step 414):
    /// `pending_trigger_hidden_source_v1` recognized only a source shuffled
    /// into its owner's library, never a source sitting in its OWNER's hand
    /// while a DIFFERENT player (the pending trigger's controller) is the
    /// one resolving it -- the shape the Initiative mechanic produces once
    /// the initiative transfers to an opponent via combat damage while the
    /// granting permanent itself returns to its owner's hand through an
    /// unrelated effect. See [`pending_trigger_hidden_source_v1`]'s own doc
    /// comment for the full production trace.
    #[test]
    fn hidden_source_v1_recognizes_an_opponent_relative_hand_not_just_a_shuffled_library() {
        use crate::policy_observation_v6::tests::{put, ready_state};
        use crate::state::AbilitySourceContractV4;

        let mut state = ready_state();
        let source = put(&mut state, PlayerId::P0, "Myr Enforcer", Zone::Battlefield);
        let contract = AbilitySourceContractV4::capture(&state, source);
        let pending = PendingTrigger {
            controller: PlayerId::P1,
            source,
            granted_by: None,
            effect: EffectOp::Sequence(vec![]),
            is_madness_offer: false,
            kicked: false,
            target_spec: TargetSpec::Creature,
            targets: Vec::new(),
            target_contracts: Vec::new(),
            placement_ordered: false,
            source_contract: Some(contract),
            optional_additional_cost_paid: None,
            paid_cost_refs: Vec::new(),
        };
        // Still on the battlefield: visible, never hidden.
        assert!(!pending_trigger_hidden_source_v1(&state, &pending));

        state.players[PlayerId::P0.index()]
            .battlefield
            .retain(|&id| id != source);
        {
            let live = state.objects.get_mut(source);
            assert_eq!(live.zone, Zone::Battlefield);
            live.zone = Zone::Hand;
            live.zone_change_count += 1;
        }
        state.players[PlayerId::P0.index()].hand.push(source);

        // In its owner's (P0's) hand, unknown to the trigger's controller
        // (P1): the real-gameplay shape, and the exact defect this fix
        // closes. Before the fix this returned `false` (only `Zone::Library`
        // was ever considered hidden), so `frozen_pending_trigger_semantic_v4`
        // never substituted the frozen source and the ordinary Hand-zone arm
        // failed closed with `HiddenActionReference`.
        assert!(pending_trigger_hidden_source_v1(&state, &pending));

        // Once the controller is told about it (a reveal effect, say), it is
        // resolvable through the ordinary `KnownOpponentHand` path again,
        // exactly like a known library card already is.
        state.hand_knowledge[PlayerId::P1.index()][PlayerId::P0.index()].push(
            crate::state::HandKnowledgeEntry {
                object: source,
                zone_change_count: state.objects.get(source).zone_change_count,
            },
        );
        assert!(!pending_trigger_hidden_source_v1(&state, &pending));
    }

    #[test]
    fn apnap_orders_active_player_triggers_first() {
        let a = PendingTrigger {
            controller: PlayerId::P1,
            source: ObjectId(1),
            granted_by: None,
            effect: EffectOp::Sequence(vec![]),
            is_madness_offer: false,
            kicked: false,
            target_spec: TargetSpec::None,
            targets: Vec::new(),
            target_contracts: Vec::new(),
            placement_ordered: false,
            source_contract: None,
            optional_additional_cost_paid: None,
            paid_cost_refs: Vec::new(),
        };
        let b = PendingTrigger {
            controller: PlayerId::P0,
            source: ObjectId(2),
            granted_by: None,
            effect: EffectOp::Sequence(vec![]),
            is_madness_offer: false,
            kicked: false,
            target_spec: TargetSpec::None,
            targets: Vec::new(),
            target_contracts: Vec::new(),
            placement_ordered: false,
            source_contract: None,
            optional_additional_cost_paid: None,
            paid_cost_refs: Vec::new(),
        };
        let ordered = order_apnap(vec![a.clone(), b.clone()], PlayerId::P0);
        assert_eq!(ordered, vec![b, a]);
    }
}
