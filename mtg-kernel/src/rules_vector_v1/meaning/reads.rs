//! Meaning tables for conditions, dynamic amounts and object filters.
//!
//! Conventions shared by every table here, so that encodings that read the
//! same game state collapse onto one `ReadAtom`:
//! - Counting cards of a type in a zone is always
//!   `(player, zone, Typed(type), Count)` for a numeric amount and
//!   `(player, zone, Typed(type), AtLeast(k))` for a threshold. An existence
//!   check is the threshold `AtLeast(1)`, never `Any`, so "has a creature
//!   card in your graveyard" and "at least one creature card in your
//!   graveyard" are the same fact.
//! - A read of something that happened this turn uses `EventThisTurn` with
//!   the zone the event put the object into (a land drop is Battlefield, a
//!   death is Graveyard, a draw is Hand).
//! - A filter's returned relation is the control restriction the filter's
//!   own predicate checks; `None` when the predicate checks no control and
//!   the consumer's scan decides whose objects are considered.

use super::*;
use crate::card_def::{OptionalAdditionalCostDef, SubtypeConjunctionDef};

/// The `AtLeast` aggregate for a threshold, bucketed like `AmtF::fixed`.
fn at_least(n: i64) -> AggF {
    match AmtF::fixed(n) {
        AmtF::Fixed(bucket) => AggF::AtLeast(bucket),
        AmtF::Unit
        | AmtF::X
        | AmtF::Dynamic
        | AmtF::All
        | AmtF::UntilType(_)
        | AmtF::Half
        | AmtF::Minus(_) => unreachable!("AmtF::fixed returns Fixed for a non-negative count"),
    }
}

/// Reads a resolution-time condition performs.
pub(crate) fn effect_cond(cond: &EffectCond, env: &Env, out: &mut Collector) {
    match cond {
        // Constant conditions read nothing.
        EffectCond::Always => {}
        EffectCond::TargetPlayerLifeTotalEquals { index, life } => {
            out.read(
                player_ref(PlayerRef::Target(*index)),
                None,
                Some(ObjF::Player),
                AggF::Characteristic,
            );
            // Exact life-total equality has no predicate facet in v1.
            let _ = life;
            out.atoms.push(Atom::Opaque);
        }
        EffectCond::Never => {}
        EffectCond::DiscardedNonLandForCost => {
            // Reads the cards this cast's additional cost discarded
            // (hand -> graveyard) and asks whether any is a nonland card.
            // Vocabulary gap: no nonland-card class and no cast-provenance
            // aggregate; nearest is "a card went to your graveyard".
            out.read(
                RelF::You,
                Some(ZoneF::Graveyard),
                Some(ObjF::AnyCard),
                AggF::EventThisTurn,
            );
        }
        EffectCond::LandfallThisTurn => {
            // Reads the controller's land drops this turn.
            out.read(
                RelF::You,
                Some(ZoneF::Battlefield),
                Some(ObjF::Typed(CardTypeF::Land)),
                AggF::EventThisTurn,
            );
        }
        EffectCond::TargetInZone(slot, zone) => {
            // Whether the targeted object is still in `zone` (the 608.2b
            // legality recheck, incarnation-exact).
            out.read(
                RelF::ObjectController,
                Some(ZoneF::from(*zone)),
                Some(env.target_obj(*slot)),
                at_least(1),
            );
        }
        EffectCond::TargetIsColor(slot, color) => {
            // Reads the targeted object's printed colors.
            // Vocabulary gap: `ReadAtom` carries no color, so the color
            // tested is not represented; the read is of a characteristic.
            let _ = color;
            out.read(
                RelF::ObjectController,
                None,
                Some(env.target_obj(*slot)),
                AggF::Characteristic,
            );
        }
        EffectCond::And(first, second) => {
            effect_cond(first, env, out);
            effect_cond(second, env, out);
        }
        EffectCond::ControlsArtifactCount(minimum) => {
            out.read(
                RelF::You,
                Some(ZoneF::Battlefield),
                Some(ObjF::Typed(CardTypeF::Artifact)),
                at_least(i64::from(*minimum)),
            );
        }
        EffectCond::ControlsOtherSubtypeCount {
            subtype,
            minimum_count,
        } => {
            // Permanents the controller controls with the subtype, other
            // than the source. Vocabulary gap: ObjF has no subtype class.
            let _ = subtype;
            out.read(
                RelF::You,
                Some(ZoneF::Battlefield),
                Some(ObjF::Permanent),
                at_least(i64::from(*minimum_count)),
            );
        }
        EffectCond::ControllerGraveyardCreatureCardsAtLeast(minimum) => {
            out.read(
                RelF::You,
                Some(ZoneF::Graveyard),
                Some(ObjF::Typed(CardTypeF::Creature)),
                at_least(i64::from(*minimum)),
            );
        }
        EffectCond::ControlsAnotherSourceCard => {
            // Another battlefield object of the controller's with the
            // source's own card definition. The definition is the source's
            // own, so no referenced card id is known here.
            out.read(
                RelF::You,
                Some(ZoneF::Battlefield),
                Some(ObjF::SpecificCard),
                at_least(1),
            );
        }
        EffectCond::TargetWasCastForWarp(slot) => {
            // Reads whether the targeted permanent, still the same
            // battlefield incarnation, resolved from a spell cast for its
            // warp cost. Vocabulary gap: no cast-provenance aggregate;
            // nearest is an event about that object this turn (a warped
            // permanent is exiled at the end step it was cast).
            out.read(
                RelF::ObjectController,
                Some(ZoneF::Battlefield),
                Some(env.target_obj(*slot)),
                AggF::EventThisTurn,
            );
        }
        EffectCond::SourceStillInTriggerZone => {
            // Reads whether the trigger's source is still the incarnation
            // that triggered, in the zone it triggered from. Vocabulary
            // gap: no zone is fixed here (the trigger's home zone is a
            // separate fact); nearest is "this object exists".
            out.read(RelF::You, None, Some(ObjF::ThisObject), AggF::Any);
        }
        EffectCond::WasKicked => {
            // Reads cast-scoped metadata: whether this casting paid its
            // optional additional cost. Vocabulary gap: no cost-paid
            // aggregate; nearest is an event about this object.
            optional_cost_paid(out);
        }
        EffectCond::OptionalAdditionalCostPaid(kind) => {
            match kind {
                OptionalAdditionalCostDef::CollectEvidence { minimum_mana_value } => {
                    // The size of the payment is a cost fact, not part of
                    // the read of whether it was paid.
                    let _ = minimum_mana_value;
                }
                #[cfg(feature = "popular-202612-fixtures")]
                OptionalAdditionalCostDef::BlightOneV1 => {}
                OptionalAdditionalCostDef::Bargain => {}
                OptionalAdditionalCostDef::Casualty(minimum_power) => {
                    // The sacrificed creature's power bound is a cost fact.
                    let _ = minimum_power;
                }
            }
            optional_cost_paid(out);
        }
        EffectCond::ControllerGraveyardHasType(card_type) => {
            out.read(
                RelF::You,
                Some(ZoneF::Graveyard),
                Some(ObjF::from(*card_type)),
                at_least(1),
            );
        }
        EffectCond::OpponentHasCardsInHand => {
            out.read(
                RelF::Opponent,
                Some(ZoneF::Hand),
                Some(ObjF::AnyCard),
                at_least(1),
            );
        }
        EffectCond::ControlsOtherIncarnationSubtypeCount {
            subtype,
            minimum_count,
        } => {
            // Same read as `ControlsOtherSubtypeCount`; only the exclusion
            // of the source is incarnation-exact. Vocabulary gap: ObjF has
            // no subtype class.
            let _ = subtype;
            out.read(
                RelF::You,
                Some(ZoneF::Battlefield),
                Some(ObjF::Permanent),
                at_least(i64::from(*minimum_count)),
            );
        }
        EffectCond::TargetSpellCanBeCountered(slot) => {
            // The targeted spell is still on the stack (exact incarnation)
            // and its definition does not say it can't be countered.
            out.read(
                RelF::ObjectController,
                Some(ZoneF::Stack),
                Some(env.target_obj(*slot)),
                at_least(1),
            );
        }
        EffectCond::ControllerGraveyardCardCountAtLeast(minimum) => {
            // Nontoken, noncopy cards the controller owns in their graveyard.
            out.read(
                RelF::You,
                Some(ZoneF::Graveyard),
                Some(ObjF::AnyCard),
                at_least(i64::from(*minimum)),
            );
        }
        EffectCond::OpponentLostLifeThisTurn | EffectCond::ControllersTurnV1 => {
            out.atoms.push(Atom::Opaque);
        }
        #[cfg(feature = "popular-202612-fixtures")]
        EffectCond::ControllerGainedLifeAtLeastV1(_) => out.atoms.push(Atom::Opaque),
        EffectCond::ControllerAttackedThisTurn => {
            out.read(
                RelF::You,
                Some(ZoneF::Battlefield),
                Some(ObjF::Typed(CardTypeF::Creature)),
                AggF::EventThisTurn,
            );
            // EventThisTurn cannot distinguish declarations from other events.
            out.atoms.push(Atom::Opaque);
        }
        EffectCond::CreatureDiedThisTurn => {
            // Any creature, either player's, went battlefield -> graveyard
            // this turn.
            out.read(
                RelF::EachPlayer,
                Some(ZoneF::Graveyard),
                Some(ObjF::Typed(CardTypeF::Creature)),
                AggF::EventThisTurn,
            );
        }
        EffectCond::ControlsCreaturePowerAtLeast(minimum) => {
            // Whether a creature the controller controls has current power
            // at least `minimum`. Vocabulary gap: `Characteristic` carries
            // no threshold.
            let _ = minimum;
            out.read(
                RelF::You,
                Some(ZoneF::Battlefield),
                Some(ObjF::Typed(CardTypeF::Creature)),
                AggF::Characteristic,
            );
        }
        EffectCond::ControlsOtherIncarnationCreaturePowerAtLeast(minimum) => {
            let _ = minimum;
            out.read(
                RelF::You,
                Some(ZoneF::Battlefield),
                Some(ObjF::Typed(CardTypeF::Creature)),
                AggF::Characteristic,
            );
            // The vocabulary lacks a power threshold and source incarnation.
            out.atoms.push(Atom::Opaque);
        }
        EffectCond::TargetManaValueAtMost(slot, maximum) => {
            // Reads the targeted object's printed mana value before it moves.
            // Vocabulary gap: `Characteristic` carries no threshold.
            let _ = maximum;
            out.read(
                RelF::ObjectController,
                None,
                Some(env.target_obj(*slot)),
                AggF::Characteristic,
            );
        }
        EffectCond::TargetIsLegalForAbility { index, spec } => {
            let _ = spec;
            out.read(
                RelF::You,
                Some(ZoneF::Battlefield),
                Some(env.target_obj(*index)),
                AggF::Characteristic,
            );
            // Full legality also includes captured incarnation and protection.
            out.atoms.push(Atom::Opaque);
        }
        EffectCond::PlayerControlsPermanentType { player, card_type } => {
            let _ = (player, card_type);
            out.atoms.push(Atom::Opaque);
        }
        EffectCond::TargetControlledByController(slot)
        | EffectCond::TargetControllerPoisonAtLeast(slot, _) => {
            out.read(
                RelF::ObjectController,
                None,
                Some(env.target_obj(*slot)),
                AggF::Characteristic,
            );
            out.atoms.push(Atom::Opaque);
        }
    }
}

/// The read of whether this casting paid an optional additional cost.
fn optional_cost_paid(out: &mut Collector) {
    out.read(RelF::You, None, Some(ObjF::ThisObject), AggF::EventThisTurn);
}

/// Emits the read behind a dynamic value and returns its amount facet.
pub(crate) fn dynamic_value(value: DynamicValueDef, out: &mut Collector) -> AmtF {
    match value {
        DynamicValueDef::BattlefieldPermanentsWithSubtype(subtype) => {
            // Every battlefield permanent, either controller, with the
            // subtype. Vocabulary gap: ObjF has no subtype class.
            let _ = subtype;
            out.read(
                RelF::EachPlayer,
                Some(ZoneF::Battlefield),
                Some(ObjF::Permanent),
                AggF::Count,
            );
            AmtF::Dynamic
        }
        DynamicValueDef::Fixed(n) => AmtF::fixed(i64::from(n)),
        DynamicValueDef::GraveyardCardsNamedV1(_) => {
            // Cards with one name in all graveyards.
            // Vocabulary gap: no name-class read.
            out.atoms.push(Atom::Opaque);
            AmtF::Dynamic
        }
        DynamicValueDef::SixIfDungeonCompletedElseTwoV1 => {
            // Two, or six once the controller completed a dungeon.
            // Vocabulary gap: no dungeon read.
            out.atoms.push(Atom::Opaque);
            AmtF::Dynamic
        }
        DynamicValueDef::UrzasLandsIfMetalcraftV1 => {
            // One, or with three artifacts the controller's Urza's lands.
            // Vocabulary gap: no conditional count or subtype class.
            out.read(
                RelF::You,
                Some(ZoneF::Battlefield),
                Some(ObjF::Permanent),
                AggF::Count,
            );
            out.atoms.push(Atom::Opaque);
            AmtF::Dynamic
        }
        DynamicValueDef::ControllerLifeTotal => {
            // Frozen count/read vocabulary cannot encode a player's signed life
            // total as a token quantity. The precise Ajani successor owns it.
            out.atoms.push(Atom::Opaque);
            AmtF::Dynamic
        }
        DynamicValueDef::DistinctManaValuesAmongControlledNonlandPermanents => {
            out.read(
                RelF::You,
                Some(ZoneF::Battlefield),
                Some(ObjF::Permanent),
                AggF::Characteristic,
            );
            // The fixed vocabulary has no nonland exclusion or distinct
            // mana-value grouping. Preserve that limitation explicitly.
            out.atoms.push(Atom::Opaque);
            AmtF::Dynamic
        }
        DynamicValueDef::ControlledPermanentsWithType(card_type) => {
            out.read(
                RelF::You,
                Some(ZoneF::Battlefield),
                Some(ObjF::from(card_type)),
                AggF::Count,
            );
            AmtF::Dynamic
        }
        DynamicValueDef::ControllerGraveyardCardsWithType(card_type) => {
            // Nontoken cards of the type the controller owns in their
            // graveyard.
            out.read(
                RelF::You,
                Some(ZoneF::Graveyard),
                Some(ObjF::from(card_type)),
                AggF::Count,
            );
            AmtF::Dynamic
        }
        DynamicValueDef::AmountIfControllerControlsEach {
            required,
            amount_when_met,
            amount_otherwise,
        } => {
            // One existence check per required pair: a permanent the
            // controller controls carrying both subtypes. Vocabulary gap:
            // ObjF has no subtype class.
            for pair in required {
                let SubtypeConjunctionDef { first, second } = pair;
                let _ = (first, second);
                out.read(
                    RelF::You,
                    Some(ZoneF::Battlefield),
                    Some(ObjF::Permanent),
                    at_least(1),
                );
            }
            // The value is one of two fixed numbers chosen by the board, so
            // as an amount it is state-dependent (`Dynamic`). Vocabulary
            // gap: AmtF cannot carry the two candidate magnitudes.
            let _ = (amount_when_met, amount_otherwise);
            AmtF::Dynamic
        }
        DynamicValueDef::ControlledPermanentsWithSubtype(subtype) => {
            // Permanents the controller controls with the subtype.
            // Vocabulary gap: ObjF has no subtype class.
            let _ = subtype;
            out.read(
                RelF::You,
                Some(ZoneF::Battlefield),
                Some(ObjF::Permanent),
                AggF::Count,
            );
            AmtF::Dynamic
        }
    }
}

/// Emits the read behind a dynamic count and returns its amount facet.
pub(crate) fn dynamic_count(count: DynamicCountDef, out: &mut Collector) -> AmtF {
    match count {
        DynamicCountDef::ControllerBattlefieldAnyType(types) => {
            // Permanents the caster controls with any listed type.
            for &card_type in types {
                out.read(
                    RelF::You,
                    Some(ZoneF::Battlefield),
                    Some(ObjF::from(card_type)),
                    AggF::Count,
                );
            }
            AmtF::Dynamic
        }
        DynamicCountDef::ControllerGraveyardAnyType(types) => {
            // Cards in the caster's graveyard with any listed type.
            for &card_type in types {
                out.read(
                    RelF::You,
                    Some(ZoneF::Graveyard),
                    Some(ObjF::from(card_type)),
                    AggF::Count,
                );
            }
            AmtF::Dynamic
        }
        DynamicCountDef::CreaturesAttackedThisTurn => {
            out.read(
                RelF::EachPlayer,
                Some(ZoneF::Battlefield),
                Some(ObjF::Typed(CardTypeF::Creature)),
                AggF::EventThisTurn,
            );
            AmtF::Dynamic
        }
        DynamicCountDef::CardsCycledOrDiscardedThisTurnV1 => {
            // Cards the caster cycled or discarded this turn. Vocabulary
            // gap: no aggregate for discards as events this turn.
            out.read(
                RelF::You,
                Some(ZoneF::Graveyard),
                Some(ObjF::AnyCard),
                AggF::EventThisTurn,
            );
            AmtF::Dynamic
        }
        DynamicCountDef::TenCreatureCardsInAllGraveyardsV1 => {
            out.read(
                RelF::EachPlayer,
                Some(ZoneF::Graveyard),
                Some(ObjF::Typed(CardTypeF::Creature)),
                AggF::Count,
            );
            AmtF::Dynamic
        }
        DynamicCountDef::ControllerAttackingCreatures => {
            out.read(
                RelF::You,
                Some(ZoneF::Battlefield),
                Some(ObjF::Typed(CardTypeF::Creature)),
                AggF::Count,
            );
            // The frozen vocabulary has no current-attacker predicate. Do
            // not identify this with the distinct attacked-this-turn count.
            out.atoms.push(Atom::Opaque);
            AmtF::Dynamic
        }
        DynamicCountDef::ControllerDrawsThisTurn => {
            // The caster's draws this turn. Vocabulary gap: no aggregate
            // for the number of events this turn.
            out.read(
                RelF::You,
                Some(ZoneF::Hand),
                Some(ObjF::AnyCard),
                AggF::EventThisTurn,
            );
            AmtF::Dynamic
        }
        DynamicCountDef::ControllerHasCreatureWithAndWithoutSubtype(subtype) => {
            // One iff the caster controls a creature with the subtype and a
            // creature without it: two existence checks over the caster's
            // creatures, emitted one read per check (as the per-requirement
            // reads of `AmountIfControllerControlsEach`). Vocabulary gap:
            // ObjF has no subtype class, so the two reads coincide.
            let _ = subtype;
            for _half in [true, false] {
                out.read(
                    RelF::You,
                    Some(ZoneF::Battlefield),
                    Some(ObjF::Typed(CardTypeF::Creature)),
                    at_least(1),
                );
            }
            AmtF::Dynamic
        }
        DynamicCountDef::SpellTargetsTappedPermanentV1 => {
            // One iff a chosen target is a tapped battlefield permanent
            // (Ride's End). The same vocabulary gap as below.
            out.read(
                RelF::ObjectController,
                Some(ZoneF::Battlefield),
                Some(ObjF::Permanent),
                AggF::Characteristic,
            );
            AmtF::Dynamic
        }
        DynamicCountDef::SpellTargetsBlueSpellV1 => {
            // One iff a chosen target is a blue spell (Mystical Dispute).
            out.read(
                RelF::ObjectController,
                Some(ZoneF::Stack),
                Some(ObjF::Spell),
                AggF::Characteristic,
            );
            AmtF::Dynamic
        }
        DynamicCountDef::SpellTargetsTappedCreature => {
            // One iff a chosen target is a tapped battlefield creature.
            // Vocabulary gap: no tapped-status aggregate; nearest is a
            // read of the object's characteristics.
            out.read(
                RelF::ObjectController,
                Some(ZoneF::Battlefield),
                Some(ObjF::Typed(CardTypeF::Creature)),
                AggF::Characteristic,
            );
            AmtF::Dynamic
        }
        DynamicCountDef::ControllerBattlefieldSubtype(_)
        | DynamicCountDef::ControllerHasPermanentSubtype(_) => {
            // Vocabulary gap: ObjF has no subtype class. Preserve the actual
            // controller, zone and count-versus-presence aggregate.
            out.read(
                RelF::You,
                Some(ZoneF::Battlefield),
                Some(ObjF::Permanent),
                if matches!(count, DynamicCountDef::ControllerHasPermanentSubtype(_)) {
                    at_least(1)
                } else {
                    AggF::Count
                },
            );
            AmtF::Dynamic
        }
        DynamicCountDef::ControllerCreatureTotalPower => {
            out.read(
                RelF::You,
                Some(ZoneF::Battlefield),
                Some(ObjF::Typed(CardTypeF::Creature)),
                AggF::Characteristic,
            );
            // Vocabulary gap: no sum-of-power aggregate or floor operation.
            out.atoms.push(Atom::Opaque);
            AmtF::Dynamic
        }
    }
}

/// The creatures a creature filter selects, and whose they are.
pub(crate) fn creature_filter(filter: CreatureFilter) -> (ObjF, Option<RelF>) {
    // The matcher always requires a battlefield creature; it checks control
    // only for `OpponentControlled`.
    let creature = ObjF::Typed(CardTypeF::Creature);
    match filter {
        CreatureFilter::AnyControlled => (creature, None),
        CreatureFilter::ControlledWithSubtype(subtype) => {
            // Vocabulary gap: ObjF has no subtype class.
            let _ = subtype;
            (creature, None)
        }
        CreatureFilter::WithoutKeyword(keyword) => {
            // Vocabulary gap: ObjF has no keyword-exclusion class.
            let _ = keyword;
            (creature, None)
        }
        CreatureFilter::OpponentControlled => (creature, Some(RelF::Opponent)),
        CreatureFilter::All => (creature, None),
    }
}

/// The library cards a search filter accepts.
pub(crate) fn library_card_filter(filter: LibraryCardFilter, out: &mut Collector) -> ObjF {
    match filter {
        LibraryCardFilter::LandWithSubtype(subtype) => {
            // A land card with the subtype. Vocabulary gap: ObjF has no
            // subtype class.
            let _ = subtype;
            ObjF::Typed(CardTypeF::Land)
        }
        LibraryCardFilter::BasicLand => ObjF::BasicLand,
        LibraryCardFilter::BasicLandOrGate => {
            // A basic land card, or any card with the Gate subtype. The
            // matcher does not test the Land type on the Gate side, but Gate
            // is a land subtype (CR 205.3i) and an object only carries
            // subtypes of its own card types (CR 205.3d), so the accepted
            // set is land cards. Vocabulary gap: ObjF has no subtype class.
            ObjF::Typed(CardTypeF::Land)
        }
        LibraryCardFilter::CardDefinition(id) => {
            out.referenced_cards.push(id);
            ObjF::SpecificCard
        }
        LibraryCardFilter::BasicLandWithAnySubtype(subtypes) => {
            // A basic land card with one of the subtypes. Vocabulary gap:
            // ObjF has no subtype class.
            let _ = subtypes;
            ObjF::BasicLand
        }
        LibraryCardFilter::AnyLand | LibraryCardFilter::LandWithBasicLandType => {
            ObjF::Typed(CardTypeF::Land)
        }
        LibraryCardFilter::CardWithAnySubtypeV1(subtypes) => {
            // Land subtypes occur only on lands. Vocabulary gap: ObjF has no
            // subtype class.
            let _ = subtypes;
            ObjF::Typed(CardTypeF::Land)
        }
        LibraryCardFilter::AnyCard => ObjF::AnyCard,
        LibraryCardFilter::CardWithTypeV1(card_type) => ObjF::Typed(card_type.into()),
        LibraryCardFilter::ArtifactManaValueAtMostV1(maximum) => {
            // The frozen vocabulary has no library mana-value bound.
            let _ = maximum;
            out.atoms.push(Atom::Opaque);
            ObjF::Typed(CardTypeF::Artifact)
        }
        LibraryCardFilter::ArtifactManaCostZeroOrOneV1 => {
            // A mana-cost shape, not a mana value: opaque to the vocabulary.
            out.atoms.push(Atom::Opaque);
            ObjF::Typed(CardTypeF::Artifact)
        }
        LibraryCardFilter::BlueInstantV1 => {
            // The color refinement has no facet.
            out.atoms.push(Atom::Opaque);
            ObjF::Typed(CardTypeF::Instant)
        }
        LibraryCardFilter::ColorlessCreatureV1 => {
            // The colorless refinement has no facet.
            out.atoms.push(Atom::Opaque);
            ObjF::Typed(CardTypeF::Creature)
        }
        LibraryCardFilter::InstantOrFlashV1 => {
            // The flash alternative has no facet.
            out.atoms.push(Atom::Opaque);
            ObjF::Typed(CardTypeF::Instant)
        }
        LibraryCardFilter::ArtifactCreatureOrEnchantmentManaValueAtMost(_) => ObjF::Permanent,
        LibraryCardFilter::ArtifactWithManaValue(_) => {
            // The frozen vocabulary lacks an exact mana-value read predicate.
            out.atoms.push(Atom::Opaque);
            ObjF::Typed(CardTypeF::Artifact)
        }
        LibraryCardFilter::CreatureManaValueAtMost(_) => {
            // The frozen vocabulary cannot express this mana-value ceiling.
            out.atoms.push(Atom::Opaque);
            ObjF::Typed(CardTypeF::Creature)
        }
        LibraryCardFilter::InstantOrSorceryManaValue(value) => {
            let _ = value;
            // The vocabulary lacks a disjunction of types and exact mana value.
            out.atoms.push(Atom::Opaque);
            ObjF::AnyCard
        }
        LibraryCardFilter::InstantOrSorceryCardV1 => {
            // The vocabulary lacks a disjunction of types.
            out.atoms.push(Atom::Opaque);
            ObjF::AnyCard
        }
        LibraryCardFilter::CardWithSubtypeV1(subtype) => {
            // Vocabulary gap: ObjF has no subtype class.
            let _ = subtype;
            out.atoms.push(Atom::Opaque);
            ObjF::AnyCard
        }
        LibraryCardFilter::ArtifactOrEnchantmentCardV1 => {
            // The vocabulary lacks a disjunction of permanent types.
            out.atoms.push(Atom::Opaque);
            ObjF::Permanent
        }
        LibraryCardFilter::GreenCreatureV1 => {
            // The color refinement has no facet.
            out.atoms.push(Atom::Opaque);
            ObjF::Typed(CardTypeF::Creature)
        }
        LibraryCardFilter::InstantOrSorceryManaValueAtMostV1(maximum) => {
            let _ = maximum;
            // The vocabulary lacks a disjunction of types and a mana-value bound.
            out.atoms.push(Atom::Opaque);
            ObjF::AnyCard
        }
    }
}

/// The permanents a permanent filter selects, and whose they are.
pub(crate) fn permanent_filter(filter: PermanentFilter) -> (ObjF, Option<RelF>) {
    // The type predicate checks no control; the consumer scans one
    // player's battlefield.
    match filter {
        PermanentFilter::ArtifactOrCreature => {
            // Vocabulary gap: no two-type union class; nearest is any
            // permanent.
            (ObjF::Permanent, None)
        }
        PermanentFilter::Artifact | PermanentFilter::AnotherArtifact => {
            // Source exclusion is marked opaque by the consuming cost.
            (ObjF::Typed(CardTypeF::Artifact), None)
        }
        PermanentFilter::Creature => (ObjF::Typed(CardTypeF::Creature), None),
        PermanentFilter::Land => (ObjF::Typed(CardTypeF::Land), None),
        PermanentFilter::Token => (ObjF::Token, None),
        PermanentFilter::AnotherWithSubtype(_) => (ObjF::Permanent, None),
        PermanentFilter::DesertV1 => {
            // Vocabulary gap: ObjF has no subtype class.
            (ObjF::Typed(CardTypeF::Land), None)
        }
        PermanentFilter::BlueV1 => {
            // Vocabulary gap: ObjF has no color class.
            (ObjF::Permanent, None)
        }
        PermanentFilter::NonlandV1 => (ObjF::NonlandPermanent, None),
        // Vocabulary gap: ObjF has no artifact-or-creature union.
        PermanentFilter::AnotherArtifactOrCreatureV1 => (ObjF::Permanent, None),
        PermanentFilter::ForestOrPlainsV1 => {
            // Vocabulary gap: ObjF has no subtype class.
            (ObjF::Typed(CardTypeF::Land), None)
        }
        // Vocabulary gap: ObjF has no subtype class.
        PermanentFilter::WithSubtypeV1(_) => (ObjF::Permanent, None),
        PermanentFilter::GreenCreatureV1 => {
            // Vocabulary gap: ObjF has no color class.
            (ObjF::Typed(CardTypeF::Creature), None)
        }
        // Vocabulary gap: ObjF has no nontoken refinement of a type class.
        #[cfg(feature = "popular-202612-fixtures")]
        PermanentFilter::NontokenBlackCreatureV1 => (ObjF::Typed(CardTypeF::Creature), None),
        PermanentFilter::NontokenArtifactV1 => (ObjF::Typed(CardTypeF::Artifact), None),
        #[cfg(feature = "popular-202612-fixtures")]
        PermanentFilter::AnyV1 => (ObjF::Permanent, None),
    }
}

/// The permanents a definition-level permanent filter selects.
pub(crate) fn permanent_filter_def(filter: PermanentFilterDef) -> (ObjF, Option<RelF>) {
    // Control is checked by the consuming cost component, not the filter.
    match filter {
        PermanentFilterDef::LandWithSubtype(subtype) => {
            // Vocabulary gap: ObjF has no subtype class.
            let _ = subtype;
            (ObjF::Typed(CardTypeF::Land), None)
        }
        PermanentFilterDef::CreatureWithColor(color) => {
            // Vocabulary gap: ObjF has no color refinement.
            let _ = color;
            (ObjF::Typed(CardTypeF::Creature), None)
        }
        PermanentFilterDef::Artifact => (ObjF::Typed(CardTypeF::Artifact), None),
        PermanentFilterDef::CreatureV1 => (ObjF::Typed(CardTypeF::Creature), None),
        PermanentFilterDef::LandV1 => (ObjF::Typed(CardTypeF::Land), None),
        PermanentFilterDef::WithSubtypeV1(subtype) => {
            // Vocabulary gap: ObjF has no subtype refinement.
            let _ = subtype;
            (ObjF::Typed(CardTypeF::Creature), None)
        }
        PermanentFilterDef::TappedCreatureV1 | PermanentFilterDef::UnblockedAttackingCreatureV1 => {
            // Vocabulary gap: ObjF has no tapped or combat refinement.
            (ObjF::Typed(CardTypeF::Creature), None)
        }
    }
}

/// The cards a card-type predicate accepts.
pub(crate) fn card_type_predicate(predicate: CardTypePredicate) -> ObjF {
    match predicate {
        CardTypePredicate::InstantOrSorcery => {
            // Vocabulary gap: no two-type union class; nearest is the
            // instant card class.
            ObjF::Typed(CardTypeF::Instant)
        }
    }
}
