//! V40 family parts. No predecessor observation or model identity is exported by this union.
// Failure-only fixture diagnostics. Fixed source labels never include errors,
// worlds, decisions, journals or operands. Every original error is unchanged.
pub(crate) fn diagnose_observation_error<E: std::fmt::Debug>(stage: &'static str, error: E) -> E {
    #[cfg(test)]
    eprintln!("complete observation validation failed at {stage}: {error:?}");
    #[cfg(not(test))]
    let _ = stage;
    error
}

use crate::ids::PlayerId;
use crate::policy_surface_v5::PolicySurfaceV5;
use crate::rl::RlContractError;
use crate::state::GameState;
use serde::{Deserialize, Serialize};
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SowerFactsV40 {
    pub restrictions: Vec<crate::sower_public_v1::RestrictionV1>,
    pub roots: Vec<crate::sower_public_v1::RootV1>,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FrenziedFactsV40 {
    pub restrictions: Vec<crate::frenzied_public_v1::RestrictionV1>,
    pub resolutions: Vec<crate::frenzied_public_v1::ResolutionV1>,
    pub roots: Vec<crate::frenzied_public_v1::RootV1>,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WildwoodFactsV40 {
    pub counter_occurrences: Vec<crate::wildwood_public_v1::CounterOccurrenceV1>,
    pub roots: Vec<crate::wildwood_public_v1::RootV1>,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AuthorityFactsV40 {
    pub entry_occurrences: Vec<crate::authority_public_v1::EntryOccurrenceV1>,
    pub active_sources: Vec<crate::authority_public_v1::ActiveSourceV1>,
    pub roots: Vec<crate::authority_public_v1::RootV1>,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EmploymentFactsV40 {
    pub installations: Vec<crate::employment_public_v1::InstallationV1>,
    pub roots: Vec<crate::employment_public_v1::RootV1>,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CerberusFactsV40 {
    pub creature_died_this_turn: bool,
    pub untap_restrictions: Vec<crate::cerberus_public_v1::UntapRestrictionV1>,
    pub triggers: Vec<crate::cerberus_public_v1::TriggerV1>,
    pub roots: Vec<crate::cerberus_public_v1::RootV1>,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LibrarianFactsV40 {
    pub activations: Vec<crate::librarian_public_v1::ActivationV1>,
    pub roots: Vec<crate::librarian_public_v1::RootV1>,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExtraTurnFactsV40 {
    pub creature_died_this_turn: bool,
    pub turn_schedule: Option<crate::extra_turn_public_v1::TurnScheduleV1>,
    pub roots: Vec<crate::extra_turn_public_v1::RootV1>,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct JuggernautFactsV40 {
    pub combat_rules: Vec<crate::juggernaut_public_v1::CombatRuleV1>,
    pub roots: Vec<crate::juggernaut_public_v1::RootV1>,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AshrootFactsV40 {
    pub power_contexts: Vec<crate::ashroot_public_v1::PowerContextV1>,
    pub roots: Vec<crate::ashroot_public_v1::RootV1>,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BanishingFactsV40 {
    pub triggers: Vec<crate::banishing_public_v1::TriggerV1>,
    pub links: Vec<crate::banishing_public_v1::LinkV1>,
    pub attachment_choice: Option<crate::banishing_public_v1::AttachmentChoiceV1>,
    pub confirmed_attachments: Vec<crate::banishing_public_v1::ConfirmedAttachmentV1>,
    pub roots: Vec<crate::banishing_public_v1::RootV1>,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StromkirkFactsV40 {
    pub lost_life_this_turn: Option<[bool; 2]>,
    pub loss_contexts: Vec<crate::stromkirk_public_v1::LossContextV1>,
    pub roots: Vec<crate::stromkirk_public_v1::RootV1>,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GourmandFactsV40 {
    pub restrictions: Vec<crate::gourmand_public_v1::RestrictionV1>,
    pub resolutions: Vec<crate::gourmand_public_v1::ResolutionV1>,
    pub sacrifice_menu: Option<crate::gourmand_public_v1::SacrificeMenuV1>,
    pub roots: Vec<crate::gourmand_public_v1::RootV1>,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GarrukFactsV40 {
    pub entry_occurrences: Vec<crate::garruk_public_v1::EntryOccurrenceV1>,
    pub active_sources: Vec<crate::garruk_public_v1::ActiveSourceV1>,
    pub roots: Vec<crate::garruk_public_v1::RootV1>,
    pub linked_exile: crate::garruk_public_v1::LinkedExileFactsV1,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CrystalFactsV40 {
    pub static_sources: Vec<crate::crystal_public_v1::StaticSourceV1>,
    pub equipment_damage_sources: Vec<crate::equipment_damage_source_v4::PublicSourceV4>,
    pub prevention_menu: Option<crate::crystal_public_v1::MenuV1>,
    pub optional_discard_menu: Option<crate::crystal_public_v1::DiscardMenuV2>,
    pub optional_fight_menu: Option<crate::crystal_public_v1::ProgramMenuV3>,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ArahboFactsV40 {
    pub entry_occurrences: Vec<crate::arahbo_public_v1::EntryOccurrenceV1>,
    pub active_sources: Vec<crate::arahbo_public_v1::ActiveSourceV1>,
    pub roots: Vec<crate::arahbo_public_v1::RootV1>,
    pub linked_exile: crate::arahbo_public_v1::LinkedExileFactsV1,
    pub garruk_occurrences: Vec<crate::garruk_public_v1::EntryOccurrenceV1>,
    pub garruk_active_sources: Vec<crate::garruk_public_v1::ActiveSourceV1>,
    pub garruk_roots: Vec<crate::garruk_public_v1::RootV1>,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StrongboxFactsV40 {
    pub entries: Vec<crate::strongbox_public_v1::EntryV1>,
    pub selection_menu: Option<crate::strongbox_public_v1::SelectionMenuV1>,
    pub roots: Vec<crate::strongbox_public_v1::RootV1>,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FieryFactsV40 {
    pub facts: crate::fiery_public_v1::FactsV1,
    pub cast_menu: Option<crate::fiery_observation_v1::CastMenuV1>,
    pub roots: Vec<crate::fiery_observation_v1::RootV1>,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct KrenkoFactsV40 {
    pub facts: crate::krenko_public_v1::FactsV1,
    pub roots: Vec<crate::krenko_observation_v1::RootV1>,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ZulAshurFactsV40 {
    pub facts: Vec<crate::zul_ashur_public_v1::PermissionV1>,
    pub roots: Vec<crate::zul_ashur_observation_v1::RootV1>,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BannerFactsV40 {
    pub entry_choice: Option<crate::banner_observation_v1::EntryChoiceV36>,
    pub chosen_colors: Vec<crate::banner_observation_v1::ChosenColorV36>,
    pub prior_entry_colors: Vec<crate::banner_observation_v1::PriorEntryColorV36>,
    pub roots: Vec<crate::banner_observation_v1::RootV1>,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InspirationFactsV40 {
    pub meanings: Vec<crate::rules_meaning_inspiration_v1::MeaningV1>,
    pub choice: Option<crate::inspiration_observation_v1::ChoiceV1>,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FishingFactsV40 {
    pub poles: Vec<crate::fishing_pole_public_v39::PoleV39>,
    pub operations: Vec<crate::fishing_pole_public_v39::OperationV39>,
    pub roots: Vec<crate::fishing_pole_observation_v39::RootV1>,
}
// Actual ordered action classifications stay private and participate in binding.
#[derive(Clone, PartialEq)]
pub(crate) struct FishingProjectionV40 {
    pub(crate) parts: crate::fishing_pole_observation_v39::FishingPoleObservationV1,
    pub(crate) actions: Vec<crate::rl_session::fishing_pole_v39::ClassifiedActionV39>,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TwinflameFactsV40 {
    pub static_sources: Vec<crate::twinflame_observation_v1::StaticSourceV1>,
    pub multiplier_sources: Vec<crate::twinflame_observation_v1::StaticSourceV1>,
    pub meanings: Vec<crate::twinflame_tyrant_v1::PrintedMeaningV1>,
    pub prevention_menu: Option<crate::twinflame_observation_v1::MenuV1>,
    pub combat_allocation: Option<crate::twinflame_observation_v1::AllocationMenuV38>,
    pub optional_discard_menu: Option<crate::twinflame_observation_v1::DiscardMenuV2>,
    pub optional_fight_menu: Option<crate::twinflame_observation_v1::ProgramMenuV3>,
    pub equipment_damage_sources: Vec<crate::equipment_damage_source_v4::PublicSourceV4>,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "family", content = "facts")]
pub enum FamilyFactsV40 {
    Early(Box<crate::akroma_early_public_v40::EarlyFactsV40>),
    Sower(Box<SowerFactsV40>),
    Frenzied(Box<FrenziedFactsV40>),
    Wildwood(Box<WildwoodFactsV40>),
    Authority(Box<AuthorityFactsV40>),
    Employment(Box<EmploymentFactsV40>),
    Cerberus(Box<CerberusFactsV40>),
    Librarian(Box<LibrarianFactsV40>),
    ExtraTurn(Box<ExtraTurnFactsV40>),
    Juggernaut(Box<JuggernautFactsV40>),
    Ashroot(Box<AshrootFactsV40>),
    Banishing(Box<BanishingFactsV40>),
    Stromkirk(Box<StromkirkFactsV40>),
    Gourmand(Box<GourmandFactsV40>),
    Garruk(Box<GarrukFactsV40>),
    Crystal(Box<CrystalFactsV40>),
    Arahbo(Box<ArahboFactsV40>),
    Strongbox(Box<StrongboxFactsV40>),
    Fiery(Box<FieryFactsV40>),
    Krenko(Box<KrenkoFactsV40>),
    ZulAshur(Box<ZulAshurFactsV40>),
    Banner(Box<BannerFactsV40>),
    Inspiration(Box<InspirationFactsV40>),
    Fishing(Box<FishingFactsV40>),
    GameOutcome(Box<GameOutcomeFactsV40>),
    Twinflame(Box<TwinflameFactsV40>),
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GameOutcomeFactsV40 {
    pub protection: crate::game_outcome_protection_public_v1::PublicFactsV1,
    pub roots: Vec<crate::rules_meaning_game_outcome_protection_v1::MeaningV1>,
}
#[derive(Clone, PartialEq)]
pub(crate) struct GameOutcomeProjectionV40 {
    pub(crate) facts: GameOutcomeFactsV40,
    projection: crate::rl::PublicObservationProjectionV5,
}
// Backend-only temporaries; never exported as standalone predecessor artifacts.
#[derive(Clone, PartialEq)]
pub(crate) enum FamilyProjectionV40 {
    Early(Box<crate::akroma_early_public_v40::EarlyProjectionV40>),
    Sower(Box<crate::sower_public_v1::SowerObservationV1>),
    Frenzied(Box<crate::frenzied_public_v1::FrenziedObservationV1>),
    Wildwood(Box<crate::wildwood_public_v1::WildwoodObservationV1>),
    Authority(Box<crate::authority_public_v1::AuthorityObservationV1>),
    Employment(Box<crate::employment_public_v1::EmploymentObservationV1>),
    Cerberus(Box<crate::cerberus_public_v1::CerberusObservationV1>),
    Librarian(Box<crate::librarian_public_v1::LibrarianObservationV1>),
    ExtraTurn(Box<crate::extra_turn_public_v1::ExtraTurnObservationV1>),
    Juggernaut(Box<crate::juggernaut_public_v1::JuggernautObservationV1>),
    Ashroot(Box<crate::ashroot_public_v1::AshrootObservationV1>),
    Banishing(Box<crate::banishing_public_v1::BanishingObservationV1>),
    Stromkirk(Box<crate::stromkirk_public_v1::StromkirkObservationV1>),
    Gourmand(Box<crate::gourmand_public_v1::GourmandObservationV1>),
    Garruk(Box<crate::garruk_public_v1::GarrukObservationV1>),
    Crystal(Box<crate::crystal_public_v1::CrystalObservationV1>),
    Arahbo(Box<crate::arahbo_public_v1::ArahboObservationV1>),
    Strongbox(Box<crate::strongbox_public_v1::StrongboxObservationV1>),
    Fiery(Box<crate::fiery_observation_v1::FieryObservationV1>),
    Krenko(Box<crate::krenko_observation_v1::KrenkoObservationV1>),
    ZulAshur(Box<crate::zul_ashur_observation_v1::ZulAshurObservationV1>),
    Banner(Box<crate::banner_observation_v1::BannerObservationV1>),
    Inspiration(Box<crate::inspiration_observation_v1::InspirationObservationV1>),
    Fishing(Box<FishingProjectionV40>),
    GameOutcome(Box<GameOutcomeProjectionV40>),
    Twinflame(Box<crate::twinflame_observation_v1::TwinflameObservationV1>),
}
impl FamilyProjectionV40 {
    /// Compare fresh FullPool bindings after the sampler checks reveal name minima.
    /// The predecessor observations duplicate physical revealed-hand rows and
    /// commit to them in their digest. Neither belongs to the sampled binding.
    #[cfg(feature = "limited-fdn-fixtures")]
    pub(crate) fn sampled_families_match(mut before: Vec<Self>, mut after: Vec<Self>) -> bool {
        for projection in before.iter_mut().chain(&mut after) {
            projection.clear_sampled_hand_rows();
        }
        before == after
    }

    /// Only an authenticated revealed-discard root may compare its opponent's
    /// rebound hand answers by printing. Both current native menus have
    /// already been validated by their owners.
    #[cfg(feature = "limited-fdn-fixtures")]
    pub(crate) fn sampled_revealed_discard_families_match(
        mut before: Vec<Self>,
        mut after: Vec<Self>,
        before_candidates: &[crate::kaito_candidates_v75::CandidateMeaningV75],
        after_candidates: &[crate::kaito_candidates_v75::CandidateMeaningV75],
        actor: crate::rl::PlayerSeatV1,
    ) -> bool {
        Self::normalize_sampled_discard(&mut before, before_candidates, actor).is_some()
            && Self::normalize_sampled_discard(&mut after, after_candidates, actor).is_some()
            && Self::sampled_families_match(before, after)
    }

    #[cfg(feature = "limited-fdn-fixtures")]
    fn normalize_sampled_discard(
        parts: &mut [Self],
        candidates: &[crate::kaito_candidates_v75::CandidateMeaningV75],
        actor: crate::rl::PlayerSeatV1,
    ) -> Option<()> {
        use crate::rl::{ActionSemanticV1, PlayerSeatV1, TargetRefV1};
        use crate::state::Zone;

        let owner = match actor {
            PlayerSeatV1::P0 => PlayerSeatV1::P1,
            PlayerSeatV1::P1 => PlayerSeatV1::P0,
        };
        let (source, legal) = revealed_discard_roster(parts.first()?.projection(), actor)?;
        if legal.is_empty() || legal.len() != candidates.len() {
            return None;
        }
        let source = source.clone();
        let legal = legal.to_vec();
        let mut seen = std::collections::HashSet::with_capacity(legal.len());
        let mut rows = Vec::with_capacity(legal.len());
        for (index, (candidate, expected)) in candidates.iter().zip(&legal).enumerate() {
            let ActionSemanticV1::ChooseEffectTarget {
                actor: chooser,
                source: spell,
                target: target @ TargetRefV1::Object { object },
                selected_count: 0,
                min_targets: 1,
                max_targets: 1,
            } = &candidate.action
            else {
                return None;
            };
            let def = crate::card_def::CARD_DEFS.get(usize::from(object.card_db_id))?;
            if usize::try_from(candidate.ordinal).ok() != Some(index)
                || *chooser != actor
                || *spell != source
                || target != expected
                || object.owner != owner
                || object.zone != Zone::Hand
                || def.is_land
                || def.is_token
                || !seen.insert(object.arena_id)
            {
                return None;
            }
            // Only disposable comparator copies lose physical coordinates.
            // Keep the printing, owner, controller, zone and multiplicity.
            let mut object = object.clone();
            object.arena_id = 0;
            object.zone_change_count = 0;
            rows.push((object.card_db_id, index, TargetRefV1::Object { object }));
        }
        rows.sort_by_key(|(printing, _, _)| *printing);
        let names: Vec<_> = rows.iter().map(|(_, _, target)| target.clone()).collect();
        for part in parts {
            let (family_source, family_legal) = revealed_discard_roster(part.projection(), actor)?;
            if *family_source != source || family_legal != legal.as_slice() {
                return None;
            }
            let Some(crate::rl::PendingEffectChoiceSemanticV4::Targets { legal_targets, .. }) =
                part.projection_mut()
                    .surface
                    .engine_context
                    .pending_effect
                    .as_mut()?
                    .choice
                    .as_mut()
            else {
                return None;
            };
            *legal_targets = names.clone();
            if let Self::Fishing(fishing) = part {
                if fishing.actions.len() != candidates.len()
                    || fishing
                        .actions
                        .iter()
                        .zip(candidates)
                        .any(|(row, candidate)| row.semantic != candidate.action)
                {
                    return None;
                }
                let mut ordered = Vec::with_capacity(rows.len());
                for (_, index, named_target) in &rows {
                    let mut row = fishing.actions[*index].clone();
                    let ActionSemanticV1::ChooseEffectTarget { target, .. } = &mut row.semantic
                    else {
                        return None;
                    };
                    *target = named_target.clone();
                    ordered.push(row);
                }
                fishing.actions = ordered;
            }
        }
        Some(())
    }

    #[cfg(feature = "limited-fdn-fixtures")]
    fn clear_sampled_hand_rows(&mut self) {
        macro_rules! clear_hand_rows {
            ($observation:expr) => {{
                ($observation).known_hand_cards = Default::default();
                ($observation).projection_sha256.clear();
            }};
        }
        match self {
            Self::Early(_) | Self::GameOutcome(_) => {}
            Self::Sower(o) => clear_hand_rows!(o),
            Self::Frenzied(o) => clear_hand_rows!(o),
            Self::Wildwood(o) => clear_hand_rows!(o),
            Self::Authority(o) => clear_hand_rows!(o),
            Self::Employment(o) => clear_hand_rows!(o),
            Self::Cerberus(o) => clear_hand_rows!(o),
            Self::Librarian(o) => clear_hand_rows!(o),
            Self::ExtraTurn(o) => clear_hand_rows!(o),
            Self::Juggernaut(o) => clear_hand_rows!(o),
            Self::Ashroot(o) => clear_hand_rows!(o),
            Self::Banishing(o) => clear_hand_rows!(o),
            Self::Stromkirk(o) => clear_hand_rows!(o),
            Self::Gourmand(o) => clear_hand_rows!(o),
            Self::Garruk(o) => clear_hand_rows!(o),
            Self::Crystal(o) => clear_hand_rows!(o),
            Self::Arahbo(o) => clear_hand_rows!(o),
            Self::Strongbox(o) => clear_hand_rows!(o),
            Self::Fiery(o) => clear_hand_rows!(o),
            Self::Krenko(o) => clear_hand_rows!(o),
            Self::ZulAshur(o) => clear_hand_rows!(o),
            Self::Banner(o) => clear_hand_rows!(o),
            Self::Inspiration(o) => clear_hand_rows!(o),
            Self::Twinflame(o) => clear_hand_rows!(o),
            Self::Fishing(o) => clear_hand_rows!(o.parts),
        }
    }

    pub(crate) fn facts(&self) -> FamilyFactsV40 {
        match self {
            Self::GameOutcome(o) => FamilyFactsV40::GameOutcome(Box::new(o.facts.clone())),
            Self::Fishing(o) => FamilyFactsV40::Fishing(Box::new(FishingFactsV40 {
                poles: o.parts.facts.poles.clone(),
                operations: o.parts.facts.operations.clone(),
                roots: o.parts.roots.clone(),
            })),
            Self::Early(o) => FamilyFactsV40::Early(Box::new(o.facts.clone())),
            Self::Sower(o) => FamilyFactsV40::Sower(Box::new(SowerFactsV40 {
                restrictions: o.restrictions.clone(),
                roots: o.roots.clone(),
            })),
            Self::Frenzied(o) => FamilyFactsV40::Frenzied(Box::new(FrenziedFactsV40 {
                restrictions: o.restrictions.clone(),
                resolutions: o.resolutions.clone(),
                roots: o.roots.clone(),
            })),
            Self::Wildwood(o) => FamilyFactsV40::Wildwood(Box::new(WildwoodFactsV40 {
                counter_occurrences: o.counter_occurrences.clone(),
                roots: o.roots.clone(),
            })),
            Self::Authority(o) => FamilyFactsV40::Authority(Box::new(AuthorityFactsV40 {
                entry_occurrences: o.entry_occurrences.clone(),
                active_sources: o.active_sources.clone(),
                roots: o.roots.clone(),
            })),
            Self::Employment(o) => FamilyFactsV40::Employment(Box::new(EmploymentFactsV40 {
                installations: o.installations.clone(),
                roots: o.roots.clone(),
            })),
            Self::Cerberus(o) => FamilyFactsV40::Cerberus(Box::new(CerberusFactsV40 {
                creature_died_this_turn: o.creature_died_this_turn,
                untap_restrictions: o.untap_restrictions.clone(),
                triggers: o.triggers.clone(),
                roots: o.roots.clone(),
            })),
            Self::Librarian(o) => FamilyFactsV40::Librarian(Box::new(LibrarianFactsV40 {
                activations: o.activations.clone(),
                roots: o.roots.clone(),
            })),
            Self::ExtraTurn(o) => FamilyFactsV40::ExtraTurn(Box::new(ExtraTurnFactsV40 {
                creature_died_this_turn: o.creature_died_this_turn,
                turn_schedule: o.turn_schedule.clone(),
                roots: o.roots.clone(),
            })),
            Self::Juggernaut(o) => FamilyFactsV40::Juggernaut(Box::new(JuggernautFactsV40 {
                combat_rules: o.combat_rules.clone(),
                roots: o.roots.clone(),
            })),
            Self::Ashroot(o) => FamilyFactsV40::Ashroot(Box::new(AshrootFactsV40 {
                power_contexts: o.power_contexts.clone(),
                roots: o.roots.clone(),
            })),
            Self::Banishing(o) => FamilyFactsV40::Banishing(Box::new(BanishingFactsV40 {
                triggers: o.triggers.clone(),
                links: o.links.clone(),
                attachment_choice: o.attachment_choice.clone(),
                confirmed_attachments: o.confirmed_attachments.clone(),
                roots: o.roots.clone(),
            })),
            Self::Stromkirk(o) => FamilyFactsV40::Stromkirk(Box::new(StromkirkFactsV40 {
                lost_life_this_turn: o.lost_life_this_turn,
                loss_contexts: o.loss_contexts.clone(),
                roots: o.roots.clone(),
            })),
            Self::Gourmand(o) => FamilyFactsV40::Gourmand(Box::new(GourmandFactsV40 {
                restrictions: o.restrictions.clone(),
                resolutions: o.resolutions.clone(),
                sacrifice_menu: o.sacrifice_menu.clone(),
                roots: o.roots.clone(),
            })),
            Self::Garruk(o) => FamilyFactsV40::Garruk(Box::new(GarrukFactsV40 {
                entry_occurrences: o.entry_occurrences.clone(),
                active_sources: o.active_sources.clone(),
                roots: o.roots.clone(),
                linked_exile: o.linked_exile.clone(),
            })),
            Self::Crystal(o) => FamilyFactsV40::Crystal(Box::new(CrystalFactsV40 {
                static_sources: o.static_sources.clone(),
                equipment_damage_sources: o.equipment_damage_sources.clone(),
                prevention_menu: o.prevention_menu.clone(),
                optional_discard_menu: o.optional_discard_menu.clone(),
                optional_fight_menu: o.optional_fight_menu.clone(),
            })),
            Self::Arahbo(o) => FamilyFactsV40::Arahbo(Box::new(ArahboFactsV40 {
                entry_occurrences: o.entry_occurrences.clone(),
                active_sources: o.active_sources.clone(),
                roots: o.roots.clone(),
                linked_exile: o.linked_exile.clone(),
                garruk_occurrences: o.garruk_occurrences.clone(),
                garruk_active_sources: o.garruk_active_sources.clone(),
                garruk_roots: o.garruk_roots.clone(),
            })),
            Self::Strongbox(o) => FamilyFactsV40::Strongbox(Box::new(StrongboxFactsV40 {
                entries: o.entries.clone(),
                selection_menu: o.selection_menu.clone(),
                roots: o.roots.clone(),
            })),
            Self::Fiery(o) => FamilyFactsV40::Fiery(Box::new(FieryFactsV40 {
                facts: o.facts.clone(),
                cast_menu: o.cast_menu.clone(),
                roots: o.roots.clone(),
            })),
            Self::Krenko(o) => FamilyFactsV40::Krenko(Box::new(KrenkoFactsV40 {
                facts: o.facts.clone(),
                roots: o.roots.clone(),
            })),
            Self::ZulAshur(o) => FamilyFactsV40::ZulAshur(Box::new(ZulAshurFactsV40 {
                facts: o.facts.clone(),
                roots: o.roots.clone(),
            })),
            Self::Banner(o) => FamilyFactsV40::Banner(Box::new(BannerFactsV40 {
                entry_choice: o.entry_choice.clone(),
                chosen_colors: o.chosen_colors.clone(),
                prior_entry_colors: o.prior_entry_colors.clone(),
                roots: o.roots.clone(),
            })),
            Self::Inspiration(o) => FamilyFactsV40::Inspiration(Box::new(InspirationFactsV40 {
                meanings: o.meanings.clone(),
                choice: o.choice.clone(),
            })),
            Self::Twinflame(o) => FamilyFactsV40::Twinflame(Box::new(TwinflameFactsV40 {
                static_sources: o.static_sources.clone(),
                multiplier_sources: o.multiplier_sources.clone(),
                meanings: o.meanings.clone(),
                prevention_menu: o.prevention_menu.clone(),
                combat_allocation: o.combat_allocation.clone(),
                optional_discard_menu: o.optional_discard_menu.clone(),
                optional_fight_menu: o.optional_fight_menu.clone(),
                equipment_damage_sources: o.equipment_damage_sources.clone(),
            })),
        }
    }
    pub(crate) fn projection(&self) -> &crate::rl::PublicObservationProjectionV5 {
        match self {
            Self::GameOutcome(o) => &o.projection,
            Self::Fishing(o) => &o.parts.projection,
            Self::Early(o) => &o.projection,
            Self::Sower(o) => &o.projection,
            Self::Frenzied(o) => &o.projection,
            Self::Wildwood(o) => &o.projection,
            Self::Authority(o) => &o.projection,
            Self::Employment(o) => &o.projection,
            Self::Cerberus(o) => &o.projection,
            Self::Librarian(o) => &o.projection,
            Self::ExtraTurn(o) => &o.projection,
            Self::Juggernaut(o) => &o.projection,
            Self::Ashroot(o) => &o.projection,
            Self::Banishing(o) => &o.projection,
            Self::Stromkirk(o) => &o.projection,
            Self::Gourmand(o) => &o.projection,
            Self::Garruk(o) => &o.projection,
            Self::Crystal(o) => &o.projection,
            Self::Arahbo(o) => &o.projection,
            Self::Strongbox(o) => &o.projection,
            Self::Fiery(o) => &o.projection,
            Self::Krenko(o) => &o.projection,
            Self::ZulAshur(o) => &o.projection,
            Self::Banner(o) => &o.projection,
            Self::Inspiration(o) => &o.projection,
            Self::Twinflame(o) => &o.projection,
        }
    }
}
impl FamilyProjectionV40 {
    pub(crate) fn set_projection(&mut self, projection: &crate::rl::PublicObservationProjectionV5) {
        *self.projection_mut() = projection.clone();
    }

    fn projection_mut(&mut self) -> &mut crate::rl::PublicObservationProjectionV5 {
        match self {
            Self::GameOutcome(o) => &mut o.projection,
            Self::Fishing(o) => &mut o.parts.projection,
            Self::Early(o) => &mut o.projection,
            Self::Sower(o) => &mut o.projection,
            Self::Frenzied(o) => &mut o.projection,
            Self::Wildwood(o) => &mut o.projection,
            Self::Authority(o) => &mut o.projection,
            Self::Employment(o) => &mut o.projection,
            Self::Cerberus(o) => &mut o.projection,
            Self::Librarian(o) => &mut o.projection,
            Self::ExtraTurn(o) => &mut o.projection,
            Self::Juggernaut(o) => &mut o.projection,
            Self::Ashroot(o) => &mut o.projection,
            Self::Banishing(o) => &mut o.projection,
            Self::Stromkirk(o) => &mut o.projection,
            Self::Gourmand(o) => &mut o.projection,
            Self::Garruk(o) => &mut o.projection,
            Self::Crystal(o) => &mut o.projection,
            Self::Arahbo(o) => &mut o.projection,
            Self::Strongbox(o) => &mut o.projection,
            Self::Fiery(o) => &mut o.projection,
            Self::Krenko(o) => &mut o.projection,
            Self::ZulAshur(o) => &mut o.projection,
            Self::Banner(o) => &mut o.projection,
            Self::Inspiration(o) => &mut o.projection,
            Self::Twinflame(o) => &mut o.projection,
        }
    }
}

#[cfg(feature = "limited-fdn-fixtures")]
fn revealed_discard_roster(
    projection: &crate::rl::PublicObservationProjectionV5,
    actor: crate::rl::PlayerSeatV1,
) -> Option<(&crate::rl::CardStableRefV1, &[crate::rl::TargetRefV1])> {
    use crate::rl::{PendingEffectChoiceSemanticV4, TargetSelectionPurposeV4};

    let effect = projection.surface.engine_context.pending_effect.as_ref()?;
    let source = effect.source.as_ref()?;
    let PendingEffectChoiceSemanticV4::Targets {
        player,
        structural_path,
        selected_targets,
        legal_targets,
        min_targets: 1,
        max_targets: 1,
        can_finish: false,
        ordered: false,
        purpose: TargetSelectionPurposeV4::CardSelection,
    } = effect.choice.as_ref()?
    else {
        return None;
    };
    (*player == actor
        && effect.controller == actor
        && source.controller == actor
        && source.zone == crate::state::Zone::Stack
        && structural_path.is_empty()
        && selected_targets.is_empty())
    .then_some((source, legal_targets))
}

pub(crate) fn build(
    state: &GameState,
    surface: &PolicySurfaceV5,
    actor: PlayerId,
    step: u64,
    physical: u64,
    substep: (u32, u32),
) -> Result<Vec<FamilyProjectionV40>, RlContractError> {
    let base = crate::rl::akroma_family_observation_storage_v40(
        state, surface, actor, step, physical, substep,
    )?;
    let game_outcome_projection = base.projection.clone();
    let mut parts = vec![
        FamilyProjectionV40::Early(Box::new(crate::akroma_early_public_v40::build(
            state,
            base.projection,
            actor,
        )?)),
        FamilyProjectionV40::Sower(Box::new(crate::sower_public_v1::parts_for_akroma_v40(
            state, surface, actor, step, physical, substep,
        )?)),
        FamilyProjectionV40::Frenzied(Box::new(crate::frenzied_public_v1::parts_for_akroma_v40(
            state, surface, actor, step, physical, substep,
        )?)),
        FamilyProjectionV40::Wildwood(Box::new(crate::wildwood_public_v1::parts_for_akroma_v40(
            state, surface, actor, step, physical, substep,
        )?)),
        FamilyProjectionV40::Authority(Box::new(crate::authority_public_v1::parts_for_akroma_v40(
            state, surface, actor, step, physical, substep,
        )?)),
        FamilyProjectionV40::Employment(Box::new(
            crate::employment_public_v1::parts_for_akroma_v40(
                state, surface, actor, step, physical, substep,
            )?,
        )),
        FamilyProjectionV40::Cerberus(Box::new(crate::cerberus_public_v1::parts_for_akroma_v40(
            state, surface, actor, step, physical, substep,
        )?)),
        FamilyProjectionV40::Librarian(Box::new(crate::librarian_public_v1::parts_for_akroma_v40(
            state, surface, actor, step, physical, substep,
        )?)),
        FamilyProjectionV40::ExtraTurn(Box::new(
            crate::extra_turn_public_v1::parts_for_akroma_v40(
                state, surface, actor, step, physical, substep,
            )?,
        )),
        FamilyProjectionV40::Juggernaut(Box::new(
            crate::juggernaut_public_v1::parts_for_akroma_v40(
                state, surface, actor, step, physical, substep,
            )?,
        )),
        FamilyProjectionV40::Ashroot(Box::new(crate::ashroot_public_v1::parts_for_akroma_v40(
            state, surface, actor, step, physical, substep,
        )?)),
        FamilyProjectionV40::Banishing(Box::new(crate::banishing_public_v1::parts_for_akroma_v40(
            state, surface, actor, step, physical, substep,
        )?)),
        FamilyProjectionV40::Stromkirk(Box::new(crate::stromkirk_public_v1::parts_for_akroma_v40(
            state, surface, actor, step, physical, substep,
        )?)),
        FamilyProjectionV40::Gourmand(Box::new(crate::gourmand_public_v1::parts_for_akroma_v40(
            state, surface, actor, step, physical, substep,
        )?)),
        FamilyProjectionV40::Garruk(Box::new(crate::garruk_public_v1::parts_for_akroma_v40(
            state, surface, actor, step, physical, substep,
        )?)),
        FamilyProjectionV40::Crystal(Box::new(crate::crystal_public_v1::parts_for_akroma_v40(
            state, surface, actor, step, physical, substep,
        )?)),
        FamilyProjectionV40::Arahbo(Box::new(crate::arahbo_public_v1::parts_for_akroma_v40(
            state, surface, actor, step, physical, substep,
        )?)),
        FamilyProjectionV40::Strongbox(Box::new(crate::strongbox_public_v1::parts_for_akroma_v40(
            state, surface, actor, step, physical, substep,
        )?)),
        FamilyProjectionV40::Fiery(Box::new(crate::fiery_observation_v1::parts_for_akroma_v40(
            state, surface, actor, step, physical, substep,
        )?)),
        FamilyProjectionV40::Krenko(Box::new(
            crate::krenko_observation_v1::parts_for_akroma_v40(
                state, surface, actor, step, physical, substep,
            )?,
        )),
        FamilyProjectionV40::ZulAshur(Box::new(
            crate::zul_ashur_observation_v1::parts_for_akroma_v40(
                state, surface, actor, step, physical, substep,
            )?,
        )),
        FamilyProjectionV40::Banner(Box::new(
            crate::banner_observation_v1::parts_for_akroma_v40(
                state, surface, actor, step, physical, substep,
            )?,
        )),
        FamilyProjectionV40::Inspiration(Box::new(
            crate::inspiration_observation_v1::parts_for_akroma_v40(
                state, surface, actor, step, physical, substep,
            )?,
        )),
        FamilyProjectionV40::Fishing(Box::new(FishingProjectionV40 {
            parts: crate::fishing_pole_observation_v39::parts_for_akroma_v40(
                state, surface, actor, step, physical, substep,
            )?,
            actions: Vec::new(),
        })),
    ];
    if let Ok(selector) = crate::rules_meaning_game_outcome_protection_v1::live_selector() {
        let protection = crate::game_outcome_protection_public_v1::capture(state, &selector)
            .map_err(|_| RlContractError("invalid current game-outcome facts".into()))?;
        let roots = crate::card_def::CARD_DEFS
            .iter()
            .enumerate()
            .filter(|(_, def)| def.is_executable() && def.game_outcome_protection_v1.is_some())
            .map(|(index, _)| {
                let card_id = u16::try_from(index)
                    .map_err(|_| RlContractError("game-outcome definition index".into()))?;
                crate::rules_meaning_game_outcome_protection_v1::meaning(&selector, card_id)
                    .map_err(|_| RlContractError("unsupported game-outcome printed root".into()))
            })
            .collect::<Result<Vec<_>, _>>()?;
        parts.push(FamilyProjectionV40::GameOutcome(Box::new(
            GameOutcomeProjectionV40 {
                facts: GameOutcomeFactsV40 { protection, roots },
                projection: game_outcome_projection,
            },
        )));
    }
    parts.push(FamilyProjectionV40::Twinflame(Box::new(
        crate::twinflame_observation_v1::parts_for_akroma_v40(
            state, surface, actor, step, physical, substep,
        )?,
    )));
    Ok(parts)
}
pub(crate) fn build_for_ajani_v42(
    state: &GameState,
    surface: &PolicySurfaceV5,
    actor: PlayerId,
    step: u64,
    physical: u64,
    substep: (u32, u32),
) -> Result<Vec<FamilyProjectionV40>, RlContractError> {
    let base = crate::rl::common_family_observation_storage_scoped(
        (crate::rl::CommonProjectionScopeV42::FullAjaniV42, state),
        surface,
        actor,
        step,
        physical,
        substep,
    )?;
    let game_outcome_projection = base.projection.clone();
    let mut parts = vec![
        FamilyProjectionV40::Early(Box::new(crate::akroma_early_public_v40::build(
            state,
            base.projection,
            actor,
        )?)),
        FamilyProjectionV40::Sower(Box::new(crate::sower_public_v1::parts_for_ajani_v42(
            state, surface, actor, step, physical, substep,
        )?)),
        FamilyProjectionV40::Frenzied(Box::new(crate::frenzied_public_v1::parts_for_ajani_v42(
            state, surface, actor, step, physical, substep,
        )?)),
        FamilyProjectionV40::Wildwood(Box::new(crate::wildwood_public_v1::parts_for_ajani_v42(
            state, surface, actor, step, physical, substep,
        )?)),
        FamilyProjectionV40::Authority(Box::new(crate::authority_public_v1::parts_for_ajani_v42(
            state, surface, actor, step, physical, substep,
        )?)),
        FamilyProjectionV40::Employment(Box::new(
            crate::employment_public_v1::parts_for_ajani_v42(
                state, surface, actor, step, physical, substep,
            )?,
        )),
        FamilyProjectionV40::Cerberus(Box::new(crate::cerberus_public_v1::parts_for_ajani_v42(
            state, surface, actor, step, physical, substep,
        )?)),
        FamilyProjectionV40::Librarian(Box::new(crate::librarian_public_v1::parts_for_ajani_v42(
            state, surface, actor, step, physical, substep,
        )?)),
        FamilyProjectionV40::ExtraTurn(Box::new(crate::extra_turn_public_v1::parts_for_ajani_v42(
            state, surface, actor, step, physical, substep,
        )?)),
        FamilyProjectionV40::Juggernaut(Box::new(
            crate::juggernaut_public_v1::parts_for_ajani_v42(
                state, surface, actor, step, physical, substep,
            )?,
        )),
        FamilyProjectionV40::Ashroot(Box::new(crate::ashroot_public_v1::parts_for_ajani_v42(
            state, surface, actor, step, physical, substep,
        )?)),
        FamilyProjectionV40::Banishing(Box::new(crate::banishing_public_v1::parts_for_ajani_v42(
            state, surface, actor, step, physical, substep,
        )?)),
        FamilyProjectionV40::Stromkirk(Box::new(crate::stromkirk_public_v1::parts_for_ajani_v42(
            state, surface, actor, step, physical, substep,
        )?)),
        FamilyProjectionV40::Gourmand(Box::new(crate::gourmand_public_v1::parts_for_ajani_v42(
            state, surface, actor, step, physical, substep,
        )?)),
        FamilyProjectionV40::Garruk(Box::new(crate::garruk_public_v1::parts_for_ajani_v42(
            state, surface, actor, step, physical, substep,
        )?)),
        FamilyProjectionV40::Crystal(Box::new(crate::crystal_public_v1::parts_for_ajani_v42(
            state, surface, actor, step, physical, substep,
        )?)),
        FamilyProjectionV40::Arahbo(Box::new(crate::arahbo_public_v1::parts_for_ajani_v42(
            state, surface, actor, step, physical, substep,
        )?)),
        FamilyProjectionV40::Strongbox(Box::new(crate::strongbox_public_v1::parts_for_ajani_v42(
            state, surface, actor, step, physical, substep,
        )?)),
        FamilyProjectionV40::Fiery(Box::new(crate::fiery_observation_v1::parts_for_ajani_v42(
            state, surface, actor, step, physical, substep,
        )?)),
        FamilyProjectionV40::Krenko(Box::new(crate::krenko_observation_v1::parts_for_ajani_v42(
            state, surface, actor, step, physical, substep,
        )?)),
        FamilyProjectionV40::ZulAshur(Box::new(
            crate::zul_ashur_observation_v1::parts_for_ajani_v42(
                state, surface, actor, step, physical, substep,
            )?,
        )),
        FamilyProjectionV40::Banner(Box::new(crate::banner_observation_v1::parts_for_ajani_v42(
            state, surface, actor, step, physical, substep,
        )?)),
        FamilyProjectionV40::Inspiration(Box::new(
            crate::inspiration_observation_v1::parts_for_ajani_v42(
                state, surface, actor, step, physical, substep,
            )?,
        )),
        FamilyProjectionV40::Fishing(Box::new(FishingProjectionV40 {
            parts: crate::fishing_pole_observation_v39::parts_for_ajani_v42(
                state, surface, actor, step, physical, substep,
            )?,
            actions: Vec::new(),
        })),
    ];
    if let Ok(selector) = crate::rules_meaning_game_outcome_protection_v1::live_selector() {
        let protection = crate::game_outcome_protection_public_v1::capture(state, &selector)
            .map_err(|_| RlContractError("invalid current game-outcome facts".into()))?;
        let roots = crate::card_def::CARD_DEFS
            .iter()
            .enumerate()
            .filter(|(_, def)| def.is_executable() && def.game_outcome_protection_v1.is_some())
            .map(|(index, _)| {
                let card_id = u16::try_from(index)
                    .map_err(|_| RlContractError("game-outcome definition index".into()))?;
                crate::rules_meaning_game_outcome_protection_v1::meaning(&selector, card_id)
                    .map_err(|_| RlContractError("unsupported game-outcome printed root".into()))
            })
            .collect::<Result<Vec<_>, _>>()?;
        parts.push(FamilyProjectionV40::GameOutcome(Box::new(
            GameOutcomeProjectionV40 {
                facts: GameOutcomeFactsV40 { protection, roots },
                projection: game_outcome_projection,
            },
        )));
    }
    parts.push(FamilyProjectionV40::Twinflame(Box::new(
        crate::twinflame_observation_v1::parts_for_ajani_v42(
            state, surface, actor, step, physical, substep,
        )?,
    )));
    Ok(parts)
}
pub(crate) fn build_for_faebloom_v43(
    state: &GameState,
    surface: &PolicySurfaceV5,
    actor: PlayerId,
    step: u64,
    physical: u64,
    substep: (u32, u32),
) -> Result<Vec<FamilyProjectionV40>, RlContractError> {
    let base = crate::rl::common_family_observation_storage_scoped(
        (crate::rl::CommonProjectionScopeV42::FullFaebloomV43, state),
        surface,
        actor,
        step,
        physical,
        substep,
    )?;
    let game_outcome_projection = base.projection.clone();
    let mut parts = vec![
        FamilyProjectionV40::Early(Box::new(crate::akroma_early_public_v40::build(
            state,
            base.projection,
            actor,
        )?)),
        FamilyProjectionV40::Sower(Box::new(crate::sower_public_v1::parts_for_faebloom_v43(
            state, surface, actor, step, physical, substep,
        )?)),
        FamilyProjectionV40::Frenzied(Box::new(crate::frenzied_public_v1::parts_for_faebloom_v43(
            state, surface, actor, step, physical, substep,
        )?)),
        FamilyProjectionV40::Wildwood(Box::new(crate::wildwood_public_v1::parts_for_faebloom_v43(
            state, surface, actor, step, physical, substep,
        )?)),
        FamilyProjectionV40::Authority(Box::new(
            crate::authority_public_v1::parts_for_faebloom_v43(
                state, surface, actor, step, physical, substep,
            )?,
        )),
        FamilyProjectionV40::Employment(Box::new(
            crate::employment_public_v1::parts_for_faebloom_v43(
                state, surface, actor, step, physical, substep,
            )?,
        )),
        FamilyProjectionV40::Cerberus(Box::new(crate::cerberus_public_v1::parts_for_faebloom_v43(
            state, surface, actor, step, physical, substep,
        )?)),
        FamilyProjectionV40::Librarian(Box::new(
            crate::librarian_public_v1::parts_for_faebloom_v43(
                state, surface, actor, step, physical, substep,
            )?,
        )),
        FamilyProjectionV40::ExtraTurn(Box::new(
            crate::extra_turn_public_v1::parts_for_faebloom_v43(
                state, surface, actor, step, physical, substep,
            )?,
        )),
        FamilyProjectionV40::Juggernaut(Box::new(
            crate::juggernaut_public_v1::parts_for_faebloom_v43(
                state, surface, actor, step, physical, substep,
            )?,
        )),
        FamilyProjectionV40::Ashroot(Box::new(crate::ashroot_public_v1::parts_for_faebloom_v43(
            state, surface, actor, step, physical, substep,
        )?)),
        FamilyProjectionV40::Banishing(Box::new(
            crate::banishing_public_v1::parts_for_faebloom_v43(
                state, surface, actor, step, physical, substep,
            )?,
        )),
        FamilyProjectionV40::Stromkirk(Box::new(
            crate::stromkirk_public_v1::parts_for_faebloom_v43(
                state, surface, actor, step, physical, substep,
            )?,
        )),
        FamilyProjectionV40::Gourmand(Box::new(crate::gourmand_public_v1::parts_for_faebloom_v43(
            state, surface, actor, step, physical, substep,
        )?)),
        FamilyProjectionV40::Garruk(Box::new(crate::garruk_public_v1::parts_for_faebloom_v43(
            state, surface, actor, step, physical, substep,
        )?)),
        FamilyProjectionV40::Crystal(Box::new(crate::crystal_public_v1::parts_for_faebloom_v43(
            state, surface, actor, step, physical, substep,
        )?)),
        FamilyProjectionV40::Arahbo(Box::new(crate::arahbo_public_v1::parts_for_faebloom_v43(
            state, surface, actor, step, physical, substep,
        )?)),
        FamilyProjectionV40::Strongbox(Box::new(
            crate::strongbox_public_v1::parts_for_faebloom_v43(
                state, surface, actor, step, physical, substep,
            )?,
        )),
        FamilyProjectionV40::Fiery(Box::new(
            crate::fiery_observation_v1::parts_for_faebloom_v43(
                state, surface, actor, step, physical, substep,
            )?,
        )),
        FamilyProjectionV40::Krenko(Box::new(
            crate::krenko_observation_v1::parts_for_faebloom_v43(
                state, surface, actor, step, physical, substep,
            )?,
        )),
        FamilyProjectionV40::ZulAshur(Box::new(
            crate::zul_ashur_observation_v1::parts_for_faebloom_v43(
                state, surface, actor, step, physical, substep,
            )?,
        )),
        FamilyProjectionV40::Banner(Box::new(
            crate::banner_observation_v1::parts_for_faebloom_v43(
                state, surface, actor, step, physical, substep,
            )?,
        )),
        FamilyProjectionV40::Inspiration(Box::new(
            crate::inspiration_observation_v1::parts_for_faebloom_v43(
                state, surface, actor, step, physical, substep,
            )?,
        )),
        FamilyProjectionV40::Fishing(Box::new(FishingProjectionV40 {
            parts: crate::fishing_pole_observation_v39::parts_for_faebloom_v43(
                state, surface, actor, step, physical, substep,
            )?,
            actions: Vec::new(),
        })),
    ];
    if let Ok(selector) = crate::rules_meaning_game_outcome_protection_v1::live_selector() {
        let protection = crate::game_outcome_protection_public_v1::capture(state, &selector)
            .map_err(|_| RlContractError("invalid current game-outcome facts".into()))?;
        let roots = crate::card_def::CARD_DEFS
            .iter()
            .enumerate()
            .filter(|(_, def)| def.is_executable() && def.game_outcome_protection_v1.is_some())
            .map(|(index, _)| {
                let card_id = u16::try_from(index)
                    .map_err(|_| RlContractError("game-outcome definition index".into()))?;
                crate::rules_meaning_game_outcome_protection_v1::meaning(&selector, card_id)
                    .map_err(|_| RlContractError("unsupported game-outcome printed root".into()))
            })
            .collect::<Result<Vec<_>, _>>()?;
        parts.push(FamilyProjectionV40::GameOutcome(Box::new(
            GameOutcomeProjectionV40 {
                facts: GameOutcomeFactsV40 { protection, roots },
                projection: game_outcome_projection,
            },
        )));
    }
    parts.push(FamilyProjectionV40::Twinflame(Box::new(
        crate::twinflame_observation_v1::parts_for_faebloom_v43(
            state, surface, actor, step, physical, substep,
        )?,
    )));
    Ok(parts)
}

// A construction function, never a validation or execution capability.
pub(crate) type FamilyPartsBuilderV40 = fn(
    &GameState,
    &PolicySurfaceV5,
    PlayerId,
    u64,
    u64,
    (u32, u32),
    crate::rl::CommonProjectionScopeV42,
) -> Result<Vec<FamilyProjectionV40>, RlContractError>;

pub(crate) fn build_for_scope(
    state: &GameState,
    surface: &PolicySurfaceV5,
    actor: PlayerId,
    step: u64,
    physical: u64,
    substep: (u32, u32),
    scope: crate::rl::CommonProjectionScopeV42,
) -> Result<Vec<FamilyProjectionV40>, RlContractError> {
    build_for_scope_with_assembly(
        (scope, state),
        surface,
        actor,
        step,
        physical,
        substep,
        |base| {
            assemble_scope_parts(
                (scope, state),
                surface,
                actor,
                step,
                physical,
                substep,
                (base, Some(base)),
            )
        },
    )
}

/// Full common reconstruction at every original family call, for genuine
/// complete-output/binding parity checks. No production caller selects it.
#[cfg(all(
    test,
    feature = "limited-fdn-fixtures",
    not(feature = "standard-magezero-fixtures")
))]
pub(crate) fn build_for_scope_fully_rebuilt(
    state: &GameState,
    surface: &PolicySurfaceV5,
    actor: PlayerId,
    step: u64,
    physical: u64,
    substep: (u32, u32),
    scope: crate::rl::CommonProjectionScopeV42,
) -> Result<Vec<FamilyProjectionV40>, RlContractError> {
    build_for_scope_with_assembly(
        (scope, state),
        surface,
        actor,
        step,
        physical,
        substep,
        |base| {
            assemble_scope_parts(
                (scope, state),
                surface,
                actor,
                step,
                physical,
                substep,
                (base, None),
            )
        },
    )
}

/// Every family value must equal the one from repeating the common build for each
/// family, and one complete assembly must make that build once instead of 25 times.
#[cfg(all(
    test,
    feature = "limited-fdn-fixtures",
    not(feature = "standard-magezero-fixtures")
))]
pub(crate) fn assert_shared_build_equals_full_rebuild(
    state: &GameState,
    surface: &PolicySurfaceV5,
    actor: PlayerId,
    step: u64,
    physical: u64,
    substep: (u32, u32),
    scope: crate::rl::CommonProjectionScopeV42,
) {
    let build = |families: FamilyPartsBuilderV40| {
        crate::rl::test_counting_common_family_builds(|| {
            families(state, surface, actor, step, physical, substep, scope).unwrap()
        })
    };
    let (shared, shared_builds) = build(build_for_scope);
    let (rebuilt, rebuilt_builds) = build(build_for_scope_fully_rebuilt);
    assert!(shared == rebuilt);
    assert_eq!((shared_builds, rebuilt_builds), (1, 25));
}

fn build_for_scope_with_assembly(
    request: (crate::rl::CommonProjectionScopeV42, &GameState),
    surface: &PolicySurfaceV5,
    actor: PlayerId,
    step: u64,
    physical: u64,
    substep: (u32, u32),
    assemble: impl FnOnce(
        &crate::rl::BorrowedCommonObservationV42<'_>,
    ) -> Result<Vec<FamilyProjectionV40>, RlContractError>,
) -> Result<Vec<FamilyProjectionV40>, RlContractError> {
    let (scope, state) = request;
    if matches!(
        scope,
        crate::rl::CommonProjectionScopeV42::NextFiveV59
            | crate::rl::CommonProjectionScopeV42::TinybonesV72
            | crate::rl::CommonProjectionScopeV42::LilianaV73
            | crate::rl::CommonProjectionScopeV42::ChandraV74
            | crate::rl::CommonProjectionScopeV42::KaitoV75
    ) {
        crate::snack_wide_life_v59::validate(state).map_err(RlContractError)?;
    } else {
        crate::snack_wide_life_v59::require_legacy(state).map_err(RlContractError)?;
    }
    if matches!(
        scope,
        crate::rl::CommonProjectionScopeV42::ConquerorV49
            | crate::rl::CommonProjectionScopeV42::FakeV50
            | crate::rl::CommonProjectionScopeV42::RavenousV51
            | crate::rl::CommonProjectionScopeV42::PreparedV57
            | crate::rl::CommonProjectionScopeV42::NextFiveV59
            | crate::rl::CommonProjectionScopeV42::GraveyardReturnV61
            | crate::rl::CommonProjectionScopeV42::CallV62
            | crate::rl::CommonProjectionScopeV42::EndTurnV68
            | crate::rl::CommonProjectionScopeV42::GenesisWaveV69
            | crate::rl::CommonProjectionScopeV42::VivienV70
            | crate::rl::CommonProjectionScopeV42::MuldrothaV71
            | crate::rl::CommonProjectionScopeV42::TinybonesV72
            | crate::rl::CommonProjectionScopeV42::LilianaV73
            | crate::rl::CommonProjectionScopeV42::ChandraV74
            | crate::rl::CommonProjectionScopeV42::KaitoV75
    ) {
        crate::bloodthirsty_conqueror_v49::validate(state).map_err(RlContractError)?;
    } else {
        crate::bloodthirsty_conqueror_v49::require_legacy_consumer(state)
            .map_err(RlContractError)?;
    }
    match scope {
        crate::rl::CommonProjectionScopeV42::ExistingV40 => {
            return build(state, surface, actor, step, physical, substep)
        }
        crate::rl::CommonProjectionScopeV42::FullAjaniV42 => {
            return build_for_ajani_v42(state, surface, actor, step, physical, substep)
        }
        crate::rl::CommonProjectionScopeV42::FullFaebloomV43 => {
            return build_for_faebloom_v43(state, surface, actor, step, physical, substep)
        }
        crate::rl::CommonProjectionScopeV42::DivineV44
        | crate::rl::CommonProjectionScopeV42::HunterV45
        | crate::rl::CommonProjectionScopeV42::EatenV46 => {}
        crate::rl::CommonProjectionScopeV42::PandaV47
        | crate::rl::CommonProjectionScopeV42::SeasonV48
        | crate::rl::CommonProjectionScopeV42::ConquerorV49
        | crate::rl::CommonProjectionScopeV42::FakeV50
        | crate::rl::CommonProjectionScopeV42::RavenousV51
        | crate::rl::CommonProjectionScopeV42::PreparedV57
        | crate::rl::CommonProjectionScopeV42::NextFiveV59
        | crate::rl::CommonProjectionScopeV42::GraveyardReturnV61
        | crate::rl::CommonProjectionScopeV42::CallV62
        | crate::rl::CommonProjectionScopeV42::EndTurnV68
        | crate::rl::CommonProjectionScopeV42::GenesisWaveV69
        | crate::rl::CommonProjectionScopeV42::VivienV70
        | crate::rl::CommonProjectionScopeV42::MuldrothaV71
        | crate::rl::CommonProjectionScopeV42::TinybonesV72
        | crate::rl::CommonProjectionScopeV42::LilianaV73
        | crate::rl::CommonProjectionScopeV42::ChandraV74
        | crate::rl::CommonProjectionScopeV42::KaitoV75 => {}
    }
    // This is the original first complete common build, after the unchanged
    // scope checks and before any family validation/construction.
    let common = crate::rl::BorrowedCommonObservationV42::build(
        (scope, state),
        surface,
        actor,
        step,
        physical,
        substep,
    )?;
    assemble(&common)
}

fn assemble_scope_parts(
    request: (crate::rl::CommonProjectionScopeV42, &GameState),
    surface: &PolicySurfaceV5,
    actor: PlayerId,
    step: u64,
    physical: u64,
    substep: (u32, u32),
    common: (
        &crate::rl::BorrowedCommonObservationV42<'_>,
        Option<&crate::rl::BorrowedCommonObservationV42<'_>>,
    ),
) -> Result<Vec<FamilyProjectionV40>, RlContractError> {
    let (scope, state) = request;
    let (base, reused) = common;
    let game_outcome_projection = base.projection().clone();
    let mut parts = vec![
        FamilyProjectionV40::Early(Box::new(
            crate::akroma_early_public_v40::build(state, base.projection().clone(), actor)
                .map_err(|error| {
                    diagnose_observation_error("family.akroma_early_public_v40", error)
                })?,
        )),
        FamilyProjectionV40::Sower(Box::new(
            crate::sower_public_v1::parts_for_common_scope_with_common(
                (scope, state),
                surface,
                actor,
                step,
                physical,
                substep,
                reused,
            )
            .map_err(|error| diagnose_observation_error("family.sower_public_v1", error))?,
        )),
        FamilyProjectionV40::Frenzied(Box::new(
            crate::frenzied_public_v1::parts_for_common_scope_with_common(
                (scope, state),
                surface,
                actor,
                step,
                physical,
                substep,
                reused,
            )
            .map_err(|error| diagnose_observation_error("family.frenzied_public_v1", error))?,
        )),
        FamilyProjectionV40::Wildwood(Box::new(
            crate::wildwood_public_v1::parts_for_common_scope_with_common(
                (scope, state),
                surface,
                actor,
                step,
                physical,
                substep,
                reused,
            )
            .map_err(|error| diagnose_observation_error("family.wildwood_public_v1", error))?,
        )),
        FamilyProjectionV40::Authority(Box::new(
            crate::authority_public_v1::parts_for_common_scope_with_common(
                (scope, state),
                surface,
                actor,
                step,
                physical,
                substep,
                reused,
            )
            .map_err(|error| diagnose_observation_error("family.authority_public_v1", error))?,
        )),
        FamilyProjectionV40::Employment(Box::new(
            crate::employment_public_v1::parts_for_common_scope_with_common(
                (scope, state),
                surface,
                actor,
                step,
                physical,
                substep,
                reused,
            )
            .map_err(|error| diagnose_observation_error("family.employment_public_v1", error))?,
        )),
        FamilyProjectionV40::Cerberus(Box::new(
            crate::cerberus_public_v1::parts_for_common_scope_with_common(
                (scope, state),
                surface,
                actor,
                step,
                physical,
                substep,
                reused,
            )
            .map_err(|error| diagnose_observation_error("family.cerberus_public_v1", error))?,
        )),
        FamilyProjectionV40::Librarian(Box::new(
            crate::librarian_public_v1::parts_for_common_scope_with_common(
                (scope, state),
                surface,
                actor,
                step,
                physical,
                substep,
                reused,
            )
            .map_err(|error| diagnose_observation_error("family.librarian_public_v1", error))?,
        )),
        FamilyProjectionV40::ExtraTurn(Box::new(
            crate::extra_turn_public_v1::parts_for_common_scope_with_common(
                (scope, state),
                surface,
                actor,
                step,
                physical,
                substep,
                reused,
            )
            .map_err(|error| diagnose_observation_error("family.extra_turn_public_v1", error))?,
        )),
        FamilyProjectionV40::Juggernaut(Box::new(
            crate::juggernaut_public_v1::parts_for_common_scope_with_common(
                (scope, state),
                surface,
                actor,
                step,
                physical,
                substep,
                reused,
            )
            .map_err(|error| diagnose_observation_error("family.juggernaut_public_v1", error))?,
        )),
        FamilyProjectionV40::Ashroot(Box::new(
            crate::ashroot_public_v1::parts_for_common_scope_with_common(
                (scope, state),
                surface,
                actor,
                step,
                physical,
                substep,
                reused,
            )
            .map_err(|error| diagnose_observation_error("family.ashroot_public_v1", error))?,
        )),
        FamilyProjectionV40::Banishing(Box::new(
            crate::banishing_public_v1::parts_for_common_scope_with_common(
                (scope, state),
                surface,
                actor,
                step,
                physical,
                substep,
                reused,
            )
            .map_err(|error| diagnose_observation_error("family.banishing_public_v1", error))?,
        )),
        FamilyProjectionV40::Stromkirk(Box::new(
            crate::stromkirk_public_v1::parts_for_common_scope_with_common(
                (scope, state),
                surface,
                actor,
                step,
                physical,
                substep,
                reused,
            )
            .map_err(|error| diagnose_observation_error("family.stromkirk_public_v1", error))?,
        )),
        FamilyProjectionV40::Gourmand(Box::new(
            crate::gourmand_public_v1::parts_for_common_scope_with_common(
                (scope, state),
                surface,
                actor,
                step,
                physical,
                substep,
                reused,
            )
            .map_err(|error| diagnose_observation_error("family.gourmand_public_v1", error))?,
        )),
        FamilyProjectionV40::Garruk(Box::new(
            crate::garruk_public_v1::parts_for_common_scope_with_common(
                (scope, state),
                surface,
                actor,
                step,
                physical,
                substep,
                reused,
            )
            .map_err(|error| diagnose_observation_error("family.garruk_public_v1", error))?,
        )),
        FamilyProjectionV40::Crystal(Box::new(
            crate::crystal_public_v1::parts_for_common_scope_with_common(
                (scope, state),
                surface,
                actor,
                step,
                physical,
                substep,
                reused,
            )
            .map_err(|error| diagnose_observation_error("family.crystal_public_v1", error))?,
        )),
        FamilyProjectionV40::Arahbo(Box::new(
            crate::arahbo_public_v1::parts_for_common_scope_with_common(
                (scope, state),
                surface,
                actor,
                step,
                physical,
                substep,
                reused,
            )
            .map_err(|error| diagnose_observation_error("family.arahbo_public_v1", error))?,
        )),
        FamilyProjectionV40::Strongbox(Box::new(
            crate::strongbox_public_v1::parts_for_common_scope_with_common(
                (scope, state),
                surface,
                actor,
                step,
                physical,
                substep,
                reused,
            )
            .map_err(|error| diagnose_observation_error("family.strongbox_public_v1", error))?,
        )),
        FamilyProjectionV40::Fiery(Box::new(
            crate::fiery_observation_v1::parts_for_common_scope_with_common(
                (scope, state),
                surface,
                actor,
                step,
                physical,
                substep,
                reused,
            )
            .map_err(|error| diagnose_observation_error("family.fiery_observation_v1", error))?,
        )),
        FamilyProjectionV40::Krenko(Box::new(
            crate::krenko_observation_v1::parts_for_common_scope_with_common(
                (scope, state),
                surface,
                actor,
                step,
                physical,
                substep,
                reused,
            )
            .map_err(|error| diagnose_observation_error("family.krenko_observation_v1", error))?,
        )),
        FamilyProjectionV40::ZulAshur(Box::new(
            crate::zul_ashur_observation_v1::parts_for_common_scope_with_common(
                (scope, state),
                surface,
                actor,
                step,
                physical,
                substep,
                reused,
            )
            .map_err(|error| {
                diagnose_observation_error("family.zul_ashur_observation_v1", error)
            })?,
        )),
        FamilyProjectionV40::Banner(Box::new(
            crate::banner_observation_v1::parts_for_common_scope_with_common(
                (scope, state),
                surface,
                actor,
                step,
                physical,
                substep,
                reused,
            )
            .map_err(|error| diagnose_observation_error("family.banner_observation_v1", error))?,
        )),
        FamilyProjectionV40::Inspiration(Box::new(
            crate::inspiration_observation_v1::parts_for_common_scope_with_common(
                (scope, state),
                surface,
                actor,
                step,
                physical,
                substep,
                reused,
            )
            .map_err(|error| {
                diagnose_observation_error("family.inspiration_observation_v1", error)
            })?,
        )),
        FamilyProjectionV40::Fishing(Box::new(FishingProjectionV40 {
            parts: crate::fishing_pole_observation_v39::parts_for_common_scope_with_common(
                (scope, state),
                surface,
                actor,
                step,
                physical,
                substep,
                reused,
            )
            .map_err(|error| {
                diagnose_observation_error("family.fishing_pole_observation_v39", error)
            })?,
            actions: Vec::new(),
        })),
    ];
    if let Ok(selector) = crate::rules_meaning_game_outcome_protection_v1::live_selector() {
        let protection = crate::game_outcome_protection_public_v1::capture(state, &selector)
            .map_err(|_| RlContractError("invalid current game-outcome facts".into()))?;
        let roots = crate::card_def::CARD_DEFS
            .iter()
            .enumerate()
            .filter(|(_, def)| def.is_executable() && def.game_outcome_protection_v1.is_some())
            .map(|(index, _)| {
                let card_id = u16::try_from(index)
                    .map_err(|_| RlContractError("game-outcome definition index".into()))?;
                crate::rules_meaning_game_outcome_protection_v1::meaning(&selector, card_id)
                    .map_err(|_| RlContractError("unsupported game-outcome printed root".into()))
            })
            .collect::<Result<Vec<_>, _>>()?;
        parts.push(FamilyProjectionV40::GameOutcome(Box::new(
            GameOutcomeProjectionV40 {
                facts: GameOutcomeFactsV40 { protection, roots },
                projection: game_outcome_projection,
            },
        )));
    }
    parts.push(FamilyProjectionV40::Twinflame(Box::new(
        crate::twinflame_observation_v1::parts_for_common_scope_with_common(
            (scope, state),
            surface,
            actor,
            step,
            physical,
            substep,
            reused,
        )
        .map_err(|error| diagnose_observation_error("family.twinflame_observation_v1", error))?,
    )));
    Ok(parts)
}

pub(crate) fn validate_state(state: &GameState) -> Result<(), String> {
    if let Ok(selector) = crate::rules_meaning_game_outcome_protection_v1::live_selector() {
        crate::game_outcome_protection_public_v1::capture(state, &selector)
            .map_err(|_| "invalid game-outcome current public authority".to_string())?;
    }
    crate::fishing_pole_v39::lifecycle::validate_state(state)?;
    crate::planeswalker_v1::validate_heartfire_recipients_v12(state)?;
    crate::twinflame_observation_v1::validate_projection_authority(state).map_err(|e| e.0)?;
    crate::effect::validate_pending_effect_choice(state)?;
    crate::sower_restriction_capture_v1::complete_family(state).map_err(|e| e.0)?;
    crate::effect::frenzied_goblin_resolution_v1::validate(state)?;
    crate::wildwood_capture_v1::validate_state(state)?;
    crate::authority_public_capture_v1::validate_state(state)?;
    crate::effect::temporary_control_v1::authority::validate(state)?;
    crate::cerberus_capture_v1::validate_state(state)?;
    crate::librarian_activation_v1::validate_state(state)?;
    crate::raid_entry_v1::validate_state(state)?;
    crate::gorehorn_damage_v1::validate_state(state)?;
    crate::soul_shackled_zombie_v1::validate_state(state)?;
    crate::extra_turn_v1::validate(state)?;
    crate::ashroot_animist_v1::validate_state(state)?;
    crate::banishing_light_v1::validate_state(state)?;
    crate::garruks_uprising_v1::validate_state(state)?;
    crate::arahbo_v1::validate_state(state)?;
    crate::effect::crystal_prevention_v1::validate(state)?;
    crate::equipment_damage_source_v4::validate_state(state)?;
    crate::krenko_v1::validate_state(state)?;
    crate::zul_ashur_v1::validate_state(state)?;
    crate::heraldic_banner_v1::validate_state(state)?;
    crate::engine::validate_legacy_variable_cast_targets(state)?;
    Ok(())
}
pub(crate) fn validate_state_for_ajani_v42(state: &GameState) -> Result<(), String> {
    validate_state_full_scope(state, false)
}
pub(crate) fn validate_state_for_divine_v44(state: &GameState) -> Result<(), String> {
    validate_state_full_scope(state, true)
}
fn validate_state_full_scope(state: &GameState, divine: bool) -> Result<(), String> {
    validate_state_full_scope_with_recipients(
        state,
        divine,
        crate::planeswalker_v1::RecipientScopeV1::FullAjaniV42,
    )
}
pub(crate) fn validate_state_for_complete_recipient_scope(
    state: &GameState,
    scope: crate::planeswalker_v1::RecipientScopeV1,
) -> Result<(), String> {
    validate_state_full_scope_with_recipients(state, true, scope)
}
fn validate_state_full_scope_with_recipients(
    state: &GameState,
    divine: bool,
    scope: crate::planeswalker_v1::RecipientScopeV1,
) -> Result<(), String> {
    if let Ok(selector) = crate::rules_meaning_game_outcome_protection_v1::live_selector() {
        crate::game_outcome_protection_public_v1::capture(state, &selector)
            .map_err(|_| "invalid game-outcome current public authority".to_string())?;
    }
    crate::ajani_full_v42::lifecycle::validate_state(state)?;
    crate::fishing_pole_v39::lifecycle::validate_state(state)?;
    match scope {
        crate::planeswalker_v1::RecipientScopeV1::FullAjaniV42 => {
            crate::planeswalker_v1::validate_full_ajani_recipients_v42(state)?
        }
        _ => crate::planeswalker_v1::validate_complete_recipients_v70(state, scope)?,
    }
    crate::twinflame_observation_v1::validate_projection_authority(state).map_err(|e| e.0)?;
    crate::effect::validate_pending_effect_choice(state)?;
    crate::sower_restriction_capture_v1::complete_family(state).map_err(|e| e.0)?;
    crate::effect::frenzied_goblin_resolution_v1::validate(state)?;
    crate::wildwood_capture_v1::validate_state(state)?;
    crate::authority_public_capture_v1::validate_state(state)?;
    crate::effect::temporary_control_v1::authority::validate(state)?;
    crate::cerberus_capture_v1::validate_state(state)?;
    crate::librarian_activation_v1::validate_state(state)?;
    crate::raid_entry_v1::validate_state(state)?;
    crate::gorehorn_damage_v1::validate_state(state)?;
    crate::soul_shackled_zombie_v1::validate_state(state)?;
    crate::extra_turn_v1::validate(state)?;
    crate::ashroot_animist_v1::validate_state(state)?;
    crate::banishing_light_v1::validate_state(state)?;
    crate::garruks_uprising_v1::validate_state(state)?;
    crate::arahbo_v1::validate_state(state)?;
    crate::effect::crystal_prevention_v1::validate(state)?;
    crate::equipment_damage_source_v4::validate_state(state)?;
    crate::krenko_v1::validate_state(state)?;
    crate::zul_ashur_v1::validate_state(state)?;
    crate::heraldic_banner_v1::validate_state(state)?;
    if divine {
        crate::faebloom_trick_v43::validate_state(state)?;
        crate::divine_public_v44::validate_state(state)?;
    } else {
        crate::engine::validate_legacy_variable_cast_targets(state)?;
    }
    Ok(())
}

pub(crate) fn merge_projection(
    base: &crate::rl::PublicObservationProjectionV5,
    parts: &[FamilyProjectionV40],
) -> Result<crate::rl::PublicObservationProjectionV5, RlContractError> {
    let mut merged = base.clone();
    for part in parts {
        let incoming = part.projection();
        let raw = &base.surface.engine_context;
        let proposed = &incoming.surface.engine_context;
        if raw.pending_triggers.len() != proposed.pending_triggers.len() {
            return Err(diagnose_observation_error(
                "family_merge.mixed_family_changed_pending_roster_shape",
                RlContractError("mixed family changed pending roster shape".into()),
            ));
        }
        let mut permitted = base.clone();
        permitted.surface.engine_context.current_stage = proposed.current_stage;
        for (row, next) in permitted
            .surface
            .engine_context
            .pending_triggers
            .iter_mut()
            .zip(&proposed.pending_triggers)
        {
            row.source = next.source.clone();
        }
        if permitted != *incoming {
            return Err(diagnose_observation_error(
                "family_merge.mixed_family_needs_an_additional_explicit_projection_field",
                RlContractError(
                    "mixed family needs an additional explicit projection field".into(),
                ),
            ));
        }
        if proposed.current_stage != raw.current_stage {
            let stage = &mut merged.surface.engine_context.current_stage;
            if *stage != raw.current_stage && *stage != proposed.current_stage {
                return Err(diagnose_observation_error(
                    "family_merge.mixed_families_disagree_on_current_stage",
                    RlContractError("mixed families disagree on current stage".into()),
                ));
            }
            *stage = proposed.current_stage;
        }
        for (index, next) in proposed.pending_triggers.iter().enumerate() {
            if next.source != raw.pending_triggers[index].source {
                let current = &mut merged.surface.engine_context.pending_triggers[index].source;
                if *current != raw.pending_triggers[index].source && *current != next.source {
                    return Err(diagnose_observation_error(
                        "family_merge.mixed_families_disagree_on_captured_observer",
                        RlContractError("mixed families disagree on captured observer".into()),
                    ));
                }
                *current = next.source.clone();
            }
        }
    }
    Ok(merged)
}
