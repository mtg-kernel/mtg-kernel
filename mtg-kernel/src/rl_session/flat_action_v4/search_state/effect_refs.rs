//! Typed admission walk for suspended interpreter references.
use super::*;
use crate::effect::*;
use crate::event_history_v1::EventKindV1;
use crate::state::AbilitySourceContractV4;

struct Scan<'a> {
    state: &'a GameState,
    pool: &'a [ObjectId],
    scope: ReferenceScopeV68,
}
impl Scan<'_> {
    fn raw(&self, id: ObjectId) -> bool {
        self.pool.contains(&id)
    }
    fn same(&self, id: ObjectId, generation: u32) -> bool {
        self.raw(id) && self.state.objects.get(id).zone_change_count == generation
    }
    fn b(&self, b: &EffectObjectBinding) -> bool {
        self.same(b.object, b.expected_zone_change_count)
    }
    fn bs(&self, bs: &[EffectObjectBinding]) -> bool {
        bs.iter().any(|b| self.b(b))
    }
    fn a(&self, a: &AbilitySourceContractV4) -> bool {
        self.same(a.source, a.zone_change_count)
            || a.attached_to
                .is_some_and(|x| self.same(x.object, x.zone_change_count))
    }
    fn historical_ability(&self, source: &AbilitySourceContractV4) -> bool {
        self.raw(source.source) || source.attached_to.is_some_and(|link| self.raw(link.object))
    }
    fn historical_cast(&self, binding: crate::state::FinalizedCastBindingV1) -> bool {
        binding
            .chosen_creature_cost
            .is_some_and(|cost| self.raw(cost.object))
            || binding.mandatory_additional_cost.is_some_and(|paid| {
                paid.original_creature
                    .is_some_and(|creature| self.raw(creature.object))
                    || paid
                        .paid_creature
                        .is_some_and(|creature| self.raw(creature.object))
            })
    }
    fn historical_object(&self, object: &crate::state::GameObject) -> bool {
        object.attachments.iter().any(|id| self.raw(*id))
            || object
                .spell_copy_origin
                .is_some_and(|origin| self.raw(origin.parent))
            || object
                .v4
                .attached_to
                .is_some_and(|link| self.raw(link.object))
            || object
                .v4
                .exiled_by
                .is_some_and(|link| self.raw(link.object))
            || object
                .v4
                .finalized_cast_binding
                .is_some_and(|binding| self.historical_cast(binding))
            || object.v4.creature_upgrade.as_ref().is_some_and(|upgrade| {
                upgrade
                    .suppressed_by
                    .iter()
                    .any(|effect| self.raw(effect.source.object))
                    || upgrade
                        .combat_impulse_source
                        .as_ref()
                        .is_some_and(|source| self.historical_ability(source))
                    || upgrade
                        .combat_impulse_donor
                        .as_ref()
                        .is_some_and(|source| self.historical_ability(source))
            })
            || object
                .v4
                .melira_protection_v1
                .as_ref()
                .is_some_and(|sources| sources.iter().any(|source| self.historical_ability(source)))
            || object.v4.face_down_v1.is_some_and(|face| {
                face.hidden_by.is_some_and(|link| self.raw(link.object))
                    || face
                        .hidden_by_source
                        .as_ref()
                        .is_some_and(|source| self.historical_ability(source))
            })
    }
    fn color_departure(
        &self,
        snapshot: &crate::controlled_creature_grants_v1::DepartureColorV1,
    ) -> bool {
        let Ok(object) =
            serde_json::from_str::<crate::state::GameObject>(&snapshot.private_snapshot_json)
        else {
            return true;
        };
        // The owning scopes validate the complete departure history before
        // this walk. Its immutable old source is not the later hidden
        // incarnation being permuted. Preserve all dependent-reference checks
        // and the frozen legacy sampler's original physical-ID refusal.
        (if self.scope == ReferenceScopeV68::Legacy {
            self.raw(snapshot.source.source)
        } else {
            self.same(snapshot.source.source, snapshot.source.zone_change_count)
        }) || snapshot
            .source
            .attached_to
            .is_some_and(|link| self.raw(link.object))
            || self.historical_object(&object)
            || snapshot
                .source_type_input_v1
                .references_objects_v1(|id| self.raw(id), |object| self.historical_object(object))
    }
    fn creature_choice(
        &self,
        kind: &crate::standard_creature_choices_v1::CreatureChoiceV1,
    ) -> bool {
        match kind {
            crate::standard_creature_choices_v1::CreatureChoiceV1::AegisCopy { host, .. } => {
                self.same(host.object, host.zone_change_count)
            }
            _ => false,
        }
    }
    fn copy(&self, spell: &crate::state::StackItem) -> bool {
        self.raw(spell.source)
            || spell.targets.iter().any(|target| match target {
                Target::Object(id) => self.raw(*id),
                Target::Player(_) => false,
                Target::StackItem(id) => self
                    .state
                    .stack
                    .iter()
                    .find(|item| item.v4.stack_item_id == *id)
                    .is_some_and(|item| self.raw(item.source)),
            })
    }
    // Full native Storm snapshots retain cast choices, including physical cost
    // references. Do not resample a currently hidden object named by that history.
    fn storm_snapshot(&self, spell: &crate::state::StackItem) -> bool {
        self.copy(spell)
            || spell.discarded.iter().any(|id| self.raw(*id))
            || spell.v4.paid_cost_refs.iter().any(|r| self.raw(r.object))
            || spell.v4.ability_source_contract.is_some_and(|a| self.a(&a))
            || spell.v4.granted_by.is_some_and(|a| self.a(&a))
            || spell
                .v4
                .source_contract
                .and_then(|s| s.finalized_cast_binding)
                .and_then(|b| b.chosen_creature_cost)
                .is_some_and(|r| self.raw(r.object))
    }
    // An optional resolution cost stores the whole physical spell. Its target
    // may have left the stack, so walk the saved contracts as well as the
    // visible targets and payments. A stack item ID alone is not an object.
    fn optional_spell(&self, spell: &crate::state::StackItem) -> bool {
        use crate::state::StackTargetContractV4;
        self.storm_snapshot(spell)
            || spell.v4.source_contract.is_some_and(|source| {
                self.raw(source.source)
                    || source
                        .spell_copy_origin
                        .is_some_and(|origin| self.raw(origin.parent))
                    || source
                        .finalized_cast_binding
                        .is_some_and(|binding| self.historical_cast(binding))
            })
            || spell.v4.target_contracts.iter().any(|target| match target {
                StackTargetContractV4::Object {
                    object,
                    spell_copy_origin,
                    ..
                } => {
                    self.raw(*object)
                        || spell_copy_origin.is_some_and(|origin| self.raw(origin.parent))
                }
                StackTargetContractV4::StackItem { source, .. } => self.raw(*source),
                StackTargetContractV4::Player(_) => false,
            })
    }

    fn spell_record(&self, event: &crate::event::CommittedEvent) -> bool {
        use crate::event::CommittedEvent::*;
        match event {
            SpellResolutionOptionalCostOfferedV1 { item, .. } => self.optional_spell(item),
            SpellCopyCreatedV1 { copy, origin, .. } => self.raw(*copy) || self.raw(origin.parent),
            SpellCopyCeasedV1 { copy, .. } => self.raw(*copy),
            _ => false,
        }
    }

    fn op(&self, op: &EffectOp) -> bool {
        use EffectOp::*;
        match op {
            // These native owners have no hidden-source resampling contract.
            BindLathrilCombatTokensV1
            | LathrilCombatTokensV1 { .. }
            | KykarChooseModeV1
            | KykarExileV1
            | KykarSpiritV1
            | KykarReturnV1 { .. }
            | BindGreatwurmCountersV1
            | GreatwurmCountersV1 { .. }
            | CreateTokenCopyOfSourceV1
            | BindSphinxLoreV1
            | SphinxLoreV1 { .. }
            | HarvesterExileAndCopyV1
            | FiendArtisanSearchV1 => true,
            LilianaZombieV1 | LilianaSacrificeV1 { .. } => !matches!(self.scope, ReferenceScopeV68::Liliana | ReferenceScopeV68::Chandra | ReferenceScopeV68::Kaito),
            KaitoCunningV75{..}=>self.scope != ReferenceScopeV68::Kaito,
            ChandraFlameshaperV74{..}=>!matches!(self.scope, ReferenceScopeV68::Chandra | ReferenceScopeV68::Kaito),
            TinybonesStashV72 {discard,observer} => !matches!(self.scope,ReferenceScopeV68::Tinybones | ReferenceScopeV68::Liliana | ReferenceScopeV68::Chandra | ReferenceScopeV68::Kaito)
                || crate::engine::tinybones_v72::sampler_stash_conflicts_v72(self.state,self.pool,*discard,*observer).unwrap_or(true),
            GenesisWaveV1 => !matches!(self.scope, ReferenceScopeV68::GenesisWave | ReferenceScopeV68::Muldrotha | ReferenceScopeV68::Tinybones | ReferenceScopeV68::Liliana | ReferenceScopeV68::Chandra | ReferenceScopeV68::Kaito),
            BindCuratorDestiniesV1 | CuratorDestiniesV1 { .. } | ElectroduplicateCopyV1 | CopiedTokenEndStepSacrificeV1 { .. }
            | BlasphemousEdictV1 | BindSphinxsTutelageMillV1
            | SphinxsTutelageMillV1 { .. }
            | MaySacrificeNonlandOtherwiseV1 { .. }
            | AjaniLoyaltyV42 { .. }
            | DrakeIncubationFromCaptureV1 { .. }
            | DrakeCreateTokenFromPaidV1
            | LoseLifeEqualControllerTurnGainsV1
            | CreateAnotherControlledNonlandTargetCopyV1
            | CreateAttachedAuraCopyV1 {..}
            | FiendishPandaCounterFromCaptureV1 { .. }
            | ConquerorGainFromCaptureV49 { .. }
            | ConquerorGainFromWideCaptureV59 { .. }
            | FiendishPandaReturnFromCaptureV1 { .. } => true,
            BindAleshaRaidReturn | AleshaRaidReturn { .. }
            | BindNineLivesFamiliarReturnV1 | BindValkyriesCallDeathV1 => {
                self.scope == ReferenceScopeV68::Legacy
            }
            ScheduleNineLivesFamiliarReturnV1 { graveyard, .. }
            | ReturnNineLivesFamiliarV1 { graveyard, .. } => {
                self.scope == ReferenceScopeV68::Legacy
                    || self.same(graveyard.object, graveyard.zone_change_count)
            }
            ReturnValkyriesCallCreatureV1 { source, graveyard, .. } => {
                self.scope == ReferenceScopeV68::Legacy
                    || self.a(source)
                    || self.same(graveyard.object, graveyard.zone_change_count)
            }
            AshrootAttackBoostV1 { source } => self.raw(source.object),
            WildwoodCounterFromReceiptV1 { capture_history_index, .. } => usize::try_from(*capture_history_index).ok().and_then(|index| self.state.engine.event_history.get(index)).is_none_or(|event| {
                let crate::event::CommittedEvent::WildwoodCounterCaptureV1 { capture } = event else { return true; };
                capture.observers.iter().any(|source| self.raw(source.source)) || matches!(capture.recipient, crate::state::StackTargetContractV4::Object { object, .. } if self.raw(object))
            }),
            CopySpellSnapshot { spell } => self.copy(spell),
            CastExiledWithoutMana { card, .. } | PlayExiledLand { card } => self.b(card),
            CreatureChoiceV1(kind) | CreatureChoiceAnswerV1 { kind, .. } => {
                self.creature_choice(kind)
            }
            Sequence(ops) | Choice { options: ops, .. } => ops.iter().any(|x| self.op(x)),
            MayDiscardCardOtherwiseV1 { unpaid, .. } => self.op(unpaid),
            Conditional { then, else_, .. } => self.op(then) || self.op(else_),
            MayPayCostThen {
                then, otherwise, ..
            } => self.op(then) || otherwise.as_ref().is_some_and(|x| self.op(x)),
            MayExileFromPlayersGraveyardMatchingThen { then, .. }
            | MayPayManaThen { then, .. }
            | LookAtTopMayRevealThen { then, .. }
            | BindEntrantOutgrowsSourceThen { then } => self.op(then),
            IfEntrantOutgrowsSourceThen {
                entrant,
                source,
                then,
            } => self.b(entrant) || self.b(source) || self.op(then),
            PutBoundObjectInOwnersLibrary { object, .. }
            | MoveBoundObject { object, .. }
            | PutPlusOnePlusOneCounterOnBoundObject { object }
            | DoublePlusOneCountersOnBoundObject { object }
            | PutOilCounterOnBoundObject { object }
            | PutPlusOnePlusOneCounterOnTriggerEventObject { object }
            | BoostBoundObjectUntilEndOfTurn { object, .. }
            | WarpExileBoundObject { object } => self.b(object),
            PutPlusOnePlusOneCounterOnTargetOtherThan { other_than } => self.raw(*other_than),
            PutBoundAuraOntoBattlefieldAttached { aura, host } => self.b(aura) || self.b(host),
            ResolveInitiativeTrigger { binding }
            | EnterUndercityRoom { binding, .. }
            | ResolveUndercityThrone { binding } => self.a(&binding.source),
            ResolveMonarchTrigger { binding } => self.a(&binding.source),
            StandardV1(op) => op.bound_objects().iter().any(|chosen| self.b(chosen)),
            // Other current leaf programs carry symbolic refs, not physical bindings.
            StandardLegendV1(op) => match op {
                crate::standard_legends_v1::LegendEffectV1::ReturnBoundPermanent(object)
                | crate::standard_legends_v1::LegendEffectV1::CountersOnReturnedPermanent(object) => {
                    self.b(object)
                }
                crate::standard_legends_v1::LegendEffectV1::JodahCastSnapshot(binding) => {
                    self.same(binding.source.source, binding.source.zone_change_count)
                }
                _ => false,
            },
            DiscardUpToThenDraw { .. }
            | ExileRandomGraveyardCardPlayableThisTurn { .. }
            | ExileUntilThenCastV1 { .. }
            | ExileTopEachPlayerThenCastV1
            | Discover { .. }
            | Hideaway { .. }
            | PlayHideawayIfThreeDistinctPowers
            | PlayHideawayIfLibraryTwentyOrFewerV1
            | IncreaseSpeed { .. }
            | DealDamage { .. }
            | DistributePlusOneCounters { .. }
            | CreatureUpgrade(_)
            | ReturnTargetPermanentToBattlefield { .. }
            | GainLife { .. }
            | LoseLife { .. }
            | DrawCards { .. }
            | RevealTopAndPartitionByType { .. }
            | DiscardCards { .. }
            | MoveObject { .. }
            | Sacrifice { .. }
            | TapObject { .. }
            | SkipNextUntap { .. }
            | AttachSourceToTarget { .. }
            | AddCountersToTarget { .. }
            | StromkirkVampirePermanentCounterV1
            | StromkirkCounterFromCaptureV2 { .. }
            | CreateTokenAndAttachSource { .. }
            | CreateRoleAttachedToTarget { .. }
            | AddMana { .. }
            | AddManaDynamic { .. }
            | CreateToken { .. }
            | DamageOpponentAndTheirCreatures { .. }
            | PumpControlled { .. }
            | ImpulseDraw { .. }
            | OfferAffectedPlayerSpellCopy { .. }
            | MillCards { .. }
            | LookAtLibraryTopAndReorder { .. }
            | MayShuffleLibrary { .. }
            | PutCardsFromHandOnLibraryTop { .. }
            | Scry { .. }
            | SearchLibraryToHand { .. }
            | PutObjectInOwnersLibrarySecondOrBottom { .. }
            | PutObjectInOwnersLibraryTopOrBottom { .. }
            | SurveilOne { .. }
            | DestroyObject { .. }
            | DestroyObjectThenCreateTokens { .. }
            | CounterUnlessPaysGeneric { .. }
            | CounterUnlessPaysLifeWithChoice { .. }
            | CounterUnlessCollectsEvidence { .. }
            | CounterUnlessPaysLife { .. }
            | CounterUnlessDiscardsCard { .. }
            | DamageEachCreatureWithoutSubtype { .. }
            | CounterTargetUnlessPaysGeneric { .. }
            | GainLifeDynamic { .. }
            | UntapObject { .. }
            | GainControlOfTargetCreatureUntilEndOfTurn { .. }
            | AnimateSource
            | AnimateSourcePermanentlyV1
            | LookTopSelectV1 { .. }
            | SelectObjectsV1 { .. }
            | DestroyCreaturesPowerAtMostV1 { .. }
            | DestroyPermanentsSharingTargetNameV1 { .. }
            | CreateTokensWithHasteUntilEndOfTurnV1 { .. }
            | PumpTargetUntilEndOfTurnDynamic { .. }
            | PutTargetCreatureOnOwnersLibraryBottomThenControllerGainsToughness { .. }
            | GrantKeywordToDeclaredTargetsUntilEndOfTurn { .. }
            | ReturnTwoDifferentControllerCreaturesToOwnersHands
            | BindArahboCatEntryV1
            | ArahboTokenFromCaptureV1 { .. }
            | BindGarrukEtbDrawV1
            | BindGarrukPowerEntryDrawV1
            | GarrukDrawFromCaptureV1 {..}
            | HighSocietyHunterFromCaptureV45 { .. }
            | FaebloomCreateFaeriesV43 | FaebloomTapFromCaptureV43 { .. }
            | FakeInstallGrantV50
            | FakeDeathFromCaptureV50 { .. }
            | BindAuthorityEntryGainLifeV1
            | AuthorityEntryGainLifeV1 { .. }
            | ExileTopChooseOneUntilNextTurn { .. }
            | BindAshrootAttackBoostV1
            | AshrootBoostFromCaptureV2 { .. }
            | CerberusUntapV1 { .. }
            | LookTopMayKeepOneRestGraveyard { .. }
            | TakeExtraTurnAfterThisOneV1
            | CreateControlledCreatureTargetCopyV1
            | KrenkoCreateGoblinsV1
            | FishingPoleAddBaitV39
            | BindFishingPoleUntapV39
            | FishingPoleUntapV39 { .. }
            | FieryAnnihilation
            | DoubleTargetPowerUntilEndOfTurn { .. }
            | DrawForCounteredCreaturesThenGrantKeywordUntilEndOfTurn { .. }
            | CreateTokensForOtherControlledCreaturesNamed { .. }
            | LookTopSelectByTypeToHandBottomRest { .. }
            | LookTopPickToHandBottomRest { .. }
            | DrawCardsDynamic { .. }
            | NivMizzetVisionaryDrawV1 { .. }
            | DiscardBasicLandOrCards { .. }
            | LookTopMayTakeCreatureManaValueAtMostToHandBottomRest { .. }
            | GainLifeEqualToPaidCostManaValue { .. }
            | MoveAllTargets { .. }
            | ExploreTarget { .. }
            | Surveil { .. }
            | EachPlayerControllingDefinitionDrawsCard { .. }
            | GrantKeywordTargetUntilEndOfTurn { .. }
            | PumpTargetByControlledSubtypeCount { .. }
            | SearchLibraryToHandUpTo { .. }
            | DamageAllCreatures { .. }
            | ExilePlayersGraveyard { .. }
            | ExileOneFromPlayersGraveyard { .. }
            | ExileAllGraveyards
            | DestroyAllCreatures
            | DamageAllTargets { .. }
            | ExileAllArtifactTargets
            | DealDamageByControlledCreatureCount { .. }
            | ExileTargetPlayersGraveyards
            | RevealUntilCardTypeAndMill { .. }
            | RevealUntilCardTypeToHandRandomBottomV1 { .. }
            | DealDamageDynamic { .. }
            | BindThousandYearStormV1 | ThousandYearStormCaptureV1 { .. }
            | BindPlusOnePlusOneCounterToTriggerSource
            | BindPlusOnePlusOneCounterToTriggerEventObject
            | BindDoublePlusOneCountersToTriggerSource
            | BindOilCounterToTriggerSource
            | BindTemporaryBoostToTriggerSource { .. }
            | BoostControlledCreaturesUntilEndOfTurn { .. }
            | SetTargetBasePowerToughnessUntilEndOfTurn { .. }
            | BoostOtherControlledCreaturesUntilEndOfTurn { .. }
            | GainLifeByAttackingSubtypeCount { .. }
            | CreatureTargetPowerDamage { .. }
            | PreventCombatDamageToTargetThisTurn { .. }
            | PutSourceOntoBattlefieldAttachedToTarget { .. }
            | TapAttachedCreatureAndDamageControllerByPower
            | BoostAttachedCreatureUntilEndOfTurn { .. }
            | BindWarpExileToTriggerSource
            | BindIncubateToTriggerSpell
            | BindDamageOpponentEqualToSourceLastPower
            | PumpOtherAttackingCreaturesUntilEndOfTurn { .. }
            | RevealTopCardToHandLoseLifeEqualToManaValue
            | BindConvokedCreatureCountToLookTop { .. }
            | LookTopTakeCreaturesManaValueAtMostThenShuffle { .. }
            | Incubate { .. }
            | BindPlusOneCounterOnAnotherTargetToTriggerTarget
            | ReturnSourceFromGraveyardUnearthed
            | ReturnAbilitySourceFromGraveyard { .. }
            | LoseOpponentsLifeXThenGainLifeLost
            | ReturnAttackingCreaturesToOwnersHands
            | ReturnOwnGraveyardCreaturesManaValueAtMost { .. }
            | ReturnAllGraveyardCreaturesUnderController
            | CounterTargetSpellThenCreateTokens { .. }
            | BoostPlayerCreaturesUntilEndOfTurn { .. }
            | ExileGraveyardTargetsDrainPerCreature { .. }
            | ExileGraveyardTargetThenGrowSourceIfCreature
            | ExileSingleGraveyardTargetsThenDrainTwoV1
            | RemoveTimeCounterFromSource
            | ReturnSourceAsEnduringEnchantment
            | ReturnSourceAsDemonWithTwoCountersV1
            | DealXDamageThenCreateTokensForExcess { .. }
            | SearchLibraryCardsToDestination { .. }
            | CreateTokensDynamic { .. }
            | BackupTarget { .. }
            | PutSourceOntoBattlefieldTappedAndAttacking
            | UntapUpToLands { .. }
            | DestroyTargetLandThenMaySearchBasicTapped { .. }
            | SearchLibraryToBattlefieldTapped { .. }
            | RevealTargetHandChooseNoncreatureNonlandDiscard { .. }
            | RevealTargetHandChooseNonlandDiscard { .. }
            | FightObjects { .. }
            | ShuffleTriggerSourceIntoOwnersLibrary
            | LoseHalfLifeRoundedUp { .. }
            | CreateTokenTappedAndAttacking { .. }
            | AddPlusOneCounterToAbilitySource
            | IncubationFromCombatDamageV1 { .. }
            | AddSoulCounterToAbilitySourceV1
            | LoseLifeEachOpponentEqualSourceSoulV1
            | ReturnTargetCreatureCardRestrictedWhileSourceControlled { .. }
            | ReturnSourceFromGraveyardTappedWithStunCounters { .. }
            | MaterializeStormCopies
            | CreateStormCopies { .. }
            | DamageCannotBePreventedThisTurn
            | PreventTargetBlockingUntilEndOfTurn { .. }

            | AddMinusOneMinusOneCounter { .. }
            | RevealHandChooseNonlandToLinkedExile { .. }
            | ReturnLinkedExiledCardToOwnersHand
            | ExileTargetLinkedToSource { .. }
            | ReturnObjectsExiledBySource
            | PreventDamageFromChosenColorUntilEndOfTurn { .. }
            | InstallDamagePreventionFromColor { .. }
            | TransformSagaSource
            | TransformSourceInPlace
            | SacrificeCreature { .. }
            | PutPlusOnePlusOneCounter { .. }
            | PutSourceOntoBattlefieldWithXPlusOneCounters
            | PutSourceOntoBattlefieldAttachedToTargetWithXPlusOneCounters { .. }
            | DealDamageToTargetEqualToChosenCostCreaturePower { .. }
            | TakeInitiative { .. }
            | AddPlusOnePlusOneCounters { .. }
            | GoadTargetUntilSourcesNextTurn { .. }
            | BecomeMonarch
            | PumpAllUntilEndOfTurn { .. }
            | DealDamageToControllerOfTarget { .. } => false,
        }
    }
    fn fs(&self, fs: &[EffectFrame]) -> bool {
        fs.iter().any(|f| self.f(f))
    }
    fn f(&self, f: &EffectFrame) -> bool {
        use EffectFrame::*;
        match f {
            #[cfg(feature = "eternal-fixtures")]
            MiracleDrawRemainderV1 { drawn, .. } => self.b(drawn),
            GenesisWaveV1 { choice, cards } => {
                !matches!(
                    self.scope,
                    ReferenceScopeV68::GenesisWave
                        | ReferenceScopeV68::Muldrotha
                        | ReferenceScopeV68::Tinybones
                        | ReferenceScopeV68::Liliana
                        | ReferenceScopeV68::Chandra
                        | ReferenceScopeV68::Kaito
                ) || self.bs(&crate::effect::genesis_wave_v1::sampler_bindings_v69(
                    choice,
                )) || self.bs(cards)
            }
            LilianaV1 { choice, selected } => {
                !matches!(
                    self.scope,
                    ReferenceScopeV68::Liliana
                        | ReferenceScopeV68::Chandra
                        | ReferenceScopeV68::Kaito
                ) || crate::effect::liliana_dreadhorde_v1::sampler_choice_conflicts_v73(
                    self.state, self.pool, choice,
                )
                .unwrap_or(true)
                    || self.bs(selected)
            }
            ChandraExileGrantV74 { capture, chosen } => {
                !matches!(
                    self.scope,
                    ReferenceScopeV68::Chandra | ReferenceScopeV68::Kaito
                ) || crate::effect::chandra_flameshaper_v1::sampler_exile_conflicts_v74(
                    self.state, self.pool, *capture,
                )
                .unwrap_or(true)
                    || self.raw(chosen.object)
            }
            CuratorV1 { .. }
            | BlasphemousEdictV1 { .. }
            | NonlandSacrificePaymentV1 { .. }
            | AleshaRaidAnswerV1 { .. }
            | SphinxsTutelageMillV1 { .. } => true,
            CopyTarget { choice, selected } => {
                self.copy(&choice.spell)
                    || self.fs(&choice.remaining)
                    || selected
                        .as_ref()
                        .and_then(|candidate| candidate.expected_object)
                        .is_some_and(|b| self.b(&b))
            }
            DiscardPaymentV1 { choice, selected } => {
                self.bs(&choice.hand) || self.bs(selected) || self.op(&choice.unpaid)
            }
            DiscardDraw { choice, selected } => {
                self.bs(&choice.hand) || self.bs(selected) || self.fs(&choice.remaining)
            }
            EternalSelectionV1 { choice, .. } => {
                #[cfg(feature = "popular-202612-fixtures")]
                if crate::popular_w07_v1::cover_search(choice) {
                    return true;
                }
                choice.is_extraction_search()
                    || self.bs(&choice.referenced_bindings())
                    || self.fs(&choice.remaining)
            }
            ExileBatchSelect { choice, .. } | ExileBatchResume { choice } => {
                self.fs(&choice.remaining)
                    || self.bs(&choice.cast)
                    || choice
                        .scans
                        .iter()
                        .any(|scan| self.bs(&scan.original_library) || self.bs(&scan.exiled))
            }
            Hideaway { choice, selected } => {
                self.bs(&choice.prefix) || self.bs(selected) || self.fs(&choice.remaining)
            }
            ExilePlay { choice, .. } | DiscoverRemainder { choice } => {
                choice.card.is_some_and(|b| self.b(&b))
                    || self.bs(&choice.rejected)
                    || self.bs(&choice.original_library)
                    || self.fs(&choice.remaining)
            }
            ConvokeLook { choice, selected } => {
                self.bs(&choice.prefix) || self.bs(selected) || self.fs(&choice.remaining)
            }
            WardPayment {
                choice, selected, ..
            } => self.bs(&choice.candidates) || self.bs(selected) || self.fs(&choice.remaining),
            PayGenericDrawV1 {
                expected_remaining_frames,
                ..
            } => self.fs(expected_remaining_frames),
            ApplySelectedObjectsV1 {
                original_candidates,
                selected,
                ..
            } => self.bs(original_candidates) || self.bs(selected),
            Program { op, .. } => self.op(op),
            MoveObjectsBatch { objects, .. }
            | MillLibraryBatch { objects, .. }
            | UntapObjectsBatch { objects, .. } => self.bs(objects),
            ReorderLibraryTop {
                expected_prefix,
                ordered,
                ..
            } => self.bs(expected_prefix) || self.bs(ordered),
            ShuffleLibrary { .. } => false,
            PutCardsFromHandOnLibraryTop {
                expected_hand,
                chosen,
                ..
            } => self.bs(expected_hand) || chosen.as_ref().is_some_and(|b| self.b(b)),
            OwnerLibraryPlacement {
                object,
                expected_remaining_frames,
                ..
            } => self.b(object) || self.fs(expected_remaining_frames),
            ScryLibrary {
                original_prefix,
                progress,
                ..
            } => {
                self.bs(original_prefix)
                    || match progress {
                        ScryProgress::BottomSubsetChosen { bottom_subset } => {
                            self.bs(bottom_subset)
                        }
                        ScryProgress::BottomOrderChosen {
                            bottom_subset,
                            ordered_bottom,
                        } => self.bs(bottom_subset) || self.bs(ordered_bottom),
                        ScryProgress::TopOrderChosen {
                            bottom_subset,
                            ordered_bottom,
                            ordered_top,
                        } => {
                            self.bs(bottom_subset)
                                || self.bs(ordered_bottom)
                                || self.bs(ordered_top)
                        }
                    }
            }
            SearchLibraryToHand {
                original_library,
                selected,
                ..
            }
            | SearchLibraryToBattlefieldTapped {
                original_library,
                selected,
                ..
            } => self.bs(original_library) || selected.as_ref().is_some_and(|b| self.b(b)),
            ResolveCounterUnlessPaysGeneric { .. }
            | ResolveCounterUnlessPaysLife { .. }
            | ResolveCounterTargetUnlessPaysGeneric { .. } => false, // target contracts cannot bind live hidden objects
            LookTopSelectByTypeToHandBottomRest {
                original_prefix,
                progress,
                ..
            }
            | LookTopPickToHandBottomRest {
                original_prefix,
                progress,
                ..
            } => {
                self.bs(original_prefix)
                    || match progress {
                        LibraryPartitionProgress::MatchingSubsetChosen { selected } => {
                            self.bs(selected)
                        }
                        LibraryPartitionProgress::RestOrderChosen {
                            selected,
                            ordered_rest,
                        } => self.bs(selected) || self.bs(ordered_rest),
                    }
            }
            SearchLibraryToHandMany {
                original_library,
                selected,
                ..
            }
            | SearchLibraryCardsToDestination {
                original_library,
                selected,
                ..
            } => self.bs(original_library) || self.bs(selected),
            ExileChosenGraveyardCard {
                original_graveyard,
                chosen,
                expected_remaining_frames,
                ..
            } => {
                self.bs(original_graveyard) || self.b(chosen) || self.fs(expected_remaining_frames)
            }
            ExileChosenMatchingGraveyardCard {
                original_graveyard,
                candidates,
                chosen,
                then,
                expected_remaining_frames,
                ..
            } => {
                self.bs(original_graveyard)
                    || self.bs(candidates)
                    || self.b(chosen)
                    || self.op(then)
                    || self.fs(expected_remaining_frames)
            }
            GrantChosenExilePlayPermission { .. } => true,
            SurveilLibraryOne {
                original_library,
                expected_remaining_frames,
                ..
            } => self.bs(original_library) || self.fs(expected_remaining_frames),
            SurveilLibraryMany {
                original_library,
                graveyard_order,
                kept_order,
                expected_remaining_frames,
                ..
            } => {
                self.bs(original_library)
                    || self.bs(graveyard_order)
                    || kept_order.as_ref().is_some_and(|order| self.bs(order))
                    || self.fs(expected_remaining_frames)
            }
            SacrificeChosenCreature {
                original_candidates,
                chosen,
                expected_remaining_frames,
                ..
            } => {
                self.bs(original_candidates) || self.b(chosen) || self.fs(expected_remaining_frames)
            }
            PayManaThen {
                then,
                expected_remaining_frames,
                ..
            } => self.op(then) || self.fs(expected_remaining_frames),
            RevealedLibraryToGraveyardBatch {
                original_prefix,
                objects,
                ..
            } => self.bs(original_prefix) || self.bs(objects),
            DiscardRevealedHandCard {
                original_hand,
                eligible,
                selected,
                ..
            } => self.bs(original_hand) || self.bs(eligible) || self.b(selected),
            DiscardBasicLandInstead {
                original_hand,
                eligible,
                selected,
                ..
            } => {
                self.bs(original_hand)
                    || self.bs(eligible)
                    || selected.as_ref().is_some_and(|b| self.b(b))
            }
            BeginSearchLibraryToBattlefieldTapped {
                expected_remaining_frames,
                ..
            } => self.fs(expected_remaining_frames),
            LinkedExileChosenHandCard {
                original_hand,
                chosen,
                source,
                expected_remaining_frames,
                ..
            } => {
                self.bs(original_hand)
                    || self.b(chosen)
                    || self.a(source)
                    || self.fs(expected_remaining_frames)
            }
            EnterUndercityRoom {
                binding,
                expected_remaining_frames,
                ..
            } => self.a(&binding.source) || self.fs(expected_remaining_frames),
            ResolveUndercityThrone {
                binding,
                original_library,
                revealed_prefix,
                candidates,
                chosen,
                expected_remaining_frames,
                ..
            } => {
                self.a(&binding.source)
                    || self.bs(original_library)
                    || self.bs(revealed_prefix)
                    || self.bs(candidates)
                    || self.b(chosen)
                    || self.fs(expected_remaining_frames)
            }
            LookAtTopMayReveal { top, then, .. } => self.b(top) || self.op(then),
        }
    }
    fn purpose(&self, p: &EffectTargetSelectionPurpose) -> bool {
        use EffectTargetSelectionPurpose::*;
        match p {
            GenesisWaveCardsV1 { choice } => {
                !matches!(
                    self.scope,
                    ReferenceScopeV68::GenesisWave
                        | ReferenceScopeV68::Muldrotha
                        | ReferenceScopeV68::Tinybones
                        | ReferenceScopeV68::Liliana
                        | ReferenceScopeV68::Chandra
                        | ReferenceScopeV68::Kaito
                ) || self.bs(&crate::effect::genesis_wave_v1::sampler_bindings_v69(
                    choice,
                ))
            }
            LilianaV1 { choice } => {
                !matches!(
                    self.scope,
                    ReferenceScopeV68::Liliana
                        | ReferenceScopeV68::Chandra
                        | ReferenceScopeV68::Kaito
                ) || crate::effect::liliana_dreadhorde_v1::sampler_choice_conflicts_v73(
                    self.state, self.pool, choice,
                )
                .unwrap_or(true)
            }
            ChandraExileV74 { capture } => {
                !matches!(
                    self.scope,
                    ReferenceScopeV68::Chandra | ReferenceScopeV68::Kaito
                ) || crate::effect::chandra_flameshaper_v1::sampler_exile_conflicts_v74(
                    self.state, self.pool, *capture,
                )
                .unwrap_or(true)
            }
            CuratorCardsV1 { .. }
            | BlasphemousEdictV1 { .. }
            | NonlandSacrificePaymentV1 { .. }
            | SphinxsTutelageMillOrderV1 { .. } => true,
            ChooseNewlyExiledCard { .. } => true,
            CopyTarget { choice } => self.copy(&choice.spell) || self.fs(&choice.remaining),
            DiscardPaymentV1 { choice } => self.bs(&choice.hand) || self.op(&choice.unpaid),
            DiscardDraw { choice } => self.bs(&choice.hand) || self.fs(&choice.remaining),
            EternalV1 { choice } => {
                #[cfg(feature = "popular-202612-fixtures")]
                if crate::popular_w07_v1::cover_search(choice) {
                    return true;
                }
                choice.is_extraction_search()
                    || self.bs(&choice.referenced_bindings())
                    || self.fs(&choice.remaining)
            }
            ExileBatch { choice } => {
                self.fs(&choice.remaining)
                    || self.bs(&choice.cast)
                    || choice
                        .scans
                        .iter()
                        .any(|scan| self.bs(&scan.original_library) || self.bs(&scan.exiled))
            }
            Hideaway { choice } => self.bs(&choice.prefix) || self.fs(&choice.remaining),
            ConvokeLook { choice } => self.bs(&choice.prefix) || self.fs(&choice.remaining),
            WardCards { choice } => self.bs(&choice.candidates) || self.fs(&choice.remaining),
            OrderIntoGraveyard { .. } | OrderMilledIntoGraveyard => false,
            OrderProgenitusGraveyardV1 { original, .. } => self.bs(original),
            StandardBreachChoiceV1 {
                chosen,
                original_candidates,
                later,
                ..
            } => {
                self.bs(chosen)
                    || self.bs(original_candidates)
                    || later.as_ref().is_some_and(|(_, cards)| self.bs(cards))
            }
            AttachCopiedAuraV1 { .. } => true,
            AttachReturningAura {
                aura,
                original_candidates,
                ..
            } => self.b(aura) || self.bs(original_candidates),
            OrderLookedLibraryTop {
                original_prefix, ..
            }
            | OrderRevealedIntoGraveyard {
                original_prefix, ..
            } => self.bs(original_prefix),
            PutHandCardOnLibraryTop { original_hand, .. } => self.bs(original_hand),
            SurveilLibraryOne {
                original_library,
                expected_remaining_frames,
                ..
            } => self.bs(original_library) || self.fs(expected_remaining_frames),
            SurveilLibraryMany {
                original_library,
                graveyard_order,
                expected_remaining_frames,
                ..
            } => {
                self.bs(original_library)
                    || graveyard_order.as_ref().is_some_and(|order| self.bs(order))
                    || self.fs(expected_remaining_frames)
            }
            ScryLibrary {
                original_prefix,
                stage,
                ..
            } => {
                self.bs(original_prefix)
                    || match stage {
                        ScrySelectionStage::ChooseBottomSubset => false,
                        ScrySelectionStage::OrderBottom { bottom_subset } => self.bs(bottom_subset),
                        ScrySelectionStage::OrderRetainedTop {
                            bottom_subset,
                            ordered_bottom,
                        } => self.bs(bottom_subset) || self.bs(ordered_bottom),
                    }
            }
            SearchLibraryToHand {
                original_library, ..
            }
            | SearchLibraryToHandMany {
                original_library, ..
            }
            | SearchLibraryCardsToDestination {
                original_library, ..
            }
            | SearchLibraryToBattlefieldTapped {
                original_library, ..
            } => self.bs(original_library),
            LookTopTakeCreatureManaValueAtMostToHand {
                original_prefix, ..
            } => self.bs(original_prefix),
            LookTopSelectByTypeToHandBottomRest {
                original_prefix,
                stage,
                ..
            }
            | LookTopPickToHandBottomRest {
                original_prefix,
                stage,
                ..
            } => {
                self.bs(original_prefix)
                    || match stage {
                        LibraryPartitionSelectionStage::ChooseMatchingSubset => false,
                        LibraryPartitionSelectionStage::OrderRest { selected } => self.bs(selected),
                    }
            }
            ExileOneFromGraveyard {
                original_graveyard, ..
            } => self.bs(original_graveyard),
            ExileOneMatchingFromGraveyard {
                original_graveyard,
                candidates,
                then,
                ..
            } => self.bs(original_graveyard) || self.bs(candidates) || self.op(then),
            CrystalDiscardAfterDamageV2 { .. } => true,
            SelectObjectsV1 {
                original_candidates,
                ..
            }
            | SacrificeCreature {
                original_candidates,
                ..
            }
            | StandardChoosePermanentV1 {
                original_candidates,
                ..
            }
            | StandardSeparatePilesV1 {
                original_candidates,
                ..
            }
            | StandardDiscardToDrawV1 {
                original_candidates,
                ..
            }
            | UntapLands {
                original_candidates,
                ..
            } => self.bs(original_candidates),
            StandardCopyTargetV1 {
                copy_source,
                original_candidates,
                ..
            } => {
                self.raw(*copy_source)
                    || original_candidates
                        .iter()
                        .any(|t| matches!(t, crate::state::Target::Object(id) if self.raw(*id)))
            }
            DuressDiscard {
                original_hand,
                eligible,
                ..
            }
            | DiscardBasicLandInstead {
                original_hand,
                eligible,
                ..
            } => self.bs(original_hand) || self.bs(eligible),
            LinkedExileNonlandFromRevealedHand {
                original_hand,
                source,
                ..
            } => self.bs(original_hand) || self.a(source),
            UndercityThroneCreature {
                binding,
                original_library,
                revealed_prefix,
                candidates,
                ..
            } => {
                self.a(&binding.source)
                    || self.bs(original_library)
                    || self.bs(revealed_prefix)
                    || self.bs(candidates)
            }
        }
    }
    fn choice(&self, c: &PendingEffectChoice) -> bool {
        match c {
            PendingEffectChoice::SelectTargets {
                selected,
                legal,
                purpose,
                ..
            } => {
                self.purpose(purpose)
                    || selected.iter().chain(legal).any(|c| {
                        c.expected_object.as_ref().is_some_and(|b| self.b(b))
                            || matches!(c.target,crate::state::Target::Object(id) if self.raw(id))
                    })
            }
            PendingEffectChoice::ChooseOption {
                options, purpose, ..
            } => {
                options.iter().any(|o| self.op(o)) || {
                    use EffectOptionChoicePurpose::*;
                    match purpose {
                        PayGenericDrawV1 {
                            expected_remaining_frames,
                            ..
                        } => self.fs(expected_remaining_frames),
                        Generic => false,
                        ChooseTextColorWordV1 { .. } => true,
                        CrystalPreventionV1 { .. } => true,
                        CreatureChoiceV1 {
                            kind,
                            expected_remaining_frames,
                        } => self.creature_choice(kind) || self.fs(expected_remaining_frames),
                        OwnerLibraryTopOrBottom {
                            object,
                            expected_remaining_frames,
                            ..
                        }
                        | OwnerLibrarySecondOrBottom {
                            object,
                            expected_remaining_frames,
                            ..
                        } => self.b(object) || self.fs(expected_remaining_frames),
                        ExploreNonlandTop { top, .. } | SurveilTopCard { top, .. } => self.b(top),
                        ChooseColor {
                            expected_remaining_frames,
                            ..
                        }
                        | StandardManaCombinationV1 {
                            expected_remaining_frames,
                            ..
                        } => self.fs(expected_remaining_frames),
                        UndercityRoute {
                            binding,
                            expected_remaining_frames,
                            ..
                        } => self.a(&binding.source) || self.fs(expected_remaining_frames),
                    }
                }
            }
            PendingEffectChoice::ChooseBoolean { purpose, .. } => {
                use EffectBooleanChoicePurpose::*;
                match purpose {
                    CuratorPileV1 { .. } => true,
                    AleshaRaidReturnV1 => self.scope == ReferenceScopeV68::Legacy,
                    ExilePlay { choice } => {
                        choice.card.is_some_and(|b| self.b(&b))
                            || self.bs(&choice.rejected)
                            || self.bs(&choice.original_library)
                            || self.fs(&choice.remaining)
                    }
                    WardLife { choice } => {
                        self.bs(&choice.candidates) || self.fs(&choice.remaining)
                    }
                    ShuffleLibrary { .. }
                    | CounterUnlessPaysGeneric { .. }
                    | CounterUnlessPaysLife { .. }
                    | CounterTargetUnlessPaysGeneric { .. } => false,
                    PayManaThen { then, .. } => self.op(then),
                    SearchLibraryToBattlefieldTapped {
                        expected_remaining_frames,
                        ..
                    } => self.fs(expected_remaining_frames),
                    PayExileFromGraveyardThen {
                        original_graveyard,
                        candidates,
                        then,
                        ..
                    } => self.bs(original_graveyard) || self.bs(candidates) || self.op(then),
                    LookAtTopMayRevealThen { top, then, .. } => self.b(top) || self.op(then),
                    StandardSacrificePileV1 {
                        pile_a,
                        pile_b,
                        expected_remaining_frames,
                        ..
                    } => self.bs(pile_a) || self.bs(pile_b) || self.fs(expected_remaining_frames),
                    StandardMayBecomeEverflameV1 {
                        source,
                        expected_remaining_frames,
                        ..
                    } => self.b(source) || self.fs(expected_remaining_frames),
                }
            }
        }
    }
}

pub(super) fn op_conflicts(state: &GameState, pool: &[ObjectId], op: &EffectOp) -> bool {
    Scan {
        state,
        pool,
        scope: ReferenceScopeV68::Legacy,
    }
    .op(op)
}
pub(super) fn op_conflicts_call_v62(state: &GameState, pool: &[ObjectId], op: &EffectOp) -> bool {
    Scan {
        state,
        pool,
        scope: ReferenceScopeV68::Call,
    }
    .op(op)
}
pub(super) fn op_conflicts_genesis_wave_v69(
    state: &GameState,
    pool: &[ObjectId],
    op: &EffectOp,
) -> bool {
    Scan {
        state,
        pool,
        scope: ReferenceScopeV68::GenesisWave,
    }
    .op(op)
}
pub(super) fn op_conflicts_muldrotha_v71(
    state: &GameState,
    pool: &[ObjectId],
    op: &EffectOp,
) -> bool {
    Scan {
        state,
        pool,
        scope: ReferenceScopeV68::Muldrotha,
    }
    .op(op)
}
pub(super) fn op_conflicts_tinybones_v72(
    state: &GameState,
    pool: &[ObjectId],
    op: &EffectOp,
) -> bool {
    Scan {
        state,
        pool,
        scope: ReferenceScopeV68::Tinybones,
    }
    .op(op)
}
pub(super) fn op_conflicts_liliana_v73(
    state: &GameState,
    pool: &[ObjectId],
    op: &EffectOp,
) -> bool {
    Scan {
        state,
        pool,
        scope: ReferenceScopeV68::Liliana,
    }
    .op(op)
}
pub(super) fn op_conflicts_chandra_v74(
    state: &GameState,
    pool: &[ObjectId],
    op: &EffectOp,
) -> bool {
    Scan {
        state,
        pool,
        scope: ReferenceScopeV68::Chandra,
    }
    .op(op)
}
pub(super) fn op_conflicts_end_turn_v68(
    state: &GameState,
    pool: &[ObjectId],
    op: &EffectOp,
) -> bool {
    Scan {
        state,
        pool,
        scope: ReferenceScopeV68::EndTurn,
    }
    .op(op)
}

fn continuation_conflicts(
    s: &Scan<'_>,
    p: &EffectContinuation,
    plan: Option<&crate::effect::library_choice_search_v2::Plan>,
) -> bool {
    if s.fs(&p.frames)
        || p.choice.as_ref().is_some_and(|c| {
            if !plan.is_some_and(|p| p.matches(c)) {
                return s.choice(c);
            }
            // Throne exempts only its private full-library snapshot. Public
            // reveal, source and selected/legal references still cannot move.
            if let PendingEffectChoice::SelectTargets {
                purpose:
                    EffectTargetSelectionPurpose::UndercityThroneCreature {
                        binding,
                        revealed_prefix,
                        candidates,
                        ..
                    },
                selected,
                legal,
                ..
            } = c
            {
                s.a(&binding.source)
                    || s.bs(revealed_prefix)
                    || s.bs(candidates)
                    || selected.iter().chain(legal).any(|c| {
                        c.expected_object.as_ref().is_some_and(|b| s.b(b))
                            || matches!(c.target,crate::state::Target::Object(id) if s.raw(id))
                    })
            } else {
                false
            }
        })
        || p.ctx.discarded.iter().any(|id| s.raw(*id))
        || p.ctx
            .targets
            .iter()
            .any(|t| matches!(t,crate::state::Target::Object(id) if s.raw(*id)))
        || p.ctx
            .hidden_ability_source
            .is_some_and(|x| s.same(x.object, x.zone_change_count))
        || p.ctx
            .ability_source_contract
            .as_ref()
            .is_some_and(|a| s.a(a))
        || p.ctx
            .cauldron_grant
            .0
            .as_ref()
            .is_some_and(|grant| s.a(&grant.host) || s.a(&grant.donor))
    {
        return true;
    }
    if let Some(g) = &p.answered_choice_guard {
        use EffectAnsweredChoiceGuard::*;
        let guard_conflicts = match g {
            StandardSelection { frame } => s.f(frame),
            CreatureChoiceV1 {
                kind,
                remaining_frames,
                ..
            } => s.creature_choice(kind) || s.fs(remaining_frames),
            OwnerLibrarySecondOrBottom { frame }
            | CounterUnlessPaysGeneric { frame }
            | CounterUnlessPaysLife { frame }
            | ChosenExilePlayPermission { frame }
            | CounterTargetUnlessPaysGeneric { frame }
            | ExileOneFromGraveyard { frame }
            | SurveilLibraryOne { frame }
            | SurveilLibraryMany { frame }
            | ExileOneMatchingFromGraveyard { frame }
            | SacrificeCreature { frame }
            | PayManaThen { frame }
            | LinkedExileFromRevealedHand { frame }
            | SearchLibraryToBattlefieldTapped { frame }
            | UndercityRoute { frame }
            | UndercityThrone { frame } => s.f(frame),
            AttachCopiedAuraV1 { .. } => true,
            AttachReturningAura {
                aura,
                host,
                remaining_frames,
                ..
            } => s.b(aura) || s.b(host) || s.fs(remaining_frames),
            StandardChosenPermanentV1 {
                chosen,
                remaining_frames,
                ..
            } => s.b(chosen) || s.fs(remaining_frames),
            StandardPilesSeparatedV1 {
                pile_a,
                pile_b,
                remaining_frames,
                ..
            } => s.bs(pile_a) || s.bs(pile_b) || s.fs(remaining_frames),
            StandardPileChosenV1 {
                pile,
                remaining_frames,
                ..
            } => s.bs(pile) || s.fs(remaining_frames),
            StandardBreachChosenV1 {
                cards,
                remaining_frames,
                ..
            }
            | StandardDiscardChosenV1 {
                cards,
                remaining_frames,
                ..
            } => s.bs(cards) || s.fs(remaining_frames),
            StandardEverflameChosenV1 {
                source,
                remaining_frames,
                ..
            } => s.b(source) || s.fs(remaining_frames),
            StandardCopyRetargetedV1 {
                copy_source,
                target,
                remaining_frames,
                ..
            } => {
                s.raw(*copy_source)
                    || matches!(target, crate::state::Target::Object(id) if s.raw(*id))
                    || s.fs(remaining_frames)
            }
        };
        if guard_conflicts {
            return true;
        }
    }
    false
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ReferenceScopeV68 {
    Legacy,
    EndTurn,
    Call,
    GenesisWave,
    Muldrotha,
    Tinybones,
    Liliana,
    Chandra,
    Kaito,
}

pub(super) fn conflicts(
    state: &GameState,
    pool: &[ObjectId],
    plan: Option<&crate::effect::library_choice_search_v2::Plan>,
) -> bool {
    conflicts_in_scope(state, pool, plan, ReferenceScopeV68::Legacy)
}
pub(super) fn conflicts_end_turn_v68(
    state: &GameState,
    pool: &[ObjectId],
    plan: Option<&crate::effect::library_choice_search_v2::Plan>,
) -> bool {
    conflicts_in_scope(state, pool, plan, ReferenceScopeV68::EndTurn)
}
pub(super) fn conflicts_call_v62(
    state: &GameState,
    pool: &[ObjectId],
    plan: Option<&crate::effect::library_choice_search_v2::Plan>,
) -> bool {
    conflicts_in_scope(state, pool, plan, ReferenceScopeV68::Call)
}
pub(super) fn conflicts_genesis_wave_v69(
    state: &GameState,
    pool: &[ObjectId],
    plan: Option<&crate::effect::library_choice_search_v2::Plan>,
) -> bool {
    conflicts_in_scope(state, pool, plan, ReferenceScopeV68::GenesisWave)
}
pub(super) fn conflicts_muldrotha_v71(
    state: &GameState,
    pool: &[ObjectId],
    plan: Option<&crate::effect::library_choice_search_v2::Plan>,
) -> bool {
    conflicts_in_scope(state, pool, plan, ReferenceScopeV68::Muldrotha)
}
pub(super) fn conflicts_tinybones_v72(
    state: &GameState,
    pool: &[ObjectId],
    plan: Option<&crate::effect::library_choice_search_v2::Plan>,
) -> bool {
    conflicts_in_scope(state, pool, plan, ReferenceScopeV68::Tinybones)
}
pub(super) fn conflicts_liliana_v73(
    state: &GameState,
    pool: &[ObjectId],
    plan: Option<&crate::effect::library_choice_search_v2::Plan>,
) -> bool {
    conflicts_in_scope(state, pool, plan, ReferenceScopeV68::Liliana)
}
pub(super) fn op_conflicts_kaito_v75(state: &GameState, pool: &[ObjectId], op: &EffectOp) -> bool {
    Scan {
        state,
        pool,
        scope: ReferenceScopeV68::Kaito,
    }
    .op(op)
}

pub(super) fn conflicts_kaito_v75(
    state: &GameState,
    pool: &[ObjectId],
    plan: Option<&crate::effect::library_choice_search_v2::Plan>,
) -> bool {
    conflicts_in_scope(state, pool, plan, ReferenceScopeV68::Kaito)
}
pub(super) fn conflicts_chandra_v74(
    state: &GameState,
    pool: &[ObjectId],
    plan: Option<&crate::effect::library_choice_search_v2::Plan>,
) -> bool {
    conflicts_in_scope(state, pool, plan, ReferenceScopeV68::Chandra)
}
fn conflicts_in_scope(
    state: &GameState,
    pool: &[ObjectId],
    plan: Option<&crate::effect::library_choice_search_v2::Plan>,
    scope: ReferenceScopeV68,
) -> bool {
    let s = Scan { state, pool, scope };
    // These records are normally written directly to history without ever
    // passing through the pending event log. Check both before permutation.
    if state
        .engine
        .event_history
        .of_kinds_v2(&[
            EventKindV1::SpellResolutionOptionalCostOfferedV1,
            EventKindV1::SpellCopyCreatedV1,
            EventKindV1::SpellCopyCeasedV1,
        ])
        .any(|(_, event)| s.spell_record(event))
    {
        return true;
    }
    if crate::engine::pending_martyr_reveal_v1(state)
        || crate::controlled_creature_grants_v1::validate_color_history(state).is_err()
        || state
            .engine
            .event_history
            .scan_for_v1(&[EventKindV1::ProtectionSourceColorDepartureV1])
            .iter()
            .any(|event| match event {
                crate::event::CommittedEvent::ProtectionSourceColorDepartureV1 {
                    snapshot, ..
                } => s.color_departure(snapshot),
                _ => false,
            })
    {
        return true;
    }
    if scope != ReferenceScopeV68::Legacy
        && state
            .engine
            .event_log
            .iter()
            .any(|event| matches!(event, crate::event::CommittedEvent::AleshaPowerLkiV1 { .. }))
        && [PlayerId::P0, PlayerId::P1].into_iter().any(|viewer| {
            if matches!(
                scope,
                ReferenceScopeV68::Tinybones
                    | ReferenceScopeV68::Liliana
                    | ReferenceScopeV68::Chandra
                    | ReferenceScopeV68::Kaito
            ) {
                crate::graveyard_return_public_v61::capture_tinybones_compat_v72(state, viewer)
                    .is_err()
            } else {
                crate::graveyard_return_public_v61::capture_complete_call_v62(state, viewer)
                    .is_err()
            }
        })
    {
        return true;
    }
    if matches!(
        scope,
        ReferenceScopeV68::EndTurn
            | ReferenceScopeV68::GenesisWave
            | ReferenceScopeV68::Muldrotha
            | ReferenceScopeV68::Tinybones
            | ReferenceScopeV68::Liliana
            | ReferenceScopeV68::Chandra
            | ReferenceScopeV68::Kaito
    ) && crate::engine::time_stop_v1::sampler_conflicts_v68(state, pool).unwrap_or(true)
    {
        return true;
    }
    if state
        .engine
        .event_history
        .scan_for_v1(&[
            EventKindV1::MuldrothaOptionsV1,
            EventKindV1::MuldrothaSelectedV1,
            EventKindV1::MuldrothaPlayedV1,
        ])
        .iter()
        .any(|event| {
            matches!(
                event,
                crate::event::CommittedEvent::MuldrothaOptionsV1 { .. }
                    | crate::event::CommittedEvent::MuldrothaSelectedV1 { .. }
                    | crate::event::CommittedEvent::MuldrothaPlayedV1 { .. }
            )
        })
        && (!matches!(
            scope,
            ReferenceScopeV68::Muldrotha
                | ReferenceScopeV68::Tinybones
                | ReferenceScopeV68::Liliana
                | ReferenceScopeV68::Chandra
                | ReferenceScopeV68::Kaito
        ) || crate::engine::muldrotha_v1::sampler_conflicts_v71(state, pool).unwrap_or(true))
    {
        return true;
    }
    if state
        .engine
        .event_history
        .scan_for_v1(&[EventKindV1::TinybonesV72])
        .iter()
        .any(|event| matches!(event, crate::event::CommittedEvent::TinybonesV72 { .. }))
        && (!matches!(
            scope,
            ReferenceScopeV68::Tinybones
                | ReferenceScopeV68::Liliana
                | ReferenceScopeV68::Chandra
                | ReferenceScopeV68::Kaito
        ) || crate::engine::tinybones_v72::sampler_conflicts_v72(state, pool).unwrap_or(true))
    {
        return true;
    }
    if state
        .engine
        .event_history
        .scan_for_v1(&[EventKindV1::LilianaDreadhordeV1])
        .iter()
        .any(|event| {
            matches!(
                event,
                crate::event::CommittedEvent::LilianaDreadhordeV1 { .. }
            )
        })
        && (!matches!(
            scope,
            ReferenceScopeV68::Liliana | ReferenceScopeV68::Chandra | ReferenceScopeV68::Kaito
        ) || crate::effect::liliana_dreadhorde_v1::sampler_conflicts_v73(state, pool)
            .unwrap_or(true))
    {
        return true;
    }
    if state
        .engine
        .event_history
        .scan_for_v1(&[EventKindV1::ChandraFlameshaperV74])
        .iter()
        .any(|event| {
            matches!(
                event,
                crate::event::CommittedEvent::ChandraFlameshaperV74 { .. }
            )
        })
        && (!matches!(scope, ReferenceScopeV68::Chandra | ReferenceScopeV68::Kaito)
            || crate::effect::chandra_flameshaper_v1::sampler_conflicts_v74(state, pool)
                .unwrap_or(true))
    {
        return true;
    }
    if (state
        .engine
        .event_history
        .scan_for_v1(&[EventKindV1::KaitoCunningV75])
        .iter()
        .any(|event| matches!(event, crate::event::CommittedEvent::KaitoCunningV75 { .. }))
        || state
            .engine
            .event_log
            .iter()
            .any(|e| matches!(e, crate::event::CommittedEvent::KaitoCunningV75 { .. })))
        && (scope != ReferenceScopeV68::Kaito
            || crate::effect::kaito_cunning_v75::sampler_conflicts_v75(state, pool).unwrap_or(true))
    {
        return true;
    }
    if state
        .engine
        .event_history
        .scan_for_v1(&[EventKindV1::VivienReidV1])
        .iter()
        .any(|event| matches!(event, crate::event::CommittedEvent::VivienReidV1 { .. }))
        || state.engine.event_log.iter().any(|e| {
            matches!(
                e,
                crate::event::CommittedEvent::VivienReidV1 { .. }
                    | crate::event::CommittedEvent::TinybonesV72 { .. }
                    | crate::event::CommittedEvent::LilianaDreadhordeV1 { .. }
                    | crate::event::CommittedEvent::ChandraFlameshaperV74 { .. }
            )
        })
    {
        return true;
    }
    if crate::engine::ordinary_cleanup_v1::validate(state).is_err()
        || crate::engine::ordinary_cleanup_v1::conflicts(state, pool)
    {
        return true;
    }
    // Retained original-world mechanisms require their qualified sampler.
    if crate::drake_hatcher_v1::custody::relevant(state)
        || state.engine.event_history.iter().any(|e| {
            matches!(
                e,
                crate::event::CommittedEvent::DrakeJournalV1 { .. }
                    | crate::event::CommittedEvent::DrakeHistoryRefV1 { .. }
                    | crate::event::CommittedEvent::ConquerorGainReplayBorrowV49 { .. }
            )
        })
        || crate::bloodthirsty_conqueror_v49::has_history(state)
        || crate::doubling_season_v48::requires_successor(state)
        || crate::soul_counters_v1::has_history(state)
    {
        return true;
    }
    if state
        .engine
        .event_history
        .scan_for_v1(&[EventKindV1::FaebloomJournalV43])
        .iter()
        .any(|e| matches!(e, crate::event::CommittedEvent::FaebloomJournalV43 { .. }))
    {
        return true;
    }
    if !state.engine.twinflame_combat_v38.is_empty() {
        return true;
    }
    // This sampler has no qualified migration for the independently retained
    // payment, removal and completion ownership of a Librarian activation.
    if state
        .engine
        .event_history
        .scan_for_v1(&[
            EventKindV1::TimeStopJournalV1,
            EventKindV1::GenesisWaveProgressV1,
            EventKindV1::GenesisWaveFinishedV1,
            EventKindV1::SphinxsTutelageDrawV1,
            EventKindV1::SphinxsTutelageCollectedV1,
            EventKindV1::SphinxsTutelagePublishedV1,
            EventKindV1::SphinxsTutelageMillStartedV1,
            EventKindV1::SphinxsTutelageMillBatchV1,
            EventKindV1::KinshipEntryV1,
            EventKindV1::BannerEntryOperationStartedV1,
            EventKindV1::BannerEntryColorCapturedV1,
            EventKindV1::BannerEntryColorChosenV1,
            EventKindV1::BannerEntryColorCommittedV1,
            EventKindV1::BannerEntryOperationCompletedV1,
            EventKindV1::LibrarianActivationCommittedV1,
            EventKindV1::LibrarianActivationCounterRemovalV1,
            EventKindV1::LibrarianActivationOperationV1,
            EventKindV1::LibrarianActivationFinishedV1,
            EventKindV1::VampireGourmandResolutionBoundaryV1,
            EventKindV1::VampireGourmandCostOperationV2,
            EventKindV1::VampireGourmandCleanupV2,
            EventKindV1::VampireGourmandExpiredV2,
            EventKindV1::VampireGourmandAttackCaptureV2,
            EventKindV1::VampireGourmandCollectedV2,
            EventKindV1::VampireGourmandPublishedV2,
            EventKindV1::VampireGourmandCounterRemovedV2,
            EventKindV1::VampireGourmandCounterClosedV2,
            EventKindV1::RaidEntryCaptureV1,
            EventKindV1::RaidEntryPublishedV1,
            EventKindV1::RaidEntryDroppedV1,
            EventKindV1::RaidEntryCounteredV1,
            EventKindV1::RaidEntryStartedV1,
            EventKindV1::GorehornDepartureV1,
            EventKindV1::GorehornPublishedV1,
            EventKindV1::GorehornPreparedV1,
            EventKindV1::GorehornDamageOperationV1,
            EventKindV1::GorehornOperationV1,
            EventKindV1::GorehornCrystalBeginV1,
            EventKindV1::GorehornCrystalCompletionV1,
            EventKindV1::EquipmentDamagePublishedV4,
            EventKindV1::EquipmentDamageDepartureV4,
            EventKindV1::EquipmentDamagePreparedV4,
            EventKindV1::EquipmentDamageClosedV4,
            EventKindV1::EquipmentDamageCounterRemovalV4,
            EventKindV1::ZulAshurPublishedV1,
            EventKindV1::ZulAshurRemovedV1,
            EventKindV1::ZulAshurInstalledV1,
            EventKindV1::ZulAshurCleanupEnteredV1,
            EventKindV1::ZulAshurCleanupV1,
            EventKindV1::ZulAshurExpiredV1,
            EventKindV1::ZulAshurRemovalInputV1,
            EventKindV1::FaebloomJournalV43,
            EventKindV1::FakeJournalV50,
            EventKindV1::InspirationResolutionBoundaryV1,
            EventKindV1::TwinflameReplacementInputV38,
            EventKindV1::TwinflameReplacementOperationV38,
            EventKindV1::TwinflameDamagePreparationV38,
            EventKindV1::TwinflameCombatPublishedV38,
            EventKindV1::TwinflameCombatInputV38,
            EventKindV1::TwinflameCombatOperationV38,
            EventKindV1::TwinflameDynamicDamageSampleV38,
            EventKindV1::TwinflameFieryCaptureV38,
            EventKindV1::TwinflameFieryFinishedV38,
            EventKindV1::InspirationResolutionInputV1,
            EventKindV1::InspirationResolutionOperationV1,
            EventKindV1::InspirationEngineDepartureV1,
            EventKindV1::MandatoryCastPaymentV1,
            EventKindV1::MandatoryCastPaymentInputV1,
            EventKindV1::TokenCreationReplacementV48,
            EventKindV1::PlusCounterReplacementV48,
            EventKindV1::TokenCreationInputV48,
            EventKindV1::TokenAttachmentJournalV48,
            EventKindV1::BaitTransferInputV48,
            EventKindV1::BaitTransferAppliedV48,
            EventKindV1::PlusCounterInputV48,
            EventKindV1::DrakusethDamageSourceV76,
            EventKindV1::NishobaDamageSourceV1,
            EventKindV1::FullTextTriggerCapturedV1,
            EventKindV1::FullTextBatchEntryV1,
            EventKindV1::FullTextRestrictedUseV1,
            EventKindV1::OrderedGraveyardControlGainedV1,
            EventKindV1::MartyrRevealPaidV1,
        ])
        .iter()
        .any(|event| match event {
            crate::event::CommittedEvent::NishobaDamageSourceV1 { source, .. }
            | crate::event::CommittedEvent::MartyrRevealPaidV1 { source, .. } => {
                s.historical_ability(source)
            }
            crate::event::CommittedEvent::TimeStopJournalV1 { .. } => !matches!(
                scope,
                ReferenceScopeV68::EndTurn
                    | ReferenceScopeV68::GenesisWave
                    | ReferenceScopeV68::Muldrotha
                    | ReferenceScopeV68::Tinybones
                    | ReferenceScopeV68::Liliana
                    | ReferenceScopeV68::Chandra
                    | ReferenceScopeV68::Kaito
            ),
            crate::event::CommittedEvent::GenesisWaveProgressV1 { .. }
            | crate::event::CommittedEvent::GenesisWaveFinishedV1 { .. } => !matches!(
                scope,
                ReferenceScopeV68::GenesisWave
                    | ReferenceScopeV68::Muldrotha
                    | ReferenceScopeV68::Tinybones
                    | ReferenceScopeV68::Liliana
                    | ReferenceScopeV68::Chandra
                    | ReferenceScopeV68::Kaito
            ),
            crate::event::CommittedEvent::SphinxsTutelageDrawV1 { .. }
            | crate::event::CommittedEvent::SphinxsTutelageCollectedV1 { .. }
            | crate::event::CommittedEvent::SphinxsTutelagePublishedV1 { .. }
            | crate::event::CommittedEvent::SphinxsTutelageMillStartedV1 { .. }
            | crate::event::CommittedEvent::SphinxsTutelageMillBatchV1 { .. }
            | crate::event::CommittedEvent::KinshipEntryV1 { .. }
            | crate::event::CommittedEvent::BannerEntryOperationStartedV1 { .. }
            | crate::event::CommittedEvent::BannerEntryColorCapturedV1 { .. }
            | crate::event::CommittedEvent::BannerEntryColorChosenV1 { .. }
            | crate::event::CommittedEvent::BannerEntryColorCommittedV1 { .. }
            | crate::event::CommittedEvent::BannerEntryOperationCompletedV1 { .. }
            | crate::event::CommittedEvent::LibrarianActivationCommittedV1 { .. }
            | crate::event::CommittedEvent::LibrarianActivationCounterRemovalV1 { .. }
            | crate::event::CommittedEvent::LibrarianActivationOperationV1 { .. }
            | crate::event::CommittedEvent::LibrarianActivationFinishedV1 { .. }
            | crate::event::CommittedEvent::VampireGourmandResolutionBoundaryV1 { .. }
            | crate::event::CommittedEvent::VampireGourmandCostOperationV2 { .. }
            | crate::event::CommittedEvent::VampireGourmandCleanupV2 { .. }
            | crate::event::CommittedEvent::VampireGourmandExpiredV2 { .. }
            | crate::event::CommittedEvent::VampireGourmandAttackCaptureV2 { .. }
            | crate::event::CommittedEvent::VampireGourmandCollectedV2 { .. }
            | crate::event::CommittedEvent::VampireGourmandPublishedV2 { .. }
            | crate::event::CommittedEvent::VampireGourmandCounterRemovedV2 { .. }
            | crate::event::CommittedEvent::VampireGourmandCounterClosedV2 { .. }
            | crate::event::CommittedEvent::RaidEntryCaptureV1 { .. }
            | crate::event::CommittedEvent::RaidEntryPublishedV1 { .. }
            | crate::event::CommittedEvent::RaidEntryDroppedV1 { .. }
            | crate::event::CommittedEvent::RaidEntryCounteredV1 { .. }
            | crate::event::CommittedEvent::RaidEntryStartedV1 { .. }
            | crate::event::CommittedEvent::GorehornDepartureV1 { .. }
            | crate::event::CommittedEvent::DrakusethDamageSourceV76 { .. }
            | crate::event::CommittedEvent::FullTextTriggerCapturedV1 { .. }
            | crate::event::CommittedEvent::FullTextBatchEntryV1 { .. }
            | crate::event::CommittedEvent::FullTextRestrictedUseV1 { .. }
            | crate::event::CommittedEvent::OrderedGraveyardControlGainedV1 { .. }
            | crate::event::CommittedEvent::GorehornPublishedV1 { .. }
            | crate::event::CommittedEvent::GorehornPreparedV1 { .. }
            | crate::event::CommittedEvent::GorehornDamageOperationV1 { .. }
            | crate::event::CommittedEvent::GorehornOperationV1 { .. }
            | crate::event::CommittedEvent::GorehornCrystalBeginV1 { .. }
            | crate::event::CommittedEvent::GorehornCrystalCompletionV1 { .. }
            | crate::event::CommittedEvent::EquipmentDamagePublishedV4 { .. }
            | crate::event::CommittedEvent::EquipmentDamageDepartureV4 { .. }
            | crate::event::CommittedEvent::EquipmentDamagePreparedV4 { .. }
            | crate::event::CommittedEvent::EquipmentDamageClosedV4 { .. }
            | crate::event::CommittedEvent::EquipmentDamageCounterRemovalV4 { .. }
            | crate::event::CommittedEvent::ZulAshurPublishedV1 { .. }
            | crate::event::CommittedEvent::ZulAshurRemovedV1 { .. }
            | crate::event::CommittedEvent::ZulAshurInstalledV1 { .. }
            | crate::event::CommittedEvent::ZulAshurCleanupEnteredV1 { .. }
            | crate::event::CommittedEvent::ZulAshurCleanupV1 { .. }
            | crate::event::CommittedEvent::ZulAshurExpiredV1 { .. }
            | crate::event::CommittedEvent::ZulAshurRemovalInputV1 { .. }
            | crate::event::CommittedEvent::FaebloomJournalV43 { .. }
            | crate::event::CommittedEvent::FakeJournalV50 { .. }
            | crate::event::CommittedEvent::InspirationResolutionBoundaryV1 { .. }
            | crate::event::CommittedEvent::TwinflameReplacementInputV38 { .. }
            | crate::event::CommittedEvent::TwinflameReplacementOperationV38 { .. }
            | crate::event::CommittedEvent::TwinflameDamagePreparationV38 { .. }
            | crate::event::CommittedEvent::TwinflameCombatPublishedV38 { .. }
            | crate::event::CommittedEvent::TwinflameCombatInputV38 { .. }
            | crate::event::CommittedEvent::TwinflameCombatOperationV38 { .. }
            | crate::event::CommittedEvent::TwinflameDynamicDamageSampleV38 { .. }
            | crate::event::CommittedEvent::TwinflameFieryCaptureV38 { .. }
            | crate::event::CommittedEvent::TwinflameFieryFinishedV38 { .. }
            | crate::event::CommittedEvent::InspirationResolutionInputV1 { .. }
            | crate::event::CommittedEvent::InspirationResolutionOperationV1 { .. }
            | crate::event::CommittedEvent::InspirationEngineDepartureV1 { .. }
            | crate::event::CommittedEvent::MandatoryCastPaymentV1 { .. }
            | crate::event::CommittedEvent::MandatoryCastPaymentInputV1 { .. }
            | crate::event::CommittedEvent::TokenCreationReplacementV48 { .. }
            | crate::event::CommittedEvent::PlusCounterReplacementV48 { .. }
            | crate::event::CommittedEvent::TokenCreationInputV48 { .. }
            | crate::event::CommittedEvent::TokenAttachmentJournalV48 { .. }
            | crate::event::CommittedEvent::BaitTransferInputV48 { .. }
            | crate::event::CommittedEvent::BaitTransferAppliedV48 { .. }
            | crate::event::CommittedEvent::PlusCounterInputV48 { .. } => true,
            _ => false,
        })
    {
        return true;
    }
    // Crystal execution captures whole historical item/context authority.
    // Its private-history resampling semantics have not been qualified.
    if state.engine.event_history.iter().any(|event| {
        matches!(
            event,
            crate::event::CommittedEvent::CrystalPreventionBoundaryV1 { .. }
                | crate::event::CommittedEvent::CrystalShieldOperationV1 { .. }
                | crate::event::CommittedEvent::CrystalExecutionV1 { .. }
                | crate::event::CommittedEvent::CrystalDamageOperationV3 { .. }
                | crate::event::CommittedEvent::CrystalBatchPreparedV3 { .. }
                | crate::event::CommittedEvent::CrystalProgramChoiceV3 { .. }
                | crate::event::CommittedEvent::FixedDamageDepartureV3 { .. }
                | crate::event::CommittedEvent::FixedDamagePaidV3 { .. }
                | crate::event::CommittedEvent::FixedDamageRemovedV3 { .. }
        )
    }) || state
        .stack
        .iter()
        .any(|item| item.v4.crystal_prevention_started_v1.0.is_some())
    {
        return true;
    }
    if state
        .engine
        .event_history
        .scan_for_v1(&[EventKindV1::StromkirkEndStepObserversV1])
        .iter()
        .any(|e| {
            matches!(
                e,
                crate::event::CommittedEvent::StromkirkEndStepObserversV1 { .. }
            )
        })
    {
        return true;
    }
    if let Some(crate::engine::PendingDiscard {
        resume: crate::engine::DiscardResume::FinishEffectContinuation { original_hand, .. },
        ..
    }) = state.engine.pending_discard.as_ref()
    {
        if s.bs(original_hand) {
            return true;
        }
    }
    if state
        .engine
        .pending_effect
        .as_ref()
        .is_some_and(|p| continuation_conflicts(&s, p, plan))
    {
        return true;
    }
    if let Some(standard) = &state.standard_v1 {
        if standard.references_incarnation(|id, generation| s.same(id, generation)) {
            return true;
        }
        if let Some(resolution) = &standard.resolution_play {
            if resolution.permission.as_ref().is_some_and(|p| s.b(&p.card))
                || resolution.authorization.as_ref().is_some_and(|proof| {
                    s.f(&proof.answer)
                        || proof.exiled_card.v4.face_down_v1.is_some_and(|face| {
                            face.hidden_by
                                .is_some_and(|link| s.same(link.object, link.zone_change_count))
                                || face
                                    .hidden_by_source
                                    .as_ref()
                                    .is_some_and(|source| s.a(source))
                        })
                })
                || resolution.kicked_source.is_some_and(|id| s.raw(id))
                || resolution
                    .suspended
                    .as_ref()
                    .is_some_and(|p| continuation_conflicts(&s, p, None))
                || resolution.deferred_triggers.iter().any(|t| {
                    s.op(&t.effect)
                        || t.source_contract.as_ref().is_some_and(|a| s.a(a))
                        || t.granted_by.as_ref().is_some_and(|a| s.a(a))
                })
            {
                return true;
            }
        }
    }
    state.engine.event_log.iter().any(|event| {
        use crate::event::CommittedEvent::*;
        let conflict = match event {
            NishobaDamageSourceV1 { source, .. } | MartyrRevealPaidV1 { source, .. } => {
                s.historical_ability(source)
            }
            // Future native owning histories are not sampler permissions.
            // Refuse them until their complete retained-reference walk exists.
            LathrilCombatDamageV1 { .. }
            | LathrilCombatCollectedV1 { .. }
            | LathrilCombatPublishedV1 { .. }
            | LathrilCombatResolvedV1 { .. }
            | LathrilCombatCounteredV1 { .. }
            | LathrilCombatObservedV1 { .. }
            | CopiedTokenAbilitiesEnteredV1 { .. }
            | CopiedTokenEndStepV1 { .. }
            | CopiedTokenEndStepCollectedV1 { .. }
            | CopiedTokenSacrificePublishedV1 { .. }
            | CopiedTokenSacrificeFinishedV1 { .. }
            | CuratorEnteredV1 { .. }
            | CuratorCollectedV1 { .. }
            | CuratorPublishedV1 { .. }
            | CuratorFinishedV1 { .. }
            | GenesisWaveProgressV1 { .. } | GenesisWaveFinishedV1 { .. }
            | CuratorProgressV1 { .. }
            | KykarExiledV1 { .. }
            | KykarDelayedCollectedV1 { .. }
            | GreatwurmCounterPaymentV1 { .. }
            | GreatwurmCombatCaptureV1 { .. }
            | GreatwurmCombatBoundV1 { .. }
            | GreatwurmCollectedV1 { .. }
            | GreatwurmPublishedV1 { .. }
            | GreatwurmFinishedV1 { .. }
            | GreatwurmCounterInputV1 { .. }
            | SourceCopyDepartureV1 { .. }
            | SphinxLoreV1 { .. }
            | SphinxLoreCastOptionsV1 { .. }
            | SphinxLoreCastSelectedV1 { .. }
            | OmniscienceCastOptionsV1 { .. }
            | OmniscienceCastSelectedV1 { .. }
            | NightmareCopyEnteredV1 { .. }
            | NightmareCopyLayerV1 { .. }
            | HarvesterGraveyardEntryV1 { .. }
            | HarvesterResolvedV1 { .. }
            | HarvesterCastAnnouncedV1 { .. }
            | HarvesterCastReversedV1 { .. }
            | PaidCostCardCastAbortedV1 { .. }
            | ProgenitusInputV1 { .. }
            | ProgenitusShuffledV1 { .. }
            | LeylineOpeningV1 { .. }
            | MuldrothaOptionsV1 { .. }
            | MuldrothaSelectedV1 { .. }
            | MuldrothaPlayedV1 { .. }
            | FiendArtisanInputV1 { .. }
            | FiendArtisanPaidV1 { .. }
            | FiendArtisanSearchStartedV1 { .. }
            | FiendArtisanSearchFinishedV1 { .. }
            | FiendArtisanConsumerReceiptV1 { .. }
            | CastLifeXPaidV1 { .. }
            | CopyEntryProvenanceV1 { .. }
            | SpellCopyCostPaidV1 { .. } => true,
            DrakeJournalV1 { .. }
            | DrakeHistoryRefV1 { .. }
            | ConquerorGainReplayBorrowV49 { .. }
            | AjaniJournalV42 { .. }
            | StromkirkEndStepObserversV1 { .. }
            | StromkirkTriggerCaptureV2 { .. }
            | StromkirkCollectedV2 { .. }
            | StromkirkPublishedV2 { .. }
            | StromkirkPlacementRemovedV2 { .. }
            | StromkirkResolutionRemovedV2 { .. }
            | StromkirkCounterRemovedV2 { .. }
            | StromkirkOperationV2 { .. }
            | StromkirkCompletedV2 { .. } => true,
            // Only native-validated Combat/Cast records may be current Kaito inputs.
            KaitoCunningV75 { .. } => scope != ReferenceScopeV68::Kaito,
            // These are history-only owning records. Reject malformed log
            // transport too, rather than implying sampler admission.
            PublishedCastIdentityV1 { .. }
            | TinybonesV72 { .. }
            | LilianaDreadhordeV1 { .. }
            | ChandraFlameshaperV74{..}
            | DrakusethDamageSourceV76{..}
            | FullTextTriggerCapturedV1 { .. }
            | FullTextBatchEntryV1 { .. }
            | FullTextRestrictedUseV1 { .. }
            | OrderedGraveyardControlGainedV1 { .. }
            | VivienReidV1 { .. }
            | OrdinaryCleanupStageV1 { .. }
            | TimeStopJournalV1 { .. }
            | SphinxsTutelageDrawV1 { .. }
            | SphinxsTutelageCollectedV1 { .. }
            | SphinxsTutelagePublishedV1 { .. }
            | SphinxsTutelageMillStartedV1 { .. }
            | SphinxsTutelageMillBatchV1 { .. }
            | KinshipEntryV1 { .. }
            | MeddlingMageEntryV1 { .. }
            | EternalOpeningV1 { .. }
            | EternalOwnedDrawV1 { .. }
            | BannerEntryOperationStartedV1 { .. }
            | BannerEntryColorCapturedV1 { .. }
            | BannerEntryColorChosenV1 { .. }
            | BannerEntryColorCommittedV1 { .. }
            | BannerEntryOperationCompletedV1 { .. }
            | CrystalPreventionBoundaryV1 { .. }
            | CrystalShieldOperationV1 { .. }
            | CrystalExecutionV1 { .. }
            | CrystalDamageOperationV3 { .. }
            | CrystalBatchPreparedV3 { .. }
            | CrystalProgramChoiceV3 { .. }
            | FixedDamageDepartureV3 { .. }
            | FixedDamagePaidV3 { .. }
            | FixedDamageRemovedV3 { .. } => true,
            ExileIfDiesReplacementInstalledV1 { replacement }
            | ExileIfDiesReplacementExpiredV1 { replacement, .. } => {
                s.raw(replacement.source)
                    || match replacement.kind {
                        crate::event::ReplacementEffectKind::ExileIfDiesUntilEndOfTurnV1 {
                            target: crate::state::StackTargetContractV4::Object { object, .. },
                            ..
                        } => s.raw(object),
                        _ => false,
                    }
            }
            ExileIfDiesReplacementCleanupV1 { installations, .. } => {
                installations.iter().any(|r| {
                    s.raw(r.source)
                        || matches!(r.kind,
                    crate::event::ReplacementEffectKind::ExileIfDiesUntilEndOfTurnV1 {
                        target: crate::state::StackTargetContractV4::Object { object, .. }, ..
                    } if s.raw(object))
                })
            }
            Damage { source, target, .. } => {
                s.raw(*source) || matches!(target,crate::state::Target::Object(id) if s.raw(*id))
            }
            SingleGraveyardEntryV1 {
                source_contract, ..
            } => s.a(source_contract),
            LeftBattlefieldCopyV1 { source, .. } => s.raw(source.source),
            SourcePowerActivationCommittedV1 { item, .. } => s.copy(item),
            SourceDamageBeforeLeavingV1 { damage_source } => s.a(&damage_source.source),
            SourcePowerActivationFinishedV1 { .. } => false,
            ZoneChange { object, .. }
            | Tap { object }
            | CreateToken { object, .. }
            | Sacrificed { object, .. }
            | TurnedFaceUp { object, .. }
            | Transformed { object, .. } => s.raw(*object),
            SoulCounterAddedV1 { source, .. } => s.a(source),
            PlusOneCountersAdded { object, .. }
            | PrintedAbilitiesRemovedBeforeZoneChange { object, .. }
            | WasCreatureBeforeLeavingBattlefield { object, .. }
            | PowerBeforeLeavingBattlefield { object, .. }
            | LeftBattlefieldFaceV1 { object, .. }
            | RoomDoorUnlockedV1 { object, .. }
            | ClassLevelGainedV1 { object, .. } => s.raw(*object),
            Draw { object, .. } => object.is_some_and(|id| s.raw(id)),
            SpellCast { spell, .. } => s.raw(*spell),
            Targeted { target, .. } => s.raw(*target),
            CombatDamageToPlayer { source, .. }
            | SagaChapter { source, .. }
            | DeclaredAttacker { source, .. }
            | ControllerAttacked { source, .. } => s.raw(*source),
            OptionalAdditionalCostPaid {
                source,
                paid_cost_refs,
                ..
            } => s.raw(*source) || paid_cost_refs.iter().any(|r| s.raw(r.object)),
            ControlledCreatureDeathCaptureV1 { source, died, .. } => {
                // Historical source definitions and the deceased identity are
                // still authoritative while this event waits for collection.
                s.raw(source.source)
                    || s.raw(died.object)
                    || source.attached_to.is_some_and(|link| s.raw(link.object))
            }
            AuthorityEntryCaptureV1 { capture } => {
                s.raw(capture.source.source)
                    || s.raw(capture.entrant.object)
                    || capture
                        .source
                        .attached_to
                        .is_some_and(|link| s.raw(link.object))
            }
            AuthorityEntryObserversV1 {
                entrant, sources, ..
            } => {
                s.raw(entrant.object)
                    || sources.iter().any(|source| {
                        s.raw(source.source)
                            || source.attached_to.is_some_and(|link| s.raw(link.object))
                    })
            }
            AshrootPowerBeforeDepartureV1 { source, .. } => s.raw(source.object),
            BanishingEntryV1 { .. }
            | BanishingCollectedV1 { .. }
            | BanishingNoTargetsV1 { .. }
            | BanishingPublishedV1 { .. }
            | BanishingRemovedV1 { .. }
            | BanishingFinishedV1 { .. }
            | BanishingLinkInstalledV1 { .. }
            | BanishingLinkExpiredV1 { .. }
            | BanishingRecipientCeasedV1 { .. }
            | BanishingAuraHostsCapturedV1 { .. }
            | BanishingAuraHostChosenV1 { .. }
            | BanishingAuraOperationStartedV1 { .. } => true,
            AshrootDispatchV2 { .. } => !s.pool.is_empty(),
            CerberusCaptureV1 { capture } => s.raw(capture.source.source),
            CerberusObserversV1 { sources, .. } => {
                sources.iter().any(|source| s.raw(source.source))
            }
            CerberusPublishedV1 { item, .. } => s.raw(item.source),
            CerberusOperationV1 { source, .. } => s.raw(source.source),
            ProtectionSourceColorDepartureV1 { snapshot, departure_history_index } => {
                s.color_departure(snapshot)
                    || usize::try_from(*departure_history_index)
                        .ok()
                        .and_then(|at| at.checked_sub(1))
                        .and_then(|at| state.engine.event_history.get(at))
                        .is_none_or(|original| original != event)
            }
            ArahboEntryObservationV1 { entry, sources, .. } => {
                !sources.is_empty() || s.raw(entry.object)
            }
            ArahboTokenCaptureV1 { .. }
            | ArahboTokenCollectedV1 { .. }
            | ArahboTokenPublishedV1 { .. }
            | ArahboTokenRemovedV1 { .. }
            | ArahboTokenCompletedV1 { .. }
            | ArahboCounterInputV1 { .. } => true,
            GarrukEntryObservationV1 { entry, sources, .. } => {
                !sources.is_empty() || s.raw(entry.object)
            }
            GarrukDrawCaptureV1 { .. }
            | GarrukDrawCollectedV1 { .. }
            | GarrukDrawPublishedV1 { .. }
            | GarrukDrawRemovedV1 { .. }
            | GarrukDrawCompletedV1 { .. } => true,
            AuthorityEntryPublishedV1 { item, .. } => {
                s.raw(item.source)
                    || item.v4.ability_source_contract.is_some_and(|source| {
                        source.attached_to.is_some_and(|link| s.raw(link.object))
                    })
            }
            AuthorityEntryOperationV1 { source, .. } => {
                s.raw(source.source) || source.attached_to.is_some_and(|link| s.raw(link.object))
            }
            InitiativeTrigger { binding } => s.raw(binding.source.source),
            // The suspended draw's hand card, which its pending frame binds.
            MiracleDrawSuspendedV1 { drawn, .. } => s.raw(drawn.object),
            MiracleDrawResumedV1 { .. } => false,
            // The waiting discard's bound hand, which its pending discard binds.
            ResolutionDiscardWaitsV1 { hand, .. } => hand.iter().any(|link| s.raw(link.object)),
            ResolutionDrawChoiceOfferedV1 { .. } | ResolutionDrawChoiceAnsweredV1 { .. } => false,
            MonarchTrigger { binding } => s.raw(binding.source.source),
            KrenkoPaidV1 { .. }
            | KrenkoPaymentInputV1 { .. }
            | FishingPoleJournalV39 { .. }
            | HighSocietyHunterAttackCaptureV1 { .. }
            | HighSocietyHunterAttackCollectedV1 { .. }
            | HighSocietyHunterJournalV45 { .. }
            | KrenkoRemovalInputV1 { .. }
            | KrenkoRemovedV1 { .. }
            | KrenkoSampleV1 { .. }
            | KrenkoCompletedV1 { .. }
            | LibrarianActivationCommittedV1 { .. }
            | LibrarianActivationCounterRemovalV1 { .. }
            | LibrarianActivationOperationV1 { .. }
            | LibrarianActivationFinishedV1 { .. } => true,
            ExtraTurnOwnerPublishedV1 { .. }
            | ExtraTurnOwnerRemovedV1 { .. }
            | ExtraTurnVirtualCeasedV1 { .. }
            | ExtraTurnScheduledV1 { .. }
            | ExtraTurnStartedV1 { .. }
            | ExtraTurnBeganV1 { .. } => true,
            ControlledCreatureDeathCaptureCollectedV1 { .. }
            | AuthorityEntryCollectedV1 { .. }
            | AuthorityEntryCompletedV1 { .. }
            | CerberusCollectedV1 { .. }
            | CerberusCompletedV1 { .. }
            | PrivateKeepOneLibraryCapturedV1 { .. }
            | PrivateKeepOneLibraryConsumedV1 { .. }
            | ExilePlaySelectionCapturedV1 { .. }
            | ExilePlaySelectionConsumedV1 { .. }
            | StrongboxPermissionGrantedV1 { .. }
            | StrongboxPermissionTurnStartedV1 { .. }
            | StrongboxPermissionCleanupV1 { .. }
            | StrongboxPermissionExpiredV1 { .. }
            | StrongboxRaidSkippedV1 { .. }
            | PrivateKeepOneRaidSkippedV1 { .. }
            | RaidEntrySourceV1 { .. }
            | RaidEntryCaptureV1 { .. }
            | RaidEntryPublishedV1 { .. }
            | RaidEntryDroppedV1 { .. }
            | RaidEntryCounteredV1 { .. }
            | RaidEntryStartedV1 { .. }
            | GorehornDepartureV1 { .. }
            | GorehornPublishedV1 { .. }
            | GorehornPreparedV1 { .. }
            | GorehornDamageOperationV1 { .. }
            | GorehornOperationV1 { .. }
            | crate::event::CommittedEvent::GorehornCrystalBeginV1 { .. }
            | crate::event::CommittedEvent::GorehornCrystalCompletionV1 { .. }
            | crate::event::CommittedEvent::EquipmentDamagePublishedV4 { .. }
            | crate::event::CommittedEvent::EquipmentDamageDepartureV4 { .. }
            | crate::event::CommittedEvent::EquipmentDamagePreparedV4 { .. }
            | crate::event::CommittedEvent::EquipmentDamageClosedV4 { .. }
            | crate::event::CommittedEvent::EquipmentDamageCounterRemovalV4 { .. }
            | crate::event::CommittedEvent::ZulAshurPublishedV1 { .. }
            | crate::event::CommittedEvent::ZulAshurRemovedV1 { .. }
            | crate::event::CommittedEvent::ZulAshurInstalledV1 { .. }
            | crate::event::CommittedEvent::ZulAshurCleanupEnteredV1 { .. }
            | crate::event::CommittedEvent::ZulAshurCleanupV1 { .. }
            | crate::event::CommittedEvent::ZulAshurExpiredV1 { .. }
            | crate::event::CommittedEvent::ZulAshurRemovalInputV1 { .. }
            | SquadRallierResolutionBoundaryV1 { .. }
            | SowerRestrictionInstalledV1 { .. }
            | SowerRestrictionExpiredV1 { .. }
            | SowerRestrictionResolutionV1 { .. }
            | AuthorityEntryPublicFactsV1 { .. }
            | WildwoodCounterCaptureV1 { .. }
            | WildwoodTriggerPublishedV1 { .. }
            | WildwoodTriggerResolvingV1 { .. }
            | WildwoodTriggerOperationV1 { .. }
            | WildwoodTriggerClosedV1 { .. }
            | WildwoodTriggerCounteredV1 { .. }
            | TemporaryControlResolutionV1 { .. }
            | TemporaryControlInstalledV1 { .. }
            | TemporaryControlCleanupV1 { .. }
            | TemporaryControlExpiredV1 { .. }
            | FrenziedGoblinPublishedV1 { .. }
            | FrenziedGoblinResolutionBoundaryV1 { .. }
            | FrenziedGoblinPaymentV1 { .. }
            | FrenziedGoblinCompletedV1 { .. }
            | FrenziedGoblinRemovalV1 { .. }
            | FrenziedGoblinInstalledV1 { .. }
            | FrenziedGoblinExpiredV1 { .. }
            | FrenziedGoblinCleanupV1 { .. }
            | VampireGourmandResolutionBoundaryV1 { .. }
            | VampireGourmandCostOperationV2 { .. }
            | VampireGourmandCleanupV2 { .. }
            | VampireGourmandExpiredV2 { .. }
            | VampireGourmandAttackCaptureV2 { .. }
            | VampireGourmandCollectedV2 { .. }
            | VampireGourmandPublishedV2 { .. }
            | VampireGourmandCounterRemovedV2 { .. }
            | VampireGourmandCounterClosedV2 { .. }
            | DifferentControllerTargetDepartureV1 { .. }
            | LifeLossWideV59 { .. } | LifeGainWideV59 { .. }
            | LifeLoss { .. }
            | LifeGain { .. }
            | LifeGainTurnBeganV1 { .. }
            | LifeLossTurnBeganV1 { .. }
            | ManaAdded { .. }
            | UpkeepBegan { .. }
            | CrimeCommitted { .. }
            | BeginningOfCombat { .. }
            | BeginningEndStep { .. }
            | BeginningPrecombatMainV1 { .. }
            // This receipt is history-only. Active snapshot references are
            // already visited through the owning pending continuation above.
            | InspirationResolutionBoundaryV1 { .. }
            // Stack identities and a history index only.
            | PrepareCopyCeasedV1 { .. }
            | StormCopiesCreatedV1 { .. }
            | StormTriggerPlacedV1 { .. }
            | StormCopyTargetsFinalizedV1 { .. } => false,
            SpellResolutionOptionalCostOfferedV1 { .. }
            | SpellCopyCreatedV1 { .. }
            | SpellCopyCeasedV1 { .. } => s.spell_record(event),
            ThousandYearStormV1 { journal } => match journal {
                crate::effect::thousand_year_storm_v1::JournalV1::Cast { spell, observers, .. } => s.storm_snapshot(spell) || observers.iter().any(|source| s.a(source)),
                crate::effect::thousand_year_storm_v1::JournalV1::Collected { .. }
                | crate::effect::thousand_year_storm_v1::JournalV1::CastForm { .. } | crate::effect::thousand_year_storm_v1::JournalV1::TargetFaces { .. } => false,
                crate::effect::thousand_year_storm_v1::JournalV1::Published { item, .. } | crate::effect::thousand_year_storm_v1::JournalV1::Copy { item, .. } => s.storm_snapshot(item),
            },
            AleshaPowerLkiV1 { .. } => scope == ReferenceScopeV68::Legacy,
            NivMizzetVisionaryDamageV1 { .. }
            | NivMizzetVisionaryTriggerStackedV1 { .. }
            | NivMizzetVisionaryDamageSourceDepartureV1 { .. }
            | NivMizzetVisionaryDrawEndedV1 { .. }
            | LathrilReceiptV1 { .. }
            | BlasphemousEdictReceiptV1 { .. }
            | CuratorReceiptV1 { .. }
            | GreatwurmCommitReceiptV1 { .. }
            | HarvesterCommitReceiptV1 { .. }
            | EtaliPrimalStormReceiptV1 { .. }
            | LinkedExileDepartureV1 { .. }
            | CopyProducerAbilityPublishedV1 { .. }
            | TwinflameReplacementInputV38 {..} | TwinflameReplacementOperationV38 {..} | TwinflameDamagePreparationV38 {..} | TwinflameCombatPublishedV38 {..} | TwinflameCombatInputV38 {..} | TwinflameCombatOperationV38 {..} | TwinflameDynamicDamageSampleV38 {..} | TwinflameFieryCaptureV38 {..} | TwinflameFieryFinishedV38 {..}
            | InspirationResolutionInputV1 { .. } | InspirationResolutionOperationV1 { .. }
                | InspirationEngineDepartureV1 { .. } | FaebloomJournalV43 { .. }
                | FakeJournalV50 { .. }
                | MandatoryCastPaymentV1 { .. } | MandatoryCastPaymentInputV1 { .. }
                | FiendishPandaLifeGainCaptureV1 { .. }
                | FiendishPandaDeathCaptureV1 { .. }
                | FiendishPandaCaptureCollectedV1 { .. }
                | FiendishPandaJournalV1 { .. }
                | TokenCreationReplacementV48 { .. } | PlusCounterReplacementV48 { .. } | TokenCreationInputV48 { .. } | TokenAttachmentJournalV48 { .. } | BaitTransferInputV48 { .. } | BaitTransferAppliedV48 { .. }
                | PlusCounterInputV48 { .. } | ConquerorLossBatchV49 { .. } | ConquerorCapturedV49 { .. } | ConquerorCollectedV49 { .. } | ConquerorJournalV49 { .. } | ConquerorObserverInputV49 { .. } | ConquerorObserverInputV59 { .. } | ConquerorLossBatchV59 { .. } | ConquerorCapturedV59 { .. } | ConquerorCollectedV59 { .. } | ConquerorJournalV59 { .. } | FiendishPandaWideGainCaptureV59 { .. }
                | SoulCounterInputV1 { .. } | RavenousPaymentV1 { .. } | RavenousRemovedV1 { .. } | RavenousCompletedV1 { .. } => true,
        };
        #[cfg(test)]
        if conflict {
            eprintln!("hidden-slot sampling refused mutable dispatch kind {:?}", event.kind_v1());
        }
        conflict
    })
}

#[cfg(test)]
mod tests {
    #[cfg(all(
        feature = "limited-fdn-fixtures",
        not(feature = "standard-magezero-fixtures")
    ))]
    #[test]
    fn paid_time_stop_private_journal_refuses_hidden_slot_sampling_both_seats() {
        use crate::{
            engine::{self, Action, Decision},
            ids::PlayerId,
            policy_observation_v6::tests::put,
            state::{GameState, Step, Zone},
        };
        for actor in [PlayerId::P0, PlayerId::P1] {
            let island = crate::card_def::card_id_by_name("Island").unwrap();
            let mut state = GameState::new_from_libraries_with_starting_player_v1(
                &[island; 40],
                &[island; 40],
                crate::rl::card_name,
                110_486,
                actor,
            );
            state.step = Step::Main1;
            let pool = state.players[actor.opponent().index()].library.clone();
            assert!(!conflicts(&state, &pool, None));
            let lands = (0..6)
                .map(|_| put(&mut state, actor, "Island", Zone::Battlefield))
                .collect::<Vec<_>>();
            let spell = put(&mut state, actor, "Time Stop", Zone::Hand);
            assert!(
                matches!(engine::advance_until_decision(&mut state),Decision::CastSpellOrPass{castable_spells,..} if castable_spells.contains(&spell))
            );
            engine::issue_and_step_for_test(&mut state, Action::CastSpell(spell)).unwrap();
            assert!(
                matches!(engine::advance_until_decision(&mut state),Decision::CastSpellOrPass{player,..} if player==actor)
            );
            assert!(state.engine.pending_cast.is_none());
            assert!(lands.iter().all(|id| state.objects.get(*id).tapped));
            assert_eq!(state.players[actor.index()].mana_pool, [0; 6]);
            assert!(state.stack.iter().any(|row| row.source == spell));
            for _ in 0..16 {
                let d = engine::advance_until_decision(&mut state);
                assert!(!matches!(d, Decision::Halted { .. }), "{d:?}");
                if state.objects.get(spell).zone == Zone::Exile
                    && state.engine.time_stop_v1.is_empty()
                {
                    break;
                }
                assert!(matches!(d, Decision::CastSpellOrPass { .. }));
                engine::issue_and_step_for_test(&mut state, Action::Pass).unwrap();
            }
            assert_eq!(state.objects.get(spell).zone, Zone::Exile);
            assert!(state
                .engine
                .event_history
                .has_any(&[crate::event_history_v1::EventKindV1::TimeStopJournalV1]));
            assert!(conflicts(&state, &pool, None));
            let restored: GameState =
                serde_json::from_slice(&serde_json::to_vec(&state).unwrap()).unwrap();
            assert_eq!(state, restored);
            assert!(conflicts(&restored, &pool, None));
        }
    }

    #[cfg(all(
        feature = "limited-fdn-fixtures",
        not(feature = "standard-magezero-fixtures")
    ))]
    #[test]
    fn paid_ordinary_cleanup_keeps_lawful_current_slot_sampling_restore_and_forgery_guards_both_seats(
    ) {
        use crate::engine::{self, Action, Decision};
        for actor in [PlayerId::P0, PlayerId::P1] {
            let mut state = crate::extra_turn_v1::tests::ready(actor);
            let land = put(&mut state, actor, "Forest", Zone::Battlefield);
            let target = put(&mut state, actor, "Axgard Cavalry", Zone::Battlefield);
            for _ in 0..9 {
                put(&mut state, actor, "Forest", Zone::Hand);
            }
            put(&mut state, actor.opponent(), "Island", Zone::Hand);
            let spell = put(&mut state, actor, "Giant Growth", Zone::Hand);
            assert!(
                matches!(engine::advance_until_decision(&mut state), Decision::CastSpellOrPass { castable_spells, .. } if castable_spells.contains(&spell))
            );
            engine::issue_and_step_for_test(&mut state, Action::CastSpell(spell)).unwrap();
            assert!(
                matches!(engine::advance_until_decision(&mut state), Decision::ChooseTargets { legal_targets, .. } if legal_targets.contains(&Target::Object(target)))
            );
            engine::issue_and_step_for_test(
                &mut state,
                Action::ChooseTarget(Target::Object(target)),
            )
            .unwrap();
            assert!(
                matches!(engine::advance_until_decision(&mut state), Decision::CastSpellOrPass { player, .. } if player == actor)
            );
            assert!(state.objects.get(land).tapped);
            assert_eq!(state.players[actor.index()].mana_pool, [0; 6]);
            assert!(state.engine.pending_cast.is_none());
            assert!(state
                .stack
                .iter()
                .any(|row| row.source == spell && row.controller == actor));
            let mut issued = None;
            for _ in 0..200 {
                let decision = engine::advance_until_decision(&mut state);
                assert!(!matches!(decision, Decision::Halted { .. }), "{decision:?}");
                if let Decision::Discard {
                    player,
                    count,
                    choices,
                } = decision
                {
                    assert_eq!(player, actor);
                    assert_eq!(count, 2);
                    assert_eq!(choices.len(), 9);
                    issued = Some(choices);
                    break;
                }
                crate::graveyard_return_public_v61::tests::quiet(&mut state, decision);
            }
            let choices = issued.expect("actual ordinary cleanup discard");
            assert_eq!(
                engine::checked_effective_pt(&state, target).unwrap(),
                (5, 5)
            );
            assert!(!state.engine.ordinary_cleanup_v1.is_empty());
            assert!(state.engine.time_stop_v1.is_empty());
            assert!(!state
                .engine
                .event_history
                .has_any(&[EventKindV1::TimeStopJournalV1]));
            let original_hand = state.players[actor.index()].hand.clone();
            let restored: GameState =
                serde_json::from_slice(&serde_json::to_vec(&state).unwrap()).unwrap();
            assert_eq!(state, restored);
            let pool = state.players[actor.opponent().index()].library.clone();
            assert!(!conflicts(&state, &pool, None));
            assert!(conflicts(&state, &original_hand, None));
            let mut sampled = restored.clone();
            super::super::sampler::redeterminize(&mut sampled, actor, 110_514).unwrap();
            assert_eq!(
                sampled.engine.ordinary_cleanup_v1,
                state.engine.ordinary_cleanup_v1
            );
            assert_eq!(sampled.players[actor.index()].hand, original_hand);
            engine::ordinary_cleanup_v1::validate(&sampled).unwrap();
            assert_eq!(
                crate::rl::observe_v1(&state, actor, 0).unwrap(),
                crate::rl::observe_v1(&sampled, actor, 0).unwrap()
            );
            // All active fields affect state identity. Each isolated edit is
            // rejected before native discard writes, including after warming
            // the existing read-only validation frame on the genuine world.
            crate::drake_hatcher_v1::custody::with_observation_replay_keys(&state, |original| {
                crate::drake_hatcher_v1::custody::validate(original).unwrap();
                for edit in 0..6 {
                    let mut value = serde_json::to_value(original).unwrap();
                    match edit {
                        0 => value["engine"]["ordinary_cleanup_v1"] = serde_json::Value::Null,
                        1 => value["engine"]["ordinary_cleanup_v1"]["phase"] = "Priority".into(),
                        2 => {
                            value["engine"]["ordinary_cleanup_v1"]["turn"] =
                                original.turn_key_v1().checked_add(1).unwrap().into()
                        }
                        3 => value["engine"]["ordinary_cleanup_v1"]["hand"][0][1] = u32::MAX.into(),
                        4 => value["engine"]["pending_discard"]["count"] = 1.into(),
                        _ => {
                            let index = value["engine"]["ordinary_cleanup_v1"]["stage_index"]
                                .as_u64()
                                .unwrap() as usize;
                            value["engine"]["event_history"][index]["OrdinaryCleanupStageV1"]
                                ["stage"]["phase"] = "Priority".into();
                        }
                    }
                    let mut forged: GameState = serde_json::from_value(value).unwrap();
                    assert_ne!(forged.state_hash(), original.state_hash());
                    let before = forged.clone();
                    assert!(engine::issue_and_step_for_test(
                        &mut forged,
                        Action::Discard(choices[..2].to_vec())
                    )
                    .is_err());
                    assert_eq!(forged, before);
                }
            });
            // The actual discard has completed but the actual Growth has not
            // expired. A forged terminal suffix cannot suppress that next
            // mandatory native operation by erasing the transient owner.
            let mut expiration = state.clone();
            engine::issue_and_step_for_test(
                &mut expiration,
                Action::Discard(choices[..2].to_vec()),
            )
            .unwrap();
            assert_eq!(
                engine::checked_effective_pt(&expiration, target).unwrap(),
                (5, 5)
            );
            let expiration_value = serde_json::to_value(&expiration).unwrap();
            assert_eq!(
                expiration_value["engine"]["ordinary_cleanup_v1"]["phase"],
                "Expiration"
            );
            for terminal in ["Finished", "GameOver"] {
                let mut value = expiration_value.clone();
                let index = value["engine"]["ordinary_cleanup_v1"]["stage_index"]
                    .as_u64()
                    .unwrap() as usize;
                let mut suffix = value["engine"]["event_history"][index].clone();
                suffix["OrdinaryCleanupStageV1"]["stage"]["phase"] = terminal.into();
                value["engine"]["event_history"]
                    .as_array_mut()
                    .unwrap()
                    .push(suffix);
                value["engine"]["ordinary_cleanup_v1"] = serde_json::Value::Null;
                let forged: GameState = serde_json::from_value(value).unwrap();
                let restored_forged: GameState =
                    serde_json::from_slice(&serde_json::to_vec(&forged).unwrap()).unwrap();
                assert_eq!(forged, restored_forged);
                for mut branch in [forged, restored_forged] {
                    assert_eq!(
                        engine::checked_effective_pt(&branch, target).unwrap(),
                        (5, 5)
                    );
                    assert!(engine::ordinary_cleanup_v1::validate(&branch).is_err());
                    assert!(conflicts(&branch, &pool, None));
                    let before = branch.clone();
                    assert!(engine::issue_and_step_for_test(&mut branch, Action::Pass).is_err());
                    assert_eq!(branch, before);
                    assert!(
                        super::super::sampler::redeterminize(&mut branch, actor, 110_516).is_err()
                    );
                    assert_eq!(branch, before);
                }
            }
            let mut replay = restored;
            for branch in [&mut state, &mut replay, &mut sampled] {
                engine::issue_and_step_for_test(branch, Action::Discard(choices[..2].to_vec()))
                    .unwrap();
                for _ in 0..48 {
                    let decision = engine::advance_until_decision(branch);
                    assert!(!matches!(decision, Decision::Halted { .. }), "{decision:?}");
                    if branch.active_player != actor {
                        break;
                    }
                    crate::graveyard_return_public_v61::tests::quiet(branch, decision);
                }
                assert_eq!(branch.active_player, actor.opponent());
                assert!(branch.engine.ordinary_cleanup_v1.is_empty());
                assert!(branch.engine.time_stop_v1.is_empty());
                assert_eq!(
                    engine::checked_effective_pt(branch, target).unwrap(),
                    (2, 2)
                );
                assert_eq!(branch.players[actor.index()].hand.len(), 7);
                let pool = branch.players[actor.index()].library.clone();
                assert!(!conflicts(branch, &pool, None));
                let mut again = branch.clone();
                super::super::sampler::redeterminize(&mut again, actor.opponent(), 110_515)
                    .unwrap();
                engine::ordinary_cleanup_v1::validate(&again).unwrap();
            }
            assert_eq!(state, replay);
        }
    }

    use super::*;
    use crate::ids::PlayerId;
    use crate::policy_observation_v6::tests::{put, ready_state};
    use crate::state::Zone;

    #[test]
    fn bound_counter_doubling_keeps_the_referenced_incarnation_out_of_resampling() {
        let mut state = ready_state();
        let object = put(&mut state, PlayerId::P1, "Forest", Zone::Library);
        let other = put(&mut state, PlayerId::P1, "Island", Zone::Library);
        let binding = EffectObjectBinding {
            object,
            expected_zone: Zone::Library,
            expected_zone_change_count: state.objects.get(object).zone_change_count,
        };
        let op = EffectOp::DoublePlusOneCountersOnBoundObject { object: binding };
        assert!(op_conflicts(&state, &[object], &op));
        assert!(!op_conflicts(&state, &[other], &op));
        state.objects.get_mut(object).zone_change_count += 1;
        assert!(!op_conflicts(&state, &[object], &op));
    }

    #[test]
    fn returning_aura_retains_both_incarnations_and_all_attachment_candidates() {
        let mut state = ready_state();
        let aura_id = put(&mut state, PlayerId::P1, "Forest", Zone::Library);
        let host_id = put(&mut state, PlayerId::P1, "Island", Zone::Library);
        let other = put(&mut state, PlayerId::P1, "Swamp", Zone::Library);
        let bind = |object| EffectObjectBinding {
            object,
            expected_zone: Zone::Library,
            expected_zone_change_count: state.objects.get(object).zone_change_count,
        };
        let aura = bind(aura_id);
        let host = bind(host_id);
        let op = EffectOp::PutBoundAuraOntoBattlefieldAttached { aura, host };
        let purpose = EffectTargetSelectionPurpose::AttachReturningAura {
            aura,
            original_candidates: vec![host],
            canonical_path: vec![],
        };
        for object in [aura_id, host_id] {
            let scan = Scan {
                state: &state,
                pool: &[object],
                scope: ReferenceScopeV68::Legacy,
            };
            assert!(scan.op(&op));
            assert!(scan.purpose(&purpose));
        }
        let scan = Scan {
            state: &state,
            pool: &[other],
            scope: ReferenceScopeV68::Legacy,
        };
        assert!(!scan.op(&op));
        assert!(!scan.purpose(&purpose));
    }

    #[test]
    fn counter_placement_history_keeps_its_physical_object_out_of_resampling() {
        let mut state = ready_state();
        let object = put(&mut state, PlayerId::P1, "Forest", Zone::Library);
        let other = put(&mut state, PlayerId::P1, "Island", Zone::Library);
        state
            .engine
            .event_log
            .push(crate::event::CommittedEvent::PlusOneCountersAdded {
                object,
                zone_change_count: state.objects.get(object).zone_change_count,
                player: PlayerId::P1,
                count: 1,
                replacement_input_v48: Default::default(),
            });
        assert!(conflicts(&state, &[object], None));
        assert!(!conflicts(&state, &[other], None));
    }
    #[test]
    fn surveil_selection_and_completion_retain_library_and_remaining_frame_bindings() {
        let mut state = ready_state();
        let object = put(&mut state, PlayerId::P1, "Forest", Zone::Library);
        let other = put(&mut state, PlayerId::P1, "Island", Zone::Library);
        let unrelated = put(&mut state, PlayerId::P1, "Mountain", Zone::Library);
        let binding = |id| EffectObjectBinding {
            object: id,
            expected_zone: Zone::Library,
            expected_zone_change_count: state.objects.get(id).zone_change_count,
        };
        let original_library = vec![binding(object)];
        let expected_remaining_frames = vec![EffectFrame::Program {
            op: EffectOp::DoublePlusOneCountersOnBoundObject {
                object: binding(other),
            },
            path: vec![],
        }];
        let frame = EffectFrame::SurveilLibraryOne {
            player: PlayerId::P1,
            original_library: original_library.clone(),
            put_in_graveyard: false,
            path: vec![],
            expected_remaining_frames: expected_remaining_frames.clone(),
        };
        let purpose = EffectTargetSelectionPurpose::SurveilLibraryOne {
            player: PlayerId::P1,
            original_library,
            canonical_path: vec![],
            expected_remaining_frames,
        };
        for id in [object, other] {
            let pool = [id];
            let scan = Scan {
                state: &state,
                pool: &pool,
                scope: ReferenceScopeV68::Legacy,
            };
            assert!(scan.f(&frame));
            assert!(scan.purpose(&purpose));
        }
        let pool = [unrelated];
        let scan = Scan {
            state: &state,
            pool: &pool,
            scope: ReferenceScopeV68::Legacy,
        };
        assert!(!scan.f(&frame));
        assert!(!scan.purpose(&purpose));
        state.objects.get_mut(object).zone_change_count += 1;
        let pool = [object];
        let scan = Scan {
            state: &state,
            pool: &pool,
            scope: ReferenceScopeV68::Legacy,
        };
        assert!(!scan.f(&frame));
        assert!(!scan.purpose(&purpose));
    }
    #[test]
    fn removed_ability_history_keeps_its_physical_object_out_of_resampling() {
        let mut state = ready_state();
        let object = put(&mut state, PlayerId::P1, "Forest", Zone::Library);
        let other = put(&mut state, PlayerId::P1, "Island", Zone::Library);
        state.engine.event_log.push(
            crate::event::CommittedEvent::PrintedAbilitiesRemovedBeforeZoneChange {
                object,
                zone_change_count: state.objects.get(object).zone_change_count,
            },
        );
        assert!(conflicts(&state, &[object], None));
        assert!(!conflicts(&state, &[other], None));
    }

    #[test]
    fn captured_death_source_and_deceased_ids_cannot_be_resampled_while_event_waits() {
        // This tests the reference scanner, not card admission or trigger capture.
        let mut state = ready_state();
        let source = put(&mut state, PlayerId::P1, "Forest", Zone::Library);
        let deceased = put(&mut state, PlayerId::P1, "Island", Zone::Library);
        let host = put(&mut state, PlayerId::P1, "Mountain", Zone::Library);
        let unrelated = put(&mut state, PlayerId::P1, "Swamp", Zone::Library);
        let mut contract = AbilitySourceContractV4::capture(&state, source);
        contract.attached_to = Some(crate::state::ObjectLinkV4 {
            object: host,
            zone_change_count: state.objects.get(host).zone_change_count,
        });
        state.engine.event_log.push(
            crate::event::CommittedEvent::ControlledCreatureDeathCaptureV1 {
                source: contract,
                ability_index: 0,
                died: crate::state::ObjectLinkV4 {
                    object: deceased,
                    zone_change_count: state.objects.get(deceased).zone_change_count,
                },
                controller_before: PlayerId::P1,
            },
        );
        for id in [source, deceased, host] {
            assert!(conflicts(&state, &[id], None));
            state.objects.get_mut(id).zone_change_count += 1;
            assert!(conflicts(&state, &[id], None));
        }
        assert!(!conflicts(&state, &[unrelated], None));
    }
}
