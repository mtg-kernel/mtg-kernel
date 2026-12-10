//! December 2026 W04 card programs.
use crate::card_def::{mana_color_mask, CardDef, CardType, TargetSpec};
use crate::card_def::{Keywords, Supertype, CARD_DEFS};
use crate::effect::{CreatureFilter, EffectFrame, EffectOp, ObjectRef, PlayerRef};
use crate::effect::{EffectContinuation, EffectObjectBinding, ExecCtx};
use crate::eternal_cards_v1::e3::{E3ChoiceKindV1, E3ChoiceV1};
use crate::eternal_cards_v1::{EternalOpV1, EternalTriggerV1};
use crate::eternal_cube_c1c_v1::targets::{C1cTargetV1, KolaghanModeV1};
use crate::eternal_sideboard_s1d_v1::targets::S1dTargetV1;
use crate::eternal_vintage_e7b_v1::E7bTriggerV1;
use crate::event::{self, ProposedEvent};
use crate::ids::ObjectId;
use crate::ids::PlayerId;
use crate::mana::{Cost, ManaColor, Pip};
use crate::standard_cards_v1::StandardTargetV1;
use crate::standard_cards_v1::{StandardOpV1, StandardTriggerV1};
use crate::state::Target;
use crate::state::{GameState, StackItemKind, Zone};
use crate::trigger::{TriggerCondition, TriggeredAbilityDef};
use serde::{Deserialize, Serialize};

/// CR 702.102 and 709. A single announcement selects Wear, Tear or both.
/// The paired filter has separate occurrences of "target", so an artifact
/// enchantment can occupy both slots. Resolution processes Wear first.
pub const FUSED_TARGETS: TargetSpec =
    TargetSpec::StandardV1(StandardTargetV1::C1cV1(C1cTargetV1::KolaghanPairV1(
        KolaghanModeV1::DestroyArtifactV1,
        KolaghanModeV1::DestroyEnchantmentV1,
    )));

pub fn destroy() -> EffectOp {
    EffectOp::DestroyObject {
        object: ObjectRef::Target(0),
    }
}

pub fn fused() -> EffectOp {
    crate::eternal_cube_c1c_v1::kolaghans_command(
        KolaghanModeV1::DestroyArtifactV1,
        KolaghanModeV1::DestroyEnchantmentV1,
    )
}

pub(crate) fn has_fuse(def: &CardDef) -> bool {
    def.mode3
        .as_ref()
        .is_some_and(|m| m.target_spec == FUSED_TARGETS)
}

pub(crate) fn split_cost(def: &CardDef, mode: u8) -> Option<Cost> {
    if !has_fuse(def) {
        return None;
    }
    Some(match mode {
        0 => def.cost,
        1 => Cost {
            generic: 0,
            pips: &[Pip::Colored(ManaColor::W)],
            x_count: 0,
        },
        2 => Cost {
            generic: 1,
            pips: &[Pip::Colored(ManaColor::R), Pip::Colored(ManaColor::W)],
            x_count: 0,
        },
        _ => return None,
    })
}

pub(crate) fn split_mode(state: &GameState, spell: ObjectId) -> Option<u8> {
    if let Some(pending) = state
        .engine
        .pending_cast
        .as_ref()
        .filter(|p| p.spell == spell)
    {
        return pending.mode_chosen;
    }
    state
        .stack
        .iter()
        .find(|s| s.kind == StackItemKind::Spell && s.source == spell)
        .map(|s| s.mode_chosen)
}

pub(crate) fn mode_colors(mode: u8) -> u8 {
    match mode {
        0 => mana_color_mask(ManaColor::R),
        1 => mana_color_mask(ManaColor::W),
        _ => mana_color_mask(ManaColor::R) | mana_color_mask(ManaColor::W),
    }
}

pub(crate) fn split_allowed(state: &GameState, spell: ObjectId, mode: u8) -> bool {
    let origin = state
        .engine
        .pending_cast
        .as_ref()
        .filter(|p| p.spell == spell)
        .map_or_else(|| state.objects.get(spell).zone, |p| p.origin_zone);
    (mode < 2 || mode == 2 && origin == Zone::Hand)
        && !crate::eternal_sideboard_s1b_v1::applying_mage_names(state)
            .iter()
            .any(|&(_, name)| name == "Wear" && mode != 1 || name == "Tear" && mode != 0)
}
fn bind(state: &GameState, object: ObjectId) -> EffectObjectBinding {
    let live = state.objects.get(object);
    EffectObjectBinding {
        object,
        expected_zone: live.zone,
        expected_zone_change_count: live.zone_change_count,
    }
}

fn offer(
    continuation: &mut EffectContinuation,
    kind: ChoiceV1,
    player: PlayerId,
    bindings: Vec<EffectObjectBinding>,
    (min, max): (u16, u16),
    path: Vec<u16>,
) {
    let remaining = continuation.frames.clone();
    crate::eternal_cards_v1::e3::offer(
        continuation,
        E3ChoiceV1 {
            kind: E3ChoiceKindV1::PopularW04V1(kind),
            player,
            candidates: bindings
                .iter()
                .map(|binding| Target::Object(binding.object))
                .collect(),
            bindings,
            min,
            max,
            ordered: false,
            path,
            remaining,
        },
    );
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum OpV1 {
    Hunt,
    AdversaryPlus,
    March,
    Deluge,
    CountersForHandSize,
    VendettaGroup { group: u16 },
    VendettaSearch { group: u16, index: u16 },
    AvengersLand,
    AvengersBasic { player: PlayerId },
    Ultima,
}

impl OpV1 {
    pub(crate) fn contains_player_choice(&self) -> bool {
        matches!(
            self,
            Self::Hunt
                | Self::AdversaryPlus
                | Self::VendettaGroup { .. }
                | Self::VendettaSearch { .. }
                | Self::AvengersLand
                | Self::AvengersBasic { .. }
        )
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ChoiceV1 {
    Hunt,
    AdversaryDiscard,
    Vendetta {
        owner: PlayerId,
        group: u16,
        index: u16,
    },
    AvengersBasic,
}

impl ChoiceV1 {
    pub(crate) fn library_search(&self) -> bool {
        matches!(self, Self::Vendetta { .. } | Self::AvengersBasic)
    }
    pub(crate) fn chooser_private(&self) -> bool {
        self.library_search() || matches!(self, Self::AdversaryDiscard)
    }
    pub(crate) fn public_purpose(&self) -> crate::rl::TargetSelectionPurposeV4 {
        if matches!(self, Self::AdversaryDiscard) {
            return crate::rl::TargetSelectionPurposeV4::CardSelection;
        }
        if self.library_search() {
            return crate::rl::TargetSelectionPurposeV4::SearchResult;
        }
        crate::rl::TargetSelectionPurposeV4::PermanentSelection
    }
}

fn op(leaf: OpV1) -> EffectOp {
    EffectOp::StandardV1(StandardOpV1::EternalV1(EternalOpV1::PopularW04V1(leaf)))
}

pub fn hunt() -> EffectOp {
    op(OpV1::Hunt)
}
pub fn deluge() -> EffectOp {
    op(OpV1::Deluge)
}

const fn trigger(condition: TriggerCondition, effect: fn() -> EffectOp) -> TriggeredAbilityDef {
    TriggeredAbilityDef {
        condition,
        home_zone: Zone::Battlefield,
        intervening_if_kicked: false,
        intervening_if_controls_another_source_card: false,
        face_index: 0,
        effect,
    }
}

fn evoke_sacrifice() -> EffectOp {
    EffectOp::StandardV1(StandardOpV1::EternalV1(EternalOpV1::SacrificeSourceV1))
}

const CHEWER: [TriggeredAbilityDef; 2] = [
    trigger(TriggerCondition::Etb, destroy),
    trigger(
        TriggerCondition::StandardV1(StandardTriggerV1::EternalV1(EternalTriggerV1::E7bV1(
            E7bTriggerV1::EvokedEntersV1,
        ))),
        evoke_sacrifice,
    ),
];

pub(crate) fn triggers_for(name: &str) -> &'static [TriggeredAbilityDef] {
    match name {
        "Ingot Chewer" => &CHEWER,
        "Devil Token" => &DEVIL,
        _ => &[],
    }
}

pub(crate) fn trigger_target_spec(name: &str, effect: &EffectOp) -> Option<TargetSpec> {
    if delayed_effect_matches(name, effect) {
        return Some(TargetSpec::None);
    }
    if !triggers_for(name).iter().any(|t| (t.effect)() == *effect) {
        return None;
    }
    Some(if name == "Devil Token" {
        TargetSpec::AnyTarget
    } else if name == "Ingot Chewer" && *effect == destroy() {
        TargetSpec::ArtifactPermanent
    } else {
        TargetSpec::None
    })
}

fn battlefield(state: &GameState) -> impl Iterator<Item = ObjectId> + '_ {
    state
        .players
        .iter()
        .flat_map(|p| p.battlefield.iter().copied())
}

fn hunt_candidates(state: &GameState, player: PlayerId) -> Vec<EffectObjectBinding> {
    let mut greatest = 0;
    let mut choices = Vec::new();
    for id in battlefield(state).filter(|&id| {
        state.objects.get(id).controller == player
            && [CardType::Creature, CardType::Planeswalker]
                .iter()
                .any(|&ty| crate::engine::object_has_type(state, id, ty))
    }) {
        let value = crate::engine::object_mana_value(state, id);
        if value > greatest {
            greatest = value;
            choices.clear();
        }
        if value == greatest {
            choices.push(bind(state, id));
        }
    }
    choices
}

pub(crate) fn execute(leaf: &OpV1, ctx: &ExecCtx, state: &mut GameState) {
    match leaf {
        OpV1::CountersForHandSize => {
            let count =
                i32::try_from(state.players[ctx.controller.index()].hand.len()).unwrap_or(i32::MAX);
            let team = battlefield(state)
                .filter(|&id| {
                    state.objects.get(id).controller == ctx.controller
                        && crate::engine::object_has_type(state, id, CardType::Creature)
                })
                .collect::<Vec<_>>();
            for id in team {
                if event::add_plus_one_counters(state, id, ctx.controller, count).is_err() {
                    state.engine.halted = Some((
                        crate::engine::UnsupportedMechanic::InvalidEffectContinuation,
                        ctx.source,
                    ));
                    return;
                }
                if crate::step_bound_v1::work_exceeded_v1(state) {
                    return;
                }
            }
        }
        OpV1::March => {
            if let Some(&Target::Object(target)) = ctx.targets.first() {
                if ctx.target_incarnation_matches(0, state)
                    && TargetV1::ArtifactCreatureOrEnchantment.matches(
                        state,
                        ctx.controller,
                        target,
                    )
                    && crate::engine::object_mana_value(state, target) <= ctx.x_value
                {
                    event::propose_and_commit(
                        state,
                        ProposedEvent::zone_change(target, Zone::Exile),
                    );
                }
            }
        }
        OpV1::Deluge => {
            // Each color contributes at most once to the second instruction.
            let colors = [ManaColor::G, ManaColor::W].into_iter().fold(0, |mask, c| {
                mask | mana_color_mask(crate::text_color_change_v1::resolving_color(state, ctx, c))
            });
            let affected = battlefield(state)
                .filter(|&id| crate::engine::object_has_type(state, id, CardType::Creature))
                .map(|id| {
                    (
                        id,
                        if crate::engine::object_color_mask(state, id) & colors != 0 {
                            -3
                        } else {
                            -1
                        },
                    )
                })
                .collect::<Vec<_>>();
            let timestamp = crate::engine::next_timestamp(state);
            for (id, amount) in affected {
                state.engine.until_end_of_turn.push(
                    crate::engine::UntilEndOfTurnEffect::ResolvedObjectEffect {
                        object_id: id,
                        object_zone_change_count: state.objects.get(id).zone_change_count,
                        layer: crate::engine::Layers::POWER_TOUGHNESS,
                        timestamp,
                        duration: crate::engine::EffectDuration::EndOfTurn,
                        power: amount,
                        toughness: amount,
                        grant_haste: false,
                    },
                );
            }
        }
        OpV1::Hunt
        | OpV1::AdversaryPlus
        | OpV1::AvengersLand
        | OpV1::AvengersBasic { .. }
        | OpV1::VendettaGroup { .. }
        | OpV1::VendettaSearch { .. }
        | OpV1::Ultima => {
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
    leaf: &OpV1,
    path: Vec<u16>,
) -> Result<bool, String> {
    match leaf {
        OpV1::VendettaGroup { group } => {
            let group = *group;
            let names = vendetta_names()
                .get(usize::from(group))
                .ok_or("invalid name group")?;
            let options = (0..names.len())
                .map(|index| {
                    op(OpV1::VendettaSearch {
                        group,
                        index: index as u16,
                    })
                })
                .collect();
            continuation.frames.push(EffectFrame::Program {
                op: EffectOp::Choice {
                    controller: PlayerRef::Controller,
                    options,
                },
                path,
            });
            Ok(false)
        }
        OpV1::VendettaSearch { group, index } => {
            vendetta_search(state, continuation, *group, *index, path)
        }
        OpV1::AvengersLand => {
            let ctx = &continuation.ctx;
            let Some(&Target::Object(land)) = ctx.targets.first() else {
                return Ok(false);
            };
            if !ctx.target_incarnation_matches(0, state) {
                return Ok(false);
            }
            let player = state.objects.get(land).controller;
            let who = if player == ctx.controller {
                PlayerRef::Controller
            } else {
                PlayerRef::Opponent
            };
            let search =
                crate::eternal_cards_v1::may_search(who, op(OpV1::AvengersBasic { player }));
            continuation.frames.push(EffectFrame::Program {
                op: EffectOp::Sequence(vec![destroy(), search]),
                path,
            });
            Ok(false)
        }
        OpV1::AvengersBasic { player } => {
            let basics = state.players[player.index()]
                .library
                .iter()
                .copied()
                .filter(|&id| {
                    let def = &CARD_DEFS[state.objects.get(id).card_def as usize];
                    def.is_land && def.supertypes.contains(&Supertype::Basic)
                })
                .map(|id| bind(state, id))
                .collect::<Vec<_>>();
            if basics.is_empty() {
                shuffle_basic(state, *player)?;
                return Ok(false);
            }
            offer(
                continuation,
                ChoiceV1::AvengersBasic,
                *player,
                basics,
                (0, 1),
                path,
            );
            Ok(true)
        }
        OpV1::AdversaryPlus => {
            let opponent = continuation.ctx.controller.opponent();
            let hand = &state.players[opponent.index()].hand;
            if hand.is_empty() {
                finish_adversary_plus(state, &continuation.ctx, None);
                return Ok(false);
            }
            let cards = hand.iter().map(|&id| bind(state, id)).collect();
            offer(
                continuation,
                ChoiceV1::AdversaryDiscard,
                opponent,
                cards,
                (0, 1),
                path,
            );
            Ok(true)
        }
        OpV1::Hunt => {
            let Some(&Target::Player(opponent)) = continuation.ctx.targets.first() else {
                return Ok(false);
            };
            let candidates = hunt_candidates(state, opponent);
            if candidates.is_empty() {
                return Ok(false);
            }
            offer(
                continuation,
                ChoiceV1::Hunt,
                opponent,
                candidates,
                (1, 1),
                path,
            );
            Ok(true)
        }
        other => {
            execute(other, &continuation.ctx, state);
            Ok(false)
        }
    }
}

pub(crate) fn finish_selection(
    state: &mut GameState,
    continuation: &mut EffectContinuation,
    choice: &E3ChoiceV1,
    kind: &ChoiceV1,
    bindings: Vec<EffectObjectBinding>,
) -> Result<bool, String> {
    match kind {
        ChoiceV1::AdversaryDiscard => {
            finish_adversary_plus(state, &continuation.ctx, bindings.first().map(|b| b.object));
        }
        ChoiceV1::AvengersBasic => {
            if let Some(chosen) = bindings.first() {
                let mut proposal = ProposedEvent::zone_change_to_battlefield_under_controller(
                    chosen.object,
                    choice.player,
                );
                if let ProposedEvent::ZoneChange(ref mut change) = proposal {
                    change.force_battlefield_tapped = true;
                }
                event::try_propose_and_commit(state, proposal)
                    .map_err(crate::step_bound_v1::BoundCrossedV1::into_native_v1)?;
            }
            shuffle_basic(state, choice.player)?;
        }
        ChoiceV1::Vendetta {
            owner,
            group,
            index,
        } => {
            if bindings.len() > 4
                || *owner != choice.player.opponent()
                || choice.bindings != vendetta_candidates(state, *owner, *group, *index)?
            {
                return Err("Ancient Vendetta lost its named search".into());
            }
            let shuffle = state
                .preflight_library_shuffle(*owner)
                .map_err(|e| e.to_string())?;
            event::propose_and_commit_batch(
                state,
                bindings
                    .iter()
                    .map(|b| ProposedEvent::zone_change(b.object, Zone::Exile))
                    .collect(),
            );
            if !crate::step_bound_v1::work_exceeded_v1(state) {
                state
                    .commit_library_shuffle(*owner, shuffle)
                    .map_err(|e| e.to_string())?;
            }
        }
        ChoiceV1::Hunt => {
            let [chosen] = bindings.as_slice() else {
                return Err("End of the Hunt requires one permanent".into());
            };
            event::propose_and_commit(
                state,
                ProposedEvent::zone_change(chosen.object, Zone::Exile),
            );
        }
    }
    Ok(false)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum TargetV1 {
    ArtifactCreatureOrPlaneswalkerSpell,
    ArtifactCreatureOrEnchantment,
    UpToOneOpposingArtifactOrCreature,
}

pub const STRIX_TARGET: TargetSpec = TargetSpec::StandardV1(StandardTargetV1::S1dV1(
    S1dTargetV1::PopularW04V1(TargetV1::ArtifactCreatureOrPlaneswalkerSpell),
));

impl TargetV1 {
    pub(crate) fn on_stack(self) -> bool {
        matches!(self, Self::ArtifactCreatureOrPlaneswalkerSpell)
    }
    pub(crate) fn counts(self) -> (u8, u8) {
        match self {
            Self::ArtifactCreatureOrPlaneswalkerSpell | Self::ArtifactCreatureOrEnchantment => {
                (1, 1)
            }
            Self::UpToOneOpposingArtifactOrCreature => (1, 0),
        }
    }
    pub(crate) fn matches(self, state: &GameState, controller: PlayerId, object: ObjectId) -> bool {
        match self {
            Self::ArtifactCreatureOrEnchantment => {
                state.objects.get(object).zone == Zone::Battlefield
                    && [
                        CardType::Artifact,
                        CardType::Creature,
                        CardType::Enchantment,
                    ]
                    .into_iter()
                    .any(|ty| crate::engine::object_has_type(state, object, ty))
            }
            Self::UpToOneOpposingArtifactOrCreature => {
                let live = state.objects.get(object);
                live.zone == Zone::Battlefield
                    && live.controller != controller
                    && (crate::engine::object_has_type(state, object, CardType::Creature)
                        || crate::engine::object_has_type(state, object, CardType::Artifact))
            }
            Self::ArtifactCreatureOrPlaneswalkerSpell => {
                !state
                    .engine
                    .pending_cast
                    .as_ref()
                    .is_some_and(|p| p.spell == object)
                    && state.stack.iter().any(|item| {
                        item.kind == StackItemKind::Spell
                            && item.source == object
                            && [
                                CardType::Artifact,
                                CardType::Creature,
                                CardType::Planeswalker,
                            ]
                            .into_iter()
                            .any(|ty| crate::engine::stack_spell_has_type(state, item, ty))
                    })
            }
        }
    }
}

/// Some(0) is an activatable mana ability that produces no mana. The
/// automatic payment planner must never count the empty activation.
pub(crate) fn amber_mask(state: &GameState, player: PlayerId, def: &CardDef) -> Option<u8> {
    if def.name != "Mox Amber" || !def.has_mana_ability() {
        return None;
    }
    Some(
        battlefield(state)
            .filter(|&id| {
                state.objects.get(id).controller == player
                    && crate::engine::effective_supertypes(state, id)
                        .contains(&crate::card_def::Supertype::Legendary)
                    && (crate::engine::object_has_type(state, id, CardType::Creature)
                        || crate::engine::object_has_type(state, id, CardType::Planeswalker))
            })
            .fold(0, |mask, id| {
                mask | crate::engine::object_color_mask(state, id)
            }),
    )
}

const THEORIST: &str = "The Theorist, Jace Beleren";

fn draw(count: u32) -> EffectOp {
    EffectOp::DrawCards {
        player: PlayerRef::Controller,
        count,
    }
}

pub fn illusion() -> EffectOp {
    EffectOp::CreateToken {
        token_def: crate::card_def::card_id_by_name("Blue Illusion Token").expect("Illusion token"),
        controller: PlayerRef::Controller,
    }
}

pub fn theorist_ultimate() -> EffectOp {
    EffectOp::Sequence(vec![draw(3), op(OpV1::CountersForHandSize)])
}

pub(crate) fn delayed_effect_matches(name: &str, effect: &EffectOp) -> bool {
    name == THEORIST && *effect == draw(1)
}

/// The beginning of the step, independent of any replacement of its draw.
pub(crate) fn begin_draw_step(state: &mut GameState, active: PlayerId) {
    let player = active.opponent();
    let walkers = crate::eternal_legacy_e9a_v1::active_permanents(state, THEORIST, Some(player))
        .collect::<Vec<_>>();
    for walker in walkers {
        let source = crate::state::AbilitySourceContractV4::capture(state, walker);
        crate::eternal_premodern_p1a_v1::queue_trigger(state, source, player, draw(1), None);
    }
}

pub fn avengers_damage() -> EffectOp {
    EffectOp::DamageAllCreatures {
        filter: CreatureFilter::All,
        amount: 3,
    }
}

pub fn avengers_land() -> EffectOp {
    op(OpV1::AvengersLand)
}

pub fn avengers_both() -> EffectOp {
    EffectOp::Sequence(vec![avengers_damage(), avengers_land()])
}

fn shuffle_basic(state: &mut GameState, player: PlayerId) -> Result<(), String> {
    state.shuffle_library(player).map_err(|e| e.to_string())?;
    crate::eternal_cube_c8c_v1::note_library_searched(state, player);
    Ok(())
}

/// Use separate names for split halves, and include lands. Back faces and
/// adventures can be named but do not match the front in the searched zones.
pub fn vendetta_names() -> &'static [Vec<&'static str>] {
    static NAMES: std::sync::OnceLock<Vec<Vec<&'static str>>> = std::sync::OnceLock::new();
    NAMES.get_or_init(|| {
        let mut groups = std::collections::BTreeMap::<char, std::collections::BTreeSet<_>>::new();
        let mut add = |name: &'static str| {
            let first = name.chars().next().unwrap_or(' ').to_ascii_uppercase();
            groups.entry(first).or_default().insert(name);
        };
        for def in CARD_DEFS
            .iter()
            .filter(|d| d.is_executable() && !d.is_token)
        {
            if let Some((left, right)) = split_names(def) {
                add(left);
                add(right);
            } else {
                add(def.object_name);
                if let Some(adventure) = &def.adventure {
                    if !crate::eternal_sideboard_s1d_v1::statics::is_overload(def.name) {
                        add(adventure.name);
                    }
                } else if let Some(other) =
                    crate::eternal_sideboard_s1b_v1::meddling_mage_entry::alternate_spell_name(def)
                {
                    add(other);
                }
            }
            if let Some(back) = &def.transform_face {
                add(back.name);
            }
        }
        groups
            .into_values()
            .map(|names| names.into_iter().collect())
            .collect()
    })
}

fn split_names(def: &CardDef) -> Option<(&'static str, &'static str)> {
    crate::eternal_sideboard_s1b_v1::meddling_mage_entry::split_names(def)
}

pub fn vendetta() -> EffectOp {
    EffectOp::Choice {
        controller: PlayerRef::Controller,
        options: (0..vendetta_names().len())
            .map(|group| {
                op(OpV1::VendettaGroup {
                    group: group as u16,
                })
            })
            .collect(),
    }
}

fn vendetta_candidates(
    state: &GameState,
    owner: PlayerId,
    group: u16,
    index: u16,
) -> Result<Vec<EffectObjectBinding>, String> {
    let &name = vendetta_names()
        .get(usize::from(group))
        .and_then(|g| g.get(usize::from(index)))
        .ok_or("invalid Ancient Vendetta name")?;
    let seat = &state.players[owner.index()];
    Ok(seat
        .graveyard
        .iter()
        .chain(&seat.hand)
        .chain(&seat.library)
        .copied()
        .filter(|&id| {
            let object = state.objects.get(id);
            let def = &CARD_DEFS[object.card_def as usize];
            !object.v4.is_token
                && object.spell_copy_origin.is_none()
                && split_names(def).map_or(def.object_name == name, |(a, b)| a == name || b == name)
        })
        .map(|id| bind(state, id))
        .collect())
}

fn vendetta_search(
    state: &mut GameState,
    continuation: &mut EffectContinuation,
    group: u16,
    index: u16,
    path: Vec<u16>,
) -> Result<bool, String> {
    let Some(&Target::Player(owner)) = continuation.ctx.targets.first() else {
        return Ok(false);
    };
    let player = continuation.ctx.controller;
    if player == owner {
        return Err("Ancient Vendetta needs an opponent".into());
    }
    let choices = vendetta_candidates(state, owner, group, index)?;
    let _ = state
        .preflight_library_shuffle(owner)
        .map_err(|e| e.to_string())?;
    for id in state.players[owner.index()].hand.clone() {
        // spellbench-reviewed-look: the caster searches the opponent's hand.
        state.reveal_distinct_hand_card(player, owner, id)?;
    }
    let max = choices.len().min(4) as u16;
    offer(
        continuation,
        ChoiceV1::Vendetta {
            owner,
            group,
            index,
        },
        player,
        choices,
        (0, max),
        path,
    );
    Ok(true)
}

/// A private search can be saved either before the caster chooses or
/// between the answer and the zone changes. Authenticate both forms before
/// a viewer receives any information about the opponent's hidden zones.
pub(crate) fn validate_vendetta_search(
    state: &GameState,
    pending: &EffectContinuation,
) -> Result<bool, String> {
    use crate::effect::{EffectTargetSelectionPurpose, PendingEffectChoice};
    let is_vendetta = |choice: &E3ChoiceV1| {
        matches!(
            &choice.kind,
            E3ChoiceKindV1::PopularW04V1(ChoiceV1::Vendetta { .. })
        )
    };
    let (choice, selected, legal) = match (&pending.choice, pending.frames.as_slice()) {
        (
            Some(PendingEffectChoice::SelectTargets {
                purpose: EffectTargetSelectionPurpose::EternalV1 { choice },
                selected,
                legal,
                ..
            }),
            [],
        ) if is_vendetta(choice) => (
            choice,
            selected.iter().map(|c| c.target).collect::<Vec<_>>(),
            Some(legal),
        ),
        (None, [EffectFrame::EternalSelectionV1 { choice, selected }]) if is_vendetta(choice) => {
            (choice, selected.clone(), None)
        }
        _ => return Ok(false),
    };
    let E3ChoiceKindV1::PopularW04V1(ChoiceV1::Vendetta {
        owner,
        group,
        index,
    }) = &choice.kind
    else {
        return Ok(false);
    };
    let item = &pending.resolving_item;
    if item.kind != StackItemKind::Spell
        || !item.v4.source_contract.is_some_and(|contract| {
            CARD_DEFS
                .get(contract.card_def as usize)
                .is_some_and(|def| {
                    def.name == "Ancient Vendetta" && def.target_spec == TargetSpec::TargetOpponent
                })
        })
        || item.source != pending.ctx.source
        || item.controller != pending.ctx.controller
        || pending.ctx.stack_item_id != Some(item.v4.stack_item_id)
        || pending.ctx.targets != item.targets
        || item.targets != [Target::Player(*owner)]
        || pending.ctx.target_contracts != item.v4.target_contracts
        || choice.player != item.controller
        || *owner != choice.player.opponent()
        || choice.path != [*group, *index]
        || !choice.remaining.is_empty()
    {
        return Err("Ancient Vendetta lost its cast, opponent or chosen name".into());
    }
    let bindings = vendetta_candidates(state, *owner, *group, *index)?;
    if choice.bindings != bindings
        || choice.ordered
        || choice.min != 0
        || usize::from(choice.max) != bindings.len().min(4)
        || !choice
            .candidates
            .iter()
            .copied()
            .eq(bindings.iter().map(|b| Target::Object(b.object)))
        || selected.len() > usize::from(choice.max)
        || selected
            .iter()
            .enumerate()
            .any(|(i, t)| !choice.candidates.contains(t) || selected[..i].contains(t))
        || legal.is_some_and(|menu| {
            !menu.iter().map(|c| c.target).eq(choice
                .candidates
                .iter()
                .copied()
                .filter(|t| !selected.contains(t)))
        })
    {
        return Err("Ancient Vendetta changed its search results".into());
    }
    Ok(true)
}

pub(crate) fn vendetta_look(
    state: &GameState,
    viewer: PlayerId,
) -> Result<Option<crate::eternal_sideboard_s1a_v1::SurgicalSearchLookV1>, String> {
    use crate::effect::{EffectTargetSelectionPurpose, PendingEffectChoice};
    let Some(pending) = state.engine.pending_effect.as_ref() else {
        return Ok(None);
    };
    let Some(PendingEffectChoice::SelectTargets {
        purpose: EffectTargetSelectionPurpose::EternalV1 { choice },
        ..
    }) = pending.choice.as_ref()
    else {
        return Ok(None);
    };
    let E3ChoiceKindV1::PopularW04V1(ChoiceV1::Vendetta {
        owner,
        group,
        index,
    }) = &choice.kind
    else {
        return Ok(None);
    };
    if choice.player != viewer
        || pending.resolving_item.controller != viewer
        || *owner != viewer.opponent()
    {
        return Ok(None);
    }
    crate::effect::validate_pending_effect_choice(state)?;
    if pending.ctx.targets != [Target::Player(*owner)]
        || choice.bindings != vendetta_candidates(state, *owner, *group, *index)?
    {
        return Err("Ancient Vendetta lost its search".into());
    }
    let seat = &state.players[owner.index()];
    let printings = |cards: &[ObjectId]| {
        let mut names = cards
            .iter()
            .map(|&id| {
                CARD_DEFS[state.objects.get(id).card_def as usize]
                    .name
                    .to_owned()
            })
            .collect::<Vec<_>>();
        names.sort_unstable();
        names
    };
    Ok(Some(
        crate::eternal_sideboard_s1a_v1::SurgicalSearchLookV1 {
            owner: (*owner).into(),
            hand_printings: printings(&seat.hand),
            library_printings: printings(&seat.library),
        },
    ))
}

/// Ultima resolves inside the native end-turn transaction so the replay
/// sees the destruction and stack disposal as one resolution.
pub fn ultima() -> EffectOp {
    op(OpV1::Ultima)
}

pub(crate) fn is_ultima(id: u16) -> bool {
    CARD_DEFS.get(usize::from(id)).is_some_and(|def| {
        def.name == "Ultima"
            && def.is_executable()
            && def.target_spec == TargetSpec::None
            && (def.spell_effect)() == Some(ultima())
    })
}

pub(crate) fn ultima_destroy(state: &mut GameState) {
    let victims = battlefield(state)
        .filter(|&id| {
            (crate::engine::object_has_type(state, id, CardType::Artifact)
                || crate::engine::object_has_type(state, id, CardType::Creature))
                && !crate::engine::has_effective_keyword(state, id, Keywords::INDESTRUCTIBLE)
        })
        .collect();
    let destroyed = crate::effect::without_regenerated_v1(state, victims);
    event::propose_and_commit_batch(
        state,
        destroyed
            .into_iter()
            .map(|id| ProposedEvent::zone_change(id, Zone::Graveyard))
            .collect(),
    );
    if !crate::step_bound_v1::work_exceeded_v1(state) {
        // CR 724.1a. Triggers waiting when the turn ends cease to exist.
        drop(crate::trigger::capture_triggers_without_sba(state));
    }
}

const ADVERSARY: &str = "Ob Nixilis, the Adversary";

pub fn adversary_plus() -> EffectOp {
    op(OpV1::AdversaryPlus)
}

fn finish_adversary_plus(state: &mut GameState, ctx: &ExecCtx, discard: Option<ObjectId>) {
    use crate::card_def::Subtype;
    if let Some(card) = discard {
        crate::engine::commit_discarded_cards(state, &[card]);
    } else {
        crate::effect::execute(
            &EffectOp::LoseLife {
                player: PlayerRef::Opponent,
                amount: 2,
            },
            ctx,
            state,
        );
    }
    let gain = battlefield(state).any(|id| {
        state.objects.get(id).controller == ctx.controller
            && [Subtype::Demon, Subtype::Devil]
                .into_iter()
                .any(|ty| crate::engine::has_effective_subtype(state, id, ty))
    });
    if gain {
        crate::effect::execute(
            &EffectOp::GainLife {
                player: PlayerRef::Controller,
                amount: 2,
            },
            ctx,
            state,
        );
    }
}

pub fn adversary_devil() -> EffectOp {
    EffectOp::CreateToken {
        token_def: crate::card_def::card_id_by_name("Devil Token").expect("Devil token"),
        controller: PlayerRef::Controller,
    }
}

fn devil_dies() -> EffectOp {
    EffectOp::DealDamage {
        target: crate::effect::TargetRef::Target(0),
        amount: 1,
    }
}
const DEVIL: [TriggeredAbilityDef; 1] = [trigger(
    TriggerCondition::LeftBattlefieldToGraveyard,
    devil_dies,
)];

pub fn adversary_ultimate() -> EffectOp {
    EffectOp::Sequence(vec![
        EffectOp::DrawCards {
            player: PlayerRef::Target(0),
            count: 7,
        },
        EffectOp::LoseLife {
            player: PlayerRef::Target(0),
            amount: 7,
        },
    ])
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StateV1 {
    // The cast trigger can survive the original spell or be copied itself.
    // Keep its sacrifice snapshot keyed by the exact stack incarnation.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    casualty: Vec<(crate::state::ObjectLinkV4, i32)>,
    // A permanent spell copy is a fresh virtual object. It retains its
    // copiable exceptions as it enters the battlefield as a token.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    copies: Vec<(ObjectId, i32)>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    march: Option<MarchSelectionV1>,
}

impl StateV1 {
    pub(crate) fn is_empty(&self) -> bool {
        self.casualty.is_empty() && self.copies.is_empty() && self.march.is_none()
    }
}

impl std::hash::Hash for StateV1 {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        if !self.is_empty() {
            b"popular-w04/v1".hash(state);
            self.casualty.hash(state);
            self.copies.hash(state);
            self.march.hash(state);
        }
    }
}

fn lane(state: &GameState) -> Option<&StateV1> {
    Some(&state.eternal_v1.as_ref()?.popular_w04)
}

fn lane_mut(state: &mut GameState) -> &mut StateV1 {
    &mut state
        .eternal_v1
        .get_or_insert_with(Default::default)
        .popular_w04
}

pub(crate) fn note_casualty(state: &mut GameState, source: ObjectId, objects: &[ObjectId]) {
    let [creature] = objects else { return };
    if CARD_DEFS[state.objects.get(source).card_def as usize].name != ADVERSARY {
        return;
    }
    let power = crate::engine::effective_power(state, *creature).max(0);
    let link = crate::eternal_legacy_e9a_v1::live_link(state, source);
    lane_mut(state).casualty.push((link, power));
}

pub(crate) fn copy_loyalty(state: &GameState, id: ObjectId) -> Option<i32> {
    let records = lane(state)?;
    let live = state.objects.get(id);
    if !matches!(
        (live.zone, live.zone_change_count),
        (Zone::Stack, 0) | (Zone::Battlefield, 1)
    ) || CARD_DEFS[live.card_def as usize].name != ADVERSARY
    {
        return None;
    }
    records
        .copies
        .iter()
        .find_map(|&(copy, power)| (id == copy).then_some(power))
}

pub(crate) fn note_casualty_copy(
    state: &mut GameState,
    pending: &EffectContinuation,
    spell: &crate::state::StackItem,
) {
    let Some(parent) = spell.v4.source_contract else {
        return;
    };
    if pending.resolving_item.kind != StackItemKind::TriggeredAbility
        || pending.resolving_item.source != spell.source
        || !matches!(
            spell.v4.optional_additional_cost_paid,
            Some(crate::card_def::OptionalAdditionalCostDef::Casualty(0))
        )
        || CARD_DEFS[parent.card_def as usize].name != ADVERSARY
    {
        return;
    }
    let Some(copy) = state
        .stack
        .last()
        .filter(|item| item.is_copy)
        .map(|item| item.source)
    else {
        return;
    };
    let Some(power) = lane(state).and_then(|s| {
        s.casualty.iter().find_map(|&(link, power)| {
            (link.object == spell.source && link.zone_change_count == parent.zone_change_count)
                .then_some(power)
        })
    }) else {
        state.engine.halted = Some((
            crate::engine::UnsupportedMechanic::InvalidEffectContinuation,
            copy,
        ));
        return;
    };
    lane_mut(state).copies.push((copy, power));
}

pub(crate) fn inherit_casualty_copy(state: &mut GameState, parent: ObjectId, copy: ObjectId) {
    if let Some(power) = copy_loyalty(state, parent) {
        lane_mut(state).copies.push((copy, power));
    }
}

pub const MARCH_TARGET: TargetSpec = TargetSpec::StandardV1(StandardTargetV1::S1dV1(
    S1dTargetV1::PopularW04V1(TargetV1::ArtifactCreatureOrEnchantment),
));

pub fn march() -> EffectOp {
    op(OpV1::March)
}

pub(crate) fn is_march(def: &CardDef) -> bool {
    def.cost.x_count == 1 && def.target_spec == MARCH_TARGET
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct MarchSelectionV1 {
    spell: crate::state::ObjectLinkV4,
    chosen: Vec<EffectObjectBinding>,
    finished: bool,
}

fn selection(state: &GameState, source: ObjectId) -> Option<&MarchSelectionV1> {
    let selected = lane(state)?.march.as_ref()?;
    (selected.spell == crate::eternal_legacy_e9a_v1::live_link(state, source)).then_some(selected)
}

fn white_hand(state: &GameState, source: ObjectId, player: PlayerId) -> Vec<ObjectId> {
    crate::engine::hand_exile_cost_candidates(player, source, ManaColor::W, state)
}

// During target and X enumeration a quote asks whether *some* selection
// pays. Once the player finishes, every preview and the final payment use
// exactly the bound cards. This only reduces generic cost (including taxes).
pub(crate) fn march_reduction(state: &GameState, source: ObjectId, player: PlayerId) -> u32 {
    let count = match selection(state, source) {
        Some(s) if s.finished => s.chosen.len(),
        _ => white_hand(state, source, player).len(),
    };
    u32::try_from(count).unwrap_or(u32::MAX).saturating_mul(2)
}

pub(crate) fn validate_march(
    state: &GameState,
    p: &crate::engine::PendingCast,
) -> Result<(), String> {
    let Some(s) = lane(state).and_then(|w| w.march.as_ref()) else {
        return Ok(());
    };
    let Some(live) = state.objects.try_get(p.spell) else {
        return Err("missing March source".into());
    };
    if !CARD_DEFS.get(live.card_def as usize).is_some_and(is_march)
        || selection(state, p.spell).is_none()
        || p.selected_x_v59().is_none()
        || p.targets_chosen.len() != 1
        || p.cast_mode.is_none()
    {
        return Err("March selection lost its cast or announced X".into());
    }
    let hand = white_hand(state, p.spell, p.controller);
    if s.chosen.iter().enumerate().any(|(i, b)| {
        !hand.contains(&b.object) || bind(state, b.object) != *b || s.chosen[..i].contains(b)
    }) || (!s.finished && (s.chosen.is_empty() || s.chosen.len() >= hand.len()))
    {
        return Err("March requires distinct live white cards from the caster's hand".into());
    }
    Ok(())
}

pub(crate) fn march_open(state: &GameState, p: &crate::engine::PendingCast) -> bool {
    p.selected_x_v59().is_some()
        && p.cast_mode.is_some()
        && p.targets_chosen.len() == 1
        && CARD_DEFS
            .get(p.source_contract.card_def as usize)
            .is_some_and(is_march)
        && !selection(state, p.spell).is_some_and(|s| s.finished)
        && !white_hand(state, p.spell, p.controller).is_empty()
}

pub(crate) fn march_decision(
    state: &GameState,
    p: &crate::engine::PendingCast,
) -> crate::engine::Decision {
    let hand = white_hand(state, p.spell, p.controller);
    let chosen = selection(state, p.spell).map_or(&[][..], |s| s.chosen.as_slice());
    // Every eligible card supplies the same reduction. Binary-search the
    // number needed with the same planner that priced X, including any
    // cost increases, external reductions and minimum-cost effects.
    let mut lo = 0;
    let mut hi = hand.len();
    while lo < hi {
        let mid = lo + (hi - lo) / 2;
        if crate::engine::march_can_omit(state, p, hand.len() - mid) {
            hi = mid;
        } else {
            lo = mid + 1;
        }
    }
    crate::engine::Decision::ChooseEffectTargets {
        player: p.controller,
        source: p.spell,
        selected_count: u16::try_from(chosen.len()).unwrap_or(u16::MAX),
        min_targets: u16::try_from(lo).unwrap_or(u16::MAX),
        max_targets: u16::try_from(hand.len()).unwrap_or(u16::MAX),
        legal_targets: hand
            .into_iter()
            .filter(|&card| !chosen.contains(&bind(state, card)))
            .map(Target::Object)
            .collect(),
        can_finish: chosen.len() >= lo,
    }
}

pub(crate) fn answer_march(state: &mut GameState, target: Option<Target>) -> Result<(), String> {
    let p = state
        .engine
        .pending_cast
        .as_ref()
        .ok_or("missing March cast")?;
    validate_march(state, p)?;
    if !march_open(state, p) {
        return Err("March payment is not open".into());
    }
    let crate::engine::Decision::ChooseEffectTargets {
        legal_targets,
        can_finish,
        ..
    } = march_decision(state, p)
    else {
        unreachable!()
    };
    let pick = match target {
        Some(t @ Target::Object(card)) if legal_targets.contains(&t) => Some(bind(state, card)),
        None if can_finish => None,
        _ => return Err("illegal March hand selection or insufficient payment".into()),
    };
    let spell = crate::eternal_legacy_e9a_v1::live_link(state, p.spell);
    let s = lane_mut(state)
        .march
        .get_or_insert_with(|| MarchSelectionV1 {
            spell,
            chosen: Vec::new(),
            finished: false,
        });
    if let Some(binding) = pick {
        s.chosen.push(binding);
    }
    s.finished = pick.is_none() || legal_targets.len() == 1;
    Ok(())
}

pub(crate) fn clear_march(state: &mut GameState, source: ObjectId, paid: bool) {
    if selection(state, source).is_none() {
        return;
    }
    let Some(s) = lane_mut(state).march.take() else {
        return;
    };
    if paid && !s.chosen.is_empty() {
        event::propose_and_commit_batch(
            state,
            s.chosen
                .into_iter()
                .map(|b| ProposedEvent::zone_change(b.object, Zone::Exile))
                .collect(),
        );
    }
}
