//! Check the arena, seats, and printings before authenticating saved casts.

use super::{
    greatwurm_cast_v1, mandatory_cast_cost_v1, muldrotha_v1, omniscience_cast_v1,
    sphinx_lore_cast_v1, tinybones_v72, CombatState, DiscardResume, EngineState, PendingActivation,
    PendingCast, PendingDiscard, PendingLandPlay, PendingOptionalCost,
    PendingOptionalCostSacrifice, PendingSpellCopy, PlayPermission, PlayPermissionExpiry,
    SpellbenchNeutralStateV1, UntilEndOfTurnEffect, UntilNextTurnKeywordEffectV1,
};
use crate::{
    card_def::CARD_DEFS,
    cast_identity_v1::{PublicIdentityV1, ReceiptV1},
    cauldron_grants_v1::{CauldronGrantRecordV1, CauldronGrantV1},
    effect::{
        EffectContinuation, EffectObjectBinding, EffectTargetCandidate, ExecCtx,
        PendingEffectChoice,
    },
    eternal_e5a_v1::FutureSightOverloadV1,
    event::{ActiveReplacement, CommittedEvent, ReplacementEffectKind},
    event_history_v1::EventKindV1,
    extra_turn_v1::{ExtraTurnStateV1, ScheduledTurnV1},
    full_text_v1::FullTextActivationRecordV1,
    ids::{ObjectId, PlayerId, StackItemId},
    legend_rule_v1::PendingLegendRuleV1,
    state::{
        AbilitySourceContractV4, FaceDownV1, FinalizedCastBindingV1, GameObject, GameState,
        GoadStateV4, HandKnowledgeEntry, LibraryKnowledgeEntry, LinkedExileRecordV4,
        MadnessOfferSourceContractV4, ObjectLinkV4, ObjectStateV4, PaidCostRefV4, PlayerState,
        SpellCastOriginV4, SpellCastRouteV4, SpellCopyOriginV4, StackItem, StackSourceContractV4,
        StackStateV4, StackTargetContractV4, Target, Zone,
    },
    trigger::PendingTrigger,
};

type Check = Result<(), String>;
type RestoreCheck = Result<(), (ObjectId, String)>;

struct Ranges {
    players: usize,
    objects: usize,
}

impl Ranges {
    fn printing(&self, card_def: u16, field: &str) -> Check {
        if usize::from(card_def) >= CARD_DEFS.len() {
            return Err(format!("{field} names a card printing outside the catalog"));
        }
        Ok(())
    }

    fn at(&self, source: ObjectId, result: Check) -> RestoreCheck {
        result.map_err(|error| {
            let source = if (source.0 as usize) < self.objects {
                source
            } else {
                ObjectId(0)
            };
            (source, error)
        })
    }
}

trait CheckRanges {
    fn check(&self, ranges: &Ranges, field: &str) -> Check;
}

impl CheckRanges for PlayerId {
    fn check(&self, ranges: &Ranges, field: &str) -> Check {
        if self.index() >= ranges.players {
            return Err(format!("{field} names a player outside the game"));
        }
        Ok(())
    }
}

impl CheckRanges for ObjectId {
    fn check(&self, ranges: &Ranges, field: &str) -> Check {
        if self.0 as usize >= ranges.objects {
            return Err(format!("{field} names an object outside the game"));
        }
        Ok(())
    }
}

impl<T: CheckRanges> CheckRanges for Option<T> {
    fn check(&self, ranges: &Ranges, field: &str) -> Check {
        if let Some(value) = self {
            value.check(ranges, field)?;
        }
        Ok(())
    }
}

impl<T: CheckRanges> CheckRanges for [T] {
    fn check(&self, ranges: &Ranges, field: &str) -> Check {
        self.iter().try_for_each(|value| value.check(ranges, field))
    }
}

impl<T: CheckRanges> CheckRanges for Vec<T> {
    fn check(&self, ranges: &Ranges, field: &str) -> Check {
        self.as_slice().check(ranges, field)
    }
}

impl<T: CheckRanges, const N: usize> CheckRanges for [T; N] {
    fn check(&self, ranges: &Ranges, field: &str) -> Check {
        self.as_slice().check(ranges, field)
    }
}

macro_rules! check_fields {
    ($kind:ident { $($field:ident),* $(,)? } $(printing $printing:ident)?) => {
        impl CheckRanges for $kind {
            fn check(&self, ranges: &Ranges, field: &str) -> Check {
                $(self.$field.check(ranges, field)?;)*
                $(ranges.printing(self.$printing, field)?;)?
                Ok(())
            }
        }
    };
}

check_fields!(GameObject { owner, controller, attachments, v4, spell_copy_origin } printing card_def);
check_fields!(ObjectStateV4 {
    goaded_by,
    attached_to,
    exiled_by,
    spell_cast_origin,
    finalized_cast_binding,
    creature_upgrade,
    melira_protection_v1,
    face_down_v1,
});
check_fields!(FaceDownV1 {
    hidden_by,
    hidden_by_source
});
check_fields!(ObjectLinkV4 { object });
check_fields!(GoadStateV4 { player });
check_fields!(HandKnowledgeEntry { object });
check_fields!(LibraryKnowledgeEntry { object });
check_fields!(PlayerState {
    library,
    hand,
    battlefield,
    graveyard
});

use crate::standard_creatures_v1::{
    CreatureUpgradeV1, GraveyardAdventurePermissionV1, TidebinderSuppressionV1,
};
check_fields!(CreatureUpgradeV1 {
    suppressed_by,
    graveyard_adventure
});
check_fields!(TidebinderSuppressionV1 { source });
check_fields!(GraveyardAdventurePermissionV1 { holder });
check_fields!(ActiveReplacement { source, kind });
check_fields!(UntilNextTurnKeywordEffectV1 { object_id, holder });
check_fields!(ExtraTurnStateV1 {
    previous_player,
    next_regular_player,
    queued
});
check_fields!(ScheduledTurnV1 { item });

impl<T: CheckRanges> CheckRanges for Box<T> {
    fn check(&self, ranges: &Ranges, field: &str) -> Check {
        self.as_ref().check(ranges, field)
    }
}

impl CheckRanges for ReplacementEffectKind {
    fn check(&self, ranges: &Ranges, field: &str) -> Check {
        match self {
            Self::PreventNextDamage { target, .. } => target.check(ranges, field),
            Self::PreventDamageFromColorUntilEndOfTurn { active_player, .. } => {
                active_player.check(ranges, field)
            }
            Self::PreventCombatDamageToObjectUntilEndOfTurn {
                object,
                active_player,
                ..
            } => {
                object.check(ranges, field)?;
                active_player.check(ranges, field)
            }
            Self::ExileIfDiesUntilEndOfTurnV1 {
                target,
                source,
                active_player,
                ..
            } => {
                target.check(ranges, field)?;
                source.check(ranges, field)?;
                active_player.check(ranges, field)
            }
        }
    }
}

impl CheckRanges for UntilEndOfTurnEffect {
    fn check(&self, ranges: &Ranges, field: &str) -> Check {
        match self {
            Self::SyntheticMarker(_) | Self::DamageCannotBePrevented { .. } => Ok(()),
            Self::ResolvedSetEffect { object_ids, .. } => object_ids.check(ranges, field),
            Self::ResolvedObjectEffect { object_id, .. }
            | Self::ResolvedObjectKeywordEffect { object_id, .. }
            | Self::ResolvedObjectCantBlock { object_id, .. }
            | Self::ResolvedObjectCantBeBlockedV1 { object_id, .. } => {
                object_id.check(ranges, field)
            }
            Self::ResolvedObjectControlEffect {
                object_id,
                previous_controller,
                controller,
                ..
            } => {
                object_id.check(ranges, field)?;
                previous_controller.check(ranges, field)?;
                controller.check(ranges, field)
            }
        }
    }
}

impl CheckRanges for CombatState {
    fn check(&self, ranges: &Ranges, field: &str) -> Check {
        self.attackers.check(ranges, field)?;
        for (attacker, blockers) in &self.blocked_by {
            attacker.check(ranges, field)?;
            blockers.check(ranges, field)?;
        }
        Ok(())
    }
}

check_fields!(StackItem {
    source,
    controller,
    targets,
    discarded,
    v4
});
check_fields!(StackStateV4 {
    paid_cost_refs,
    source_contract,
    madness_source_contract,
    target_contracts,
    hidden_ability_source,
    ability_source_contract,
    granted_by,
    cauldron_grant,
    full_text_activation_v1,
    squad_rallier_started_v1,
    frenzied_goblin_started_v1,
    vampire_gourmand_started_v1,
    bombardment_lki_v1,
});
check_fields!(StackSourceContractV4 {
    source, owner, controller, spell_copy_origin, spell_cast_origin, finalized_cast_binding,
} printing card_def);
check_fields!(AbilitySourceContractV4 { source, owner, controller, attached_to } printing card_def);
check_fields!(MadnessOfferSourceContractV4 { source, owner, controller } printing card_def);
check_fields!(SpellCopyOriginV4 { parent, parent_owner, parent_controller } printing parent_card_def);
check_fields!(SpellCastOriginV4 { route });
check_fields!(FinalizedCastBindingV1 {
    chosen_creature_cost,
    mandatory_additional_cost
});
impl CheckRanges for PaidCostRefV4 {
    fn check(&self, ranges: &Ranges, field: &str) -> Check {
        self.object.check(ranges, field)?;
        self.owner.check(ranges, field)?;
        self.controller.check(ranges, field)?;
        ranges.printing(self.card_def, field)?;
        // Only where the payment put the card counts, not where it is now.
        let left = matches!(self.zone, Zone::Graveyard | Zone::Exile);
        if !self.face_down_v1.is_empty() && !left {
            return Err(format!(
                "{field} marks a payment as face down outside the graveyard and exile"
            ));
        }
        let face_up_sacrifice = left && self.face_down_v1.is_empty();
        if !self.permanent_v1.is_empty() && !face_up_sacrifice {
            return Err(format!(
                "{field} describes a permanent that wasn't sacrificed face up"
            ));
        }
        Ok(())
    }
}
check_fields!(LinkedExileRecordV4 { source, exiled, exiled_owner } printing exiled_card_def);
check_fields!(CauldronGrantV1 { host, donor });
impl CheckRanges for FullTextActivationRecordV1 {
    fn check(&self, ranges: &Ranges, field: &str) -> Check {
        self.source_contracts().check(ranges, field)
    }
}

use crate::state::{
    BombardmentLkiV1, BombardmentPaidV1, FrenziedGoblinStartedBindingV1, FrenziedGoblinStartedV1,
    SquadRallierStartedBindingV1, SquadRallierStartedV1, VampireGourmandStartedBindingV1,
    VampireGourmandStartedV1,
};
check_fields!(BombardmentPaidV1 { cost });
check_fields!(SquadRallierStartedBindingV1 { source });
check_fields!(FrenziedGoblinStartedBindingV1 { source });
check_fields!(VampireGourmandStartedBindingV1 { source });

macro_rules! check_wrapper {
    ($($kind:ident),+ $(,)?) => {
        $(impl CheckRanges for $kind {
            fn check(&self, ranges: &Ranges, field: &str) -> Check {
                self.0.check(ranges, field)
            }
        })+
    };
}

check_wrapper!(
    CauldronGrantRecordV1,
    BombardmentLkiV1,
    SquadRallierStartedV1,
    FrenziedGoblinStartedV1,
    VampireGourmandStartedV1,
);

impl CheckRanges for SpellCastRouteV4 {
    fn check(&self, ranges: &Ranges, _: &str) -> Check {
        use SpellCastRouteV4::*;
        match self {
            ExilePermission { holder, .. }
            | GraveyardPermissionV1 { holder, .. }
            | ResolvingEffectV1 { holder, .. }
            | GraveyardAdventure { holder, .. }
            | ExileFreePermission { holder, .. }
            | LibraryPermissionV1 { holder, .. }
            | GreatwurmGraveyardV1 { holder, .. }
            | SphinxLoreFlashbackV1 { holder, .. }
            | OmniscienceHandV1 { holder, .. } => holder.check(ranges, "cast permission holder"),
            Hand
            | GraveyardFlashback
            | Plotted { .. }
            | Madness
            | GraveyardEscape
            | AdventureExile
            | MuldrothaGraveyardV1 { .. }
            | TinybonesExileV72 { .. }
            | BeamMeUpV1
            | SnapcasterFlashbackV1
            | RetraceV1
            | BreachEscapeV1 => Ok(()),
        }
    }
}

impl CheckRanges for Target {
    fn check(&self, ranges: &Ranges, field: &str) -> Check {
        match self {
            Self::Player(player) => player.check(ranges, field),
            Self::Object(object) => object.check(ranges, field),
            // A stack target is an incarnation, never an arena index.
            Self::StackItem(_) => Ok(()),
        }
    }
}

impl CheckRanges for StackTargetContractV4 {
    fn check(&self, ranges: &Ranges, _: &str) -> Check {
        let (object, card_def, owner, controller) = match self {
            Self::Player(player) => return player.check(ranges, "stack target"),
            Self::Object {
                object,
                card_def,
                owner,
                controller,
                spell_copy_origin,
                ..
            } => {
                spell_copy_origin.check(ranges, "stack target copy origin")?;
                (object, card_def, owner, controller)
            }
            Self::StackItem {
                source,
                card_def,
                owner,
                controller,
                ..
            } => (source, card_def, owner, controller),
        };
        object.check(ranges, "stack target object")?;
        owner.check(ranges, "stack target owner")?;
        controller.check(ranges, "stack target controller")?;
        ranges.printing(*card_def, "stack target printing")
    }
}

use crate::effect::greatwurm_v1::UnitV1;
use greatwurm_cast_v1::{ChoiceV1 as GreatwurmChoice, PaidV1 as GreatwurmPaid};
use mandatory_cast_cost_v1::{ChoiceV1, PaidV1};
check_fields!(UnitV1 { permanent });
check_fields!(GreatwurmChoice { units });
check_fields!(GreatwurmPaid { source, units });
check_fields!(ChoiceV1 { creature });
check_fields!(PaidV1 {
    original_creature,
    paid_creature
});
check_fields!(PendingCast {
    spell,
    source_contract,
    controller,
    targets_chosen,
    target_contracts,
    additional_cost_discarded,
    sacrifice_chosen,
    optional_additional_cost_chosen,
    chosen_creature_cost,
    convoke_chosen,
    mandatory_additional_cost,
    greatwurm_v1,
});
check_fields!(PendingActivation {
    source,
    controller,
    targets_chosen,
    target_contracts,
    cost_discard_paid,
    object_cost_chosen,
    cauldron_grant,
    full_text_activation_v1,
});
check_fields!(PendingDiscard { player, resume });
check_fields!(PendingLandPlay { source, controller });
check_fields!(PendingOptionalCost {
    player,
    source,
    spell_resume
});
check_fields!(PendingOptionalCostSacrifice {
    player,
    source,
    chosen,
    spell_resume
});
check_fields!(PendingSpellCopy {
    resolving_source,
    player,
    inherited_target,
    inherited_target_contract,
    copy_source,
});
check_fields!(PendingTrigger {
    controller,
    source,
    targets,
    target_contracts,
    source_contract,
    granted_by,
    paid_cost_refs,
});
check_fields!(EffectContinuation {
    resolving_item,
    ctx,
    choice
});
check_fields!(ExecCtx {
    source,
    controller,
    targets,
    target_contracts,
    discarded,
    paid_cost_refs,
    hidden_ability_source,
    ability_source_contract,
    cauldron_grant,
});
check_fields!(EffectObjectBinding { object });
check_fields!(EffectTargetCandidate {
    target,
    expected_object
});
check_fields!(PlayPermission {
    object,
    holder,
    expiry
});
check_fields!(FutureSightOverloadV1 { source });
check_fields!(SpellbenchNeutralStateV1 { pending_activation });

impl CheckRanges for PendingLegendRuleV1 {
    fn check(&self, ranges: &Ranges, _: &str) -> Check {
        let (mut players, mut objects) = self.saved_references();
        players.try_for_each(|player| player.check(ranges, "pending legend choice"))?;
        objects.try_for_each(|object| object.check(ranges, "pending legend choice"))?;
        self.waiting_triggers()
            .check(ranges, "trigger waiting for the legend rule")
    }
}

impl CheckRanges for PendingEffectChoice {
    fn check(&self, ranges: &Ranges, _: &str) -> Check {
        self.player().check(ranges, "pending effect choice")?;
        if let Self::SelectTargets {
            selected, legal, ..
        } = self
        {
            selected.check(ranges, "pending effect selections")?;
            legal.check(ranges, "pending effect candidates")?;
        }
        Ok(())
    }
}

impl CheckRanges for (ObjectId, Zone) {
    fn check(&self, ranges: &Ranges, field: &str) -> Check {
        self.0.check(ranges, field)
    }
}

impl CheckRanges for (StackSourceContractV4, StackItemId) {
    fn check(&self, ranges: &Ranges, field: &str) -> Check {
        self.0.check(ranges, field)
    }
}

impl CheckRanges for DiscardResume {
    fn check(&self, ranges: &Ranges, _: &str) -> Check {
        match self {
            Self::None | Self::FinishAbilityResolution { .. } | Self::TimeStopCleanupV1 => Ok(()),
            Self::FinishCast {
                source_contract,
                controller,
            } => {
                controller.check(ranges, "discarding caster")?;
                source_contract.check(ranges, "discarding spell")
            }
            Self::FinishResumedSpellDiscard { source } => {
                source.check(ranges, "discard's resumed spell")
            }
            Self::FinishActivation {
                source, controller, ..
            }
            | Self::FinishOptionalCost {
                source, controller, ..
            } => {
                controller.check(ranges, "discard controller")?;
                source.check(ranges, "discard source")?;
                if let Self::FinishOptionalCost { spell_resume, .. } = self {
                    spell_resume.check(ranges, "discard's resolving spell")?;
                }
                Ok(())
            }
            Self::FinishSpellResolution { source, .. } => source.check(ranges, "discarding spell"),
            Self::FinishEffectContinuation { original_hand, .. } => {
                original_hand.check(ranges, "hand before the discard")
            }
        }
    }
}

impl CheckRanges for PlayPermissionExpiry {
    fn check(&self, ranges: &Ranges, _: &str) -> Check {
        match self {
            Self::LaterTurn {
                granted_active_player,
                ..
            } => granted_active_player.check(ranges, "active player when play was granted"),
            Self::EndOfTurn
            | Self::UntilHoldersNextTurn { .. }
            | Self::UntilHoldersNextEndStep
            | Self::AsLongAsExiled => Ok(()),
        }
    }
}

check_fields!(ReceiptV1 {
    spell,
    owner,
    controller,
    public_identity,
    future_sight_overload
});
use muldrotha_v1::{
    OptionsV1 as MuldrothaOptions, PermissionV1 as MuldrothaPermission, PlayedV1 as MuldrothaPlayed,
};
use omniscience_cast_v1::OptionsV1 as OmniscienceOptions;
use sphinx_lore_cast_v1::OptionsV1 as SphinxLoreOptions;
check_fields!(SphinxLoreOptions { spell, controller } printing card_def);
check_fields!(OmniscienceOptions {
    hand,
    source,
    controller
});
check_fields!(MuldrothaOptions { card, controller, permissions } printing card_def);
check_fields!(MuldrothaPermission { source });
check_fields!(MuldrothaPlayed {
    permission,
    card,
    controller,
    spell
});

use crate::effect::sphinx_lore_v1::JournalV1 as SphinxLoreJournal;
use tinybones_v72::{DiscardV72, JournalV72 as TinybonesJournal, PlayV72};
check_fields!(DiscardV72 {
    card,
    discarder,
    observers,
    outcome
});
check_fields!(PlayV72 {
    card,
    source,
    actor
});

impl CheckRanges for SphinxLoreJournal {
    fn check(&self, ranges: &Ranges, field: &str) -> Check {
        match self {
            Self::Attack { source, .. } => source.check(ranges, field),
            Self::Published { item, .. } => item.check(ranges, field),
            Self::Installed {
                target, controller, ..
            } => {
                target.check(ranges, field)?;
                controller.check(ranges, field)
            }
            Self::Cleanup { active, .. } => active.check(ranges, field),
            Self::Collected { .. } => Ok(()),
        }
    }
}

impl CheckRanges for TinybonesJournal {
    fn check(&self, ranges: &Ranges, field: &str) -> Check {
        match self {
            Self::Discarded(discard) => discard.check(ranges, field),
            Self::Published { item, .. } => item.check(ranges, field),
            Self::Stashed { exiled, .. } => exiled.check(ranges, field),
            Self::Play(play) => play.check(ranges, field),
            Self::Announced { source, .. } | Self::Paid { source, .. } => {
                source.check(ranges, field)
            }
            Self::Land { source, .. } => source.check(ranges, field),
            Self::Aborted { returned, .. } => returned.check(ranges, field),
            Self::ForeignAdventure {
                original, exiled, ..
            } => {
                original.check(ranges, field)?;
                exiled.check(ranges, field)
            }
            Self::AdventureAborted {
                original, returned, ..
            }
            | Self::IndependentStashAborted {
                original, returned, ..
            } => {
                original.check(ranges, field)?;
                returned.check(ranges, field)
            }
            Self::Finished { .. } => Ok(()),
        }
    }
}

impl CheckRanges for PublicIdentityV1 {
    fn check(&self, ranges: &Ranges, _: &str) -> Check {
        match self {
            Self::Known { card_def } => ranges.printing(*card_def, "cast receipt"),
            Self::Concealed { .. } => Ok(()),
        }
    }
}

const RESTORE_RECORDS: &[EventKindV1] = &[
    EventKindV1::PublishedCastIdentityV1,
    EventKindV1::SpellCast,
    EventKindV1::CastLifeXPaidV1,
    EventKindV1::SpellResolutionOptionalCostOfferedV1,
    EventKindV1::SpellCopyCreatedV1,
    EventKindV1::SpellCopyCeasedV1,
    EventKindV1::LeftBattlefieldCopyV1,
    EventKindV1::Targeted,
    EventKindV1::CrimeCommitted,
    EventKindV1::ZoneChange,
    EventKindV1::Draw,
    EventKindV1::Damage,
    EventKindV1::LifeLoss,
    EventKindV1::TurnedFaceUp,
    EventKindV1::Transformed,
    EventKindV1::PrintedAbilitiesRemovedBeforeZoneChange,
    EventKindV1::PaidCostCardCastAbortedV1,
    EventKindV1::HarvesterCastReversedV1,
    EventKindV1::MandatoryCastPaymentV1,
    EventKindV1::MandatoryCastPaymentInputV1,
    EventKindV1::GreatwurmCounterPaymentV1,
    EventKindV1::GreatwurmCounterInputV1,
    EventKindV1::SphinxLoreV1,
    EventKindV1::SphinxLoreCastOptionsV1,
    EventKindV1::SphinxLoreCastSelectedV1,
    EventKindV1::OmniscienceCastOptionsV1,
    EventKindV1::OmniscienceCastSelectedV1,
    EventKindV1::MuldrothaOptionsV1,
    EventKindV1::MuldrothaPlayedV1,
    EventKindV1::TinybonesV72,
    EventKindV1::ResolutionDiscardWaitsV1,
    EventKindV1::ResolutionDrawChoiceOfferedV1,
];

fn check_record(ranges: &Ranges, event: &CommittedEvent) -> RestoreCheck {
    use CommittedEvent::*;

    // Keep the halt on the record's own source when it still names a card.
    let source = match event {
        PublishedCastIdentityV1 { receipt } => receipt.spell,
        SpellCast { spell, .. } | CastLifeXPaidV1 { spell, .. } => *spell,
        SpellResolutionOptionalCostOfferedV1 { item, .. } | MandatoryCastPaymentV1 { item, .. } => {
            item.source
        }
        MandatoryCastPaymentInputV1 { pending, .. } => pending.spell,
        GreatwurmCounterPaymentV1 { paid, .. } => paid.source.source,
        GreatwurmCounterInputV1 { input } => input.source.source,
        SphinxLoreCastOptionsV1 { options } => options.spell,
        OmniscienceCastOptionsV1 { options } => options.hand.source,
        SphinxLoreCastSelectedV1 { source, .. } | OmniscienceCastSelectedV1 { source, .. } => {
            source.source
        }
        MuldrothaOptionsV1 { options } => options.card.object,
        MuldrothaPlayedV1 { played } => played.card.object,
        SpellCopyCreatedV1 { copy, .. } | SpellCopyCeasedV1 { copy, .. } => *copy,
        LeftBattlefieldCopyV1 { source, .. } => source.source,
        ZoneChange { object, .. }
        | TurnedFaceUp { object, .. }
        | Transformed { object, .. }
        | PrintedAbilitiesRemovedBeforeZoneChange { object, .. } => *object,
        Targeted { target, .. } => *target,
        Damage { source, .. } => *source,
        PaidCostCardCastAbortedV1 { restored } | HarvesterCastReversedV1 { restored, .. } => {
            restored.object
        }
        Draw {
            object: Some(object),
            ..
        } => *object,
        _ => ObjectId(0),
    };
    ranges.at(source, check_record_fields(ranges, event))
}

fn check_record_fields(ranges: &Ranges, event: &CommittedEvent) -> Check {
    use CommittedEvent::*;

    match event {
        PublishedCastIdentityV1 { receipt } => receipt.check(ranges, "cast receipt"),
        SpellCast { spell, controller } => {
            spell.check(ranges, "cast record")?;
            controller.check(ranges, "caster in the cast record")
        }
        CastLifeXPaidV1 {
            spell,
            player,
            bloodletters,
            ..
        } => {
            spell.check(ranges, "spell in the life payment")?;
            player.check(ranges, "payer in the life payment")?;
            bloodletters.check(ranges, "Bloodletters in the life payment")
        }
        SpellResolutionOptionalCostOfferedV1 { item, .. } => {
            item.check(ranges, "optional cost offer")
        }
        SpellCopyCreatedV1 { copy, origin, .. } => {
            copy.check(ranges, "spell copy creation")?;
            origin.check(ranges, "spell copy origin")
        }
        SpellCopyCeasedV1 { copy, .. } => copy.check(ranges, "spell copy departure"),
        LeftBattlefieldCopyV1 { source, .. } => {
            source.check(ranges, "copy that left the battlefield")
        }
        Targeted {
            target,
            targeting_controller,
            ..
        } => {
            target.check(ranges, "targeting record")?;
            targeting_controller.check(ranges, "controller in the targeting record")
        }
        ZoneChange {
            object,
            controller_before,
            ..
        } => {
            object.check(ranges, "zone change")?;
            controller_before.check(ranges, "controller before the zone change")
        }
        Draw { object, player } => {
            object.check(ranges, "drawn card")?;
            player.check(ranges, "player who drew")
        }
        Damage { source, target, .. } => {
            source.check(ranges, "damage source")?;
            target.check(ranges, "recipient of damage")
        }
        TurnedFaceUp { object, .. } => object.check(ranges, "card turned face up"),
        Transformed { object, .. } => object.check(ranges, "transformed card"),
        PrintedAbilitiesRemovedBeforeZoneChange { object, .. } => {
            object.check(ranges, "card that lost its abilities")
        }
        LifeLoss { player, .. } => player.check(ranges, "player who lost life"),
        CrimeCommitted { player, .. } => player.check(ranges, "player who committed a crime"),
        PaidCostCardCastAbortedV1 { restored } | HarvesterCastReversedV1 { restored, .. } => {
            restored.check(ranges, "card returned after an aborted cast")
        }
        MandatoryCastPaymentV1 {
            source,
            choice,
            item,
        } => {
            source.check(ranges, "spell at the time of its payment")?;
            choice.check(ranges, "chosen payment")?;
            item.check(ranges, "spell row at the time of its payment")
        }
        MandatoryCastPaymentInputV1 { pending, item } => {
            pending.check(ranges, "cast waiting for payment")?;
            item.check(ranges, "spell row waiting for payment")
        }
        GreatwurmCounterInputV1 { input } => {
            input.check(ranges, "counters offered to pay for a cast")
        }
        GreatwurmCounterPaymentV1 { paid, .. } => paid.check(ranges, "counters paid for a cast"),
        SphinxLoreV1 { journal } => {
            journal.check(ranges, "Sphinx of Forgotten Lore cast permission")
        }
        SphinxLoreCastOptionsV1 { options } => {
            options.check(ranges, "Sphinx of Forgotten Lore cast options")
        }
        OmniscienceCastOptionsV1 { options } => options.check(ranges, "Omniscience cast options"),
        SphinxLoreCastSelectedV1 { source, .. } | OmniscienceCastSelectedV1 { source, .. } => {
            source.check(ranges, "spell with a chosen cast route")
        }
        MuldrothaOptionsV1 { options } => options.check(ranges, "Muldrotha play options"),
        MuldrothaPlayedV1 { played } => played.check(ranges, "card played with Muldrotha"),
        TinybonesV72 { journal } => journal.check(ranges, "Tinybones cast permission"),
        ResolutionDiscardWaitsV1 { player, hand, .. } => {
            player.check(ranges, "player offered a discard")?;
            hand.check(ranges, "hand offered for discard")
        }
        ResolutionDrawChoiceOfferedV1 { player, .. } => {
            player.check(ranges, "player offered a draw")
        }
        _ => Ok(()),
    }
}

check_fields!(EngineState {
    pending_cast,
    pending_activation,
    pending_land_play,
    pending_discard,
    pending_optional_cost,
    pending_optional_cost_sacrifice,
    pending_spell_copy,
    pending_effect,
    pending_triggers,
    linked_exile_records,
    pending_kicked_source,
    exile_play_permissions,
    last_mana_ability_activator,
    initiative_source,
    monarch_source,
    combat,
    until_end_of_turn,
    until_next_turn_keywords,
    active_replacements,
    spellbench_neutral_v1,
});
check_fields!(GameState {
    active_player,
    priority_player,
    starting_player,
    initiative,
    monarch,
    players,
    exile,
    command,
    library_knowledge,
    hand_knowledge,
    engine,
    legend_pending_v1,
    wildwood_waiting_v1,
    raid_waiting_v1,
    pending_legend_rule_v1,
    extra_turn_v1,
});

fn check_copy_layers(state: &GameState, ranges: &Ranges) -> RestoreCheck {
    if let Some(standard) = &state.standard_v1 {
        for (host, aegis, card_def) in standard.saved_copy_printings_v1() {
            ranges.at(host, host.check(ranges, "permanent with a copy effect"))?;
            ranges.at(host, aegis.check(ranges, "Assimilation Aegis copy source"))?;
            ranges.at(
                host,
                ranges.printing(card_def, "Assimilation Aegis copy printing"),
            )?;
        }
    }
    if let Some(eternal) = &state.eternal_v1 {
        for offer in &eternal.c8b.image_offers_v1 {
            let host = offer.host.object;
            ranges.at(host, offer.host.check(ranges, "Phantasmal Image entrant"))?;
            ranges.at(
                host,
                offer.creatures.check(ranges, "Phantasmal Image donor"),
            )?;
        }
        #[cfg(feature = "popular-202612-fixtures")]
        for offer in &eternal.c8b.creature_offers_v1 {
            let host = offer.host.object;
            ranges.at(host, offer.host.check(ranges, "creature copy entrant"))?;
            for (donor, values) in &offer.choices {
                ranges.at(host, donor.check(ranges, "creature copy donor"))?;
                ranges.at(host, ranges.printing(values.card_def, "creature copy face"))?;
            }
        }
        let copies = eternal
            .vintage
            .copies
            .iter()
            .map(|copy| (&copy.host, copy.card_def))
            .chain(
                eternal
                    .e7a
                    .copies
                    .iter()
                    .map(|copy| (&copy.host, copy.card_def)),
            )
            .chain(
                eternal
                    .c8b
                    .permanent_copies
                    .iter()
                    .map(|copy| (&copy.host, copy.card_def)),
            )
            .chain(
                eternal
                    .c8b
                    .saheeli_copies
                    .iter()
                    .map(|copy| (&copy.host, copy.card_def)),
            )
            .chain(
                eternal
                    .c8b
                    .death_lki
                    .iter()
                    .map(|copy| (&copy.source, copy.card_def)),
            );
        for (host, card_def) in copies {
            ranges.at(
                host.object,
                host.check(ranges, "permanent with a copy effect"),
            )?;
            ranges.at(
                host.object,
                ranges.printing(card_def, "saved copy printing"),
            )?;
        }
        for copy in &eternal.c8c.absorbing_copies {
            let host = copy.host.object;
            ranges.at(
                host,
                copy.host.check(ranges, "permanent with a copy effect"),
            )?;
            ranges.at(
                host,
                copy.until_turn_of
                    .check(ranges, "player whose turn ends the copy effect"),
            )?;
            ranges.at(
                host,
                ranges.printing(copy.orig_card_def, "saved copy printing"),
            )?;
            if copy.copied_stage_ability {
                ranges.at(
                    host,
                    crate::eternal_legacy_e7a_v1::check_copied_stage_ability(state, copy.host),
                )?;
            }
        }
        for row in &eternal.copy_order.rows {
            let host = row.host.object;
            ranges.at(host, row.host.check(ranges, "permanent with a copy effect"))?;
        }
        crate::copy_order_v1::check_rows(state)?;
        for &(_, caster) in &eternal.e7b.casters {
            ranges.at(ObjectId(0), caster.check(ranges, "original spell caster"))?;
        }
        for (host, copy) in &eternal.e7b.prepared {
            ranges.at(host.object, host.check(ranges, "prepared card"))?;
            ranges.at(host.object, copy.check(ranges, "prepared spell copy"))?;
        }
        ranges.at(
            ObjectId(0),
            eternal
                .e7b
                .prepare_copies
                .check(ranges, "prepared spell copies"),
        )?;
        for &(object, _, holder) in &eternal.c6b.six_casts {
            ranges.at(object, object.check(ranges, "card granted retrace by Six"))?;
            ranges.at(
                object,
                holder.check(ranges, "holder of retrace granted by Six"),
            )?;
        }
    }
    Ok(())
}

pub(super) fn validate(state: &GameState) -> RestoreCheck {
    let ranges = Ranges {
        players: state.players.len(),
        objects: state.objects.len(),
    };
    for (id, object) in state.objects.iter() {
        ranges.at(id, object.check(&ranges, "saved card"))?;
        if let Some(source) = object.v4.animation_source_v1 {
            ranges.at(id, ranges.printing(source, "animation source"))?;
            if object.v4.animation_timestamp.is_none()
                || CARD_DEFS[usize::from(source)].animation.is_none()
            {
                return Err((id, "saved animation has no timestamp or definition".into()));
            }
        }
    }
    for item in state.stack.iter().rev() {
        ranges.at(item.source, item.check(&ranges, "saved stack row"))?;
    }
    ranges.at(ObjectId(0), state.check(&ranges, "saved game"))?;
    for trigger in state.engine.waiting_placement_triggers.as_slice() {
        ranges.at(trigger.source, trigger.check(&ranges, "waiting trigger"))?;
    }
    check_copy_layers(state, &ranges)?;
    for (_, event) in state.engine.event_history.of_kinds_v2(RESTORE_RECORDS) {
        check_record(&ranges, event)?;
    }
    for event in &state.engine.event_log {
        check_record(&ranges, event)?;
    }
    Ok(())
}
