//! Activated and triggered programs of the December challenge lands.
use crate::card_def::{CardType, Keywords, ManaSpendRestrictionDef, Subtype, TargetSpec};
use crate::effect::{EffectOp, ExecCtx, ImpulseDuration, ObjectRef, PlayerRef};
use crate::eternal_cards_v1::{EternalOpV1, EternalTriggerV1};
use crate::event::CommittedEvent;
use crate::ids::{ObjectId, PlayerId};
use crate::mana::{ManaColor, RestrictedManaUnitV1};
use crate::standard_cards_v1::{StandardOpV1, StandardTriggerV1};
use crate::state::{GameState, ObjectLinkV4, Zone};
use crate::trigger::{TriggerCondition, TriggeredAbilityDef};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StateV1 {
    // Multiple resolutions before the next cast all apply to the same spell.
    next_uncounterable: [bool; 2],
}

impl StateV1 {
    pub(crate) fn is_empty(&self) -> bool {
        self.next_uncounterable == [false; 2]
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum OpV1 {
    NextSpellUncounterable,
    AnimateIfNotCreature,
    LoseHandSize,
}

fn op(value: OpV1) -> EffectOp {
    EffectOp::StandardV1(StandardOpV1::EternalV1(EternalOpV1::PopularW05V1(value)))
}

pub fn cori() -> EffectOp {
    EffectOp::ImpulseDraw {
        count: 1,
        duration: ImpulseDuration::UntilOwnersNextTurn,
    }
}

pub fn mistrise() -> EffectOp {
    op(OpV1::NextSpellUncounterable)
}

pub(crate) fn execute(op: &OpV1, ctx: &ExecCtx, state: &mut GameState) {
    match op {
        OpV1::LoseHandSize => {
            let count = state.players[ctx.controller.index()].hand.len();
            if count > 0 {
                crate::event::propose_and_commit(
                    state,
                    crate::event::ProposedEvent::life_loss(ctx.controller, count as i32),
                );
            }
        }
        OpV1::AnimateIfNotCreature => {
            // The regular animation executor checks the source incarnation.
            if !crate::engine::object_has_type(state, ctx.source, CardType::Creature) {
                crate::effect::execute(&EffectOp::AnimateSourcePermanentlyV1, ctx, state);
            }
        }
        OpV1::NextSpellUncounterable => {
            state
                .eternal_v1
                .get_or_insert_with(Default::default)
                .popular_w05
                .next_uncounterable[ctx.controller.index()] = true;
        }
    }
}

/// A completed cast, including a cast without paying its mana cost. Copies
/// put directly on the stack never produce this event.
pub(crate) fn note_cast(state: &mut GameState, spell: ObjectId, controller: PlayerId) {
    if let Some(eternal) = state.eternal_v1.as_mut() {
        if std::mem::take(&mut eternal.popular_w05.next_uncounterable[controller.index()]) {
            crate::eternal_cards_v1::e3::mark_spell_uncounterable(state, spell);
        }
    }
}

pub(crate) fn cleanup(state: &mut GameState) {
    if let Some(eternal) = state.eternal_v1.as_mut() {
        eternal.popular_w05.next_uncounterable = [false; 2];
    }
}

pub(crate) const GREAT_HALL: &str = "Great Hall of the Biblioplex";

pub fn great_hall() -> EffectOp {
    op(OpV1::AnimateIfNotCreature)
}

/// The paid mana ability is an explicit tap like Starting Town's. Only its
/// colored unit carries a restriction, even if the land later leaves play.
pub(crate) fn restrict_produced_mana(
    state: &mut GameState,
    player: PlayerId,
    source: ObjectId,
    color: ManaColor,
) {
    let live = state.objects.get(source);
    if color == ManaColor::C
        || crate::card_def::CARD_DEFS[live.card_def as usize].name != GREAT_HALL
    {
        return;
    }
    let unit = RestrictedManaUnitV1 {
        color,
        restriction: ManaSpendRestrictionDef::InstantOrSorcerySpellV1,
        source: ObjectLinkV4 {
            object: source,
            zone_change_count: live.zone_change_count,
        },
        source_card_def: live.card_def,
    };
    let seat = &mut state.players[player.index()];
    seat.mana_pool[color.pool_index()] -= 1;
    seat.restricted_mana_pool.0.push(unit);
}

fn instant_or_sorcery(types: &[CardType]) -> bool {
    types.contains(&CardType::Instant) || types.contains(&CardType::Sorcery)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TriggerV1 {
    AnimatedCastInstantOrSorcery,
    EntersUntapped,
}

pub(crate) fn trigger_matches(
    condition: TriggerV1,
    events: &[CommittedEvent],
    index: usize,
    source: ObjectId,
    state: &GameState,
) -> bool {
    match condition {
        TriggerV1::EntersUntapped => {
            crate::trigger::battlefield_entry_object(&events[index]) == Some(source)
                && !state.objects.get(source).tapped
        }
        TriggerV1::AnimatedCastInstantOrSorcery => {
            let CommittedEvent::SpellCast { spell, controller } = events[index] else {
                return false;
            };
            let live = state.objects.get(source);
            live.controller == controller
                && live.v4.animation_timestamp.is_some_and(|timestamp| {
                    crate::continuous_characteristics_v1::granted_ability_survives(
                        state, source, timestamp,
                    )
                })
                && instant_or_sorcery(crate::trigger::selected_spell_types(state, spell))
        }
    }
}

fn wizard_boost() -> EffectOp {
    EffectOp::BindTemporaryBoostToTriggerSource {
        power: 1,
        toughness: 0,
    }
}

const fn trigger(condition: TriggerCondition, effect: fn() -> EffectOp) -> TriggeredAbilityDef {
    TriggeredAbilityDef {
        condition,
        effect,
        home_zone: Zone::Battlefield,
        intervening_if_kicked: false,
        intervening_if_controls_another_source_card: false,
        face_index: 0,
    }
}

const GREAT_HALL_TRIGGERS: [TriggeredAbilityDef; 1] = [trigger(
    TriggerCondition::StandardV1(StandardTriggerV1::EternalV1(
        EternalTriggerV1::PopularW05V1(TriggerV1::AnimatedCastInstantOrSorcery),
    )),
    wizard_boost,
)];

const ACADEMY: &str = "Ni'Var Science Academy";

fn academy_modes() -> [(TargetSpec, EffectOp); 2] {
    [
        (
            TargetSpec::Creature,
            EffectOp::GrantKeywordTargetUntilEndOfTurn {
                object: ObjectRef::Target(0),
                keyword: Keywords::FLYING,
            },
        ),
        (
            TargetSpec::None,
            EffectOp::Surveil {
                player: PlayerRef::Controller,
                count: 1,
            },
        ),
    ]
}

// Choose the mode and any target on placement. Only the surveil look waits for resolution.
fn academy_choice() -> EffectOp {
    EffectOp::Choice {
        controller: PlayerRef::Controller,
        options: academy_modes().into_iter().map(|(_, op)| op).collect(),
    }
}

const ACADEMY_TRIGGERS: [TriggeredAbilityDef; 1] = [trigger(
    TriggerCondition::StandardV1(StandardTriggerV1::EternalV1(
        EternalTriggerV1::PopularW05V1(TriggerV1::EntersUntapped),
    )),
    academy_choice,
)];

pub(crate) fn trigger_modes(name: &str, effect: &EffectOp) -> Option<Vec<(TargetSpec, EffectOp)>> {
    (name == ACADEMY && *effect == academy_choice()).then(|| Vec::from(academy_modes()))
}

pub(crate) fn academy_mode_spec(name: &str, effect: &EffectOp) -> Option<TargetSpec> {
    if name != ACADEMY {
        return None;
    }
    academy_modes()
        .into_iter()
        .find_map(|(spec, branch)| (branch == *effect).then_some(spec))
}

fn create_map() -> EffectOp {
    EffectOp::CreateToken {
        token_def: crate::card_def::card_id_by_name("Map Token").expect("Map Token in catalog"),
        controller: PlayerRef::Controller,
    }
}

const ANCHORAGE_TRIGGERS: [TriggeredAbilityDef; 1] =
    [trigger(TriggerCondition::Attacks, create_map)];

pub(crate) fn triggers_for(name: &str) -> &'static [TriggeredAbilityDef] {
    match name {
        GREAT_HALL => &GREAT_HALL_TRIGGERS,
        ACADEMY => &ACADEMY_TRIGGERS,
        "Restless Anchorage" => &ANCHORAGE_TRIGGERS,
        _ => &[],
    }
}

pub(crate) fn trigger_target_spec(name: &str, effect: &EffectOp) -> Option<TargetSpec> {
    if let Some(spec) = academy_mode_spec(name, effect) {
        return Some(spec);
    }
    triggers_for(name)
        .iter()
        .any(|trigger| {
            let template = (trigger.effect)();
            template == *effect
                || crate::trigger::source_bound_trigger_program_matches(&template, effect)
        })
        .then_some(TargetSpec::None)
}

/// The separate tail reads the actual hand after draw replacements and choices.
pub fn castle_locthwain() -> EffectOp {
    EffectOp::Sequence(vec![
        EffectOp::DrawCards {
            player: PlayerRef::Controller,
            count: 1,
        },
        op(OpV1::LoseHandSize),
    ])
}

/// The historical changeling list omits three native creature types. Keep
/// that list unchanged while granting Mutavault the full set.
pub(crate) const MUTAVAULT_TYPES: &[Subtype] = &{
    let legacy = Subtype::CREATURE_TYPES;
    let mut all = [Subtype::Bear; Subtype::CREATURE_TYPES.len() + 3];
    let mut i = 0;
    while i < legacy.len() {
        all[i] = legacy[i];
        i += 1;
    }
    all[i] = Subtype::Bear;
    all[i + 1] = Subtype::Juggernaut;
    all[i + 2] = Subtype::Minotaur;
    all
};

/// Type choices include names absent from the native subtype vocabulary.
/// Grant those only for the active universal animation, never merely from
/// the presence of a large finite set or a superseded animation record.
pub(crate) fn animated_type_match(
    state: &GameState,
    object: ObjectId,
    represented: bool,
) -> Option<bool> {
    let live = state.objects.get(object);
    let def = &crate::card_def::CARD_DEFS[live.card_def as usize];
    let timestamp = live.v4.animation_timestamp?;
    if !matches!(def.name, "Mutavault" | GREAT_HALL | "Restless Anchorage") {
        return None;
    }
    let universal = crate::continuous_characteristics_v1::animation(state, object).is_some_and(
        |(animation, active)| active == timestamp && animation.subtypes == MUTAVAULT_TYPES,
    );
    Some(
        crate::engine::object_has_type(state, object, CardType::Creature)
            && (represented || universal),
    )
}

/// Modal land plays reuse the engine's suspended land choice and its two
/// visible mana options. The card's face, not a second land definition, owns
/// all later mana decisions. Other zone changes put the front face up.
pub(crate) const PATHWAY_COLORS: [ManaColor; 2] = [ManaColor::B, ManaColor::G];

pub(crate) fn is_pathway(def: &crate::card_def::CardDef) -> bool {
    def.name == "Darkbore Pathway"
        && def.is_playable_land()
        && def.mana_ability_choices == PATHWAY_COLORS
        && def.transform_face.as_ref().is_some_and(|face| {
            face.name == "Slitherbore Pathway" && face.types == [CardType::Land]
        })
}

/// Return the entry event for either face of a modal land drop. This uses
/// the same zone-change interpreter and controller as any other land play.
pub(crate) fn pathway_entry(
    state: &GameState,
    source: ObjectId,
    controller: PlayerId,
    color: Option<ManaColor>,
) -> Option<crate::event::ProposedEvent> {
    let def = &crate::card_def::CARD_DEFS[state.objects.get(source).card_def as usize];
    if !is_pathway(def) {
        return None;
    }
    let mut entry = if color == Some(PATHWAY_COLORS[1]) {
        crate::event::ProposedEvent::transformed_battlefield_return(source, 1, controller)
    } else {
        crate::event::ProposedEvent::zone_change_to_battlefield_under_controller(source, controller)
    };
    if crate::doubling_season_v48::requires_successor(state) {
        if let crate::event::ProposedEvent::ZoneChange(change) = &mut entry {
            change.counter_origin_v48 = Some(crate::doubling_season_v48::CounterOriginV48::Rule);
        }
    }
    Some(entry)
}

pub(crate) fn entered_this_turn_or_controls_basic_land(
    state: &GameState,
    player: PlayerId,
    source: ObjectId,
) -> bool {
    state.objects.get(source).v4.entered_battlefield_this_turn
        || state.players[player.index()]
            .battlefield
            .iter()
            .copied()
            .any(|id| {
                crate::engine::object_has_type(state, id, CardType::Land)
                    && crate::engine::effective_supertypes(state, id)
                        .contains(&crate::card_def::Supertype::Basic)
            })
}
