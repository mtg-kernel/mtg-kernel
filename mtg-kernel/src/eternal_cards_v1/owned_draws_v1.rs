//! One replacement choice per draw in selected definition-owned Eternal effects.

use super::EternalOpV1;
use crate::card_def::{TargetSpec, CARD_DEFS};
use crate::effect::{
    EffectContinuation, EffectFrame, EffectOp, EffectOptionChoicePurpose, ExecCtx,
    PendingEffectChoice, PlayerRef,
};
use crate::eternal_e5a_v1::E5aOpV1;
use crate::eternal_legacy_e7a_v1::{self, E7aOpV1};
use crate::eternal_legacy_e8a_v1::E8aOpV1;
use crate::eternal_lurrus_v1::{self, LurrusOpV1};
use crate::eternal_pauper_e8b_v1::{self, E8bOpV1};
use crate::eternal_vintage_e7b_v1::{dredge, minsc, E7bOpV1};
use crate::eternal_vintage_v1::{self, paradoxical_outcome_v1 as outcome};
use crate::event::CommittedEvent;
use crate::event_history_v1::EventKindV1;
use crate::ids::{ObjectId, PlayerId, StackItemId};
use crate::standard_cards_v1::StandardOpV1;
use crate::state::{
    AbilitySourceContractV4, GameState, ObjectLinkV4, StackItemKind, StackSourceContractV4,
    StackTargetContractV4, Target, Zone,
};
#[allow(unused_imports)] // Some deferring sites are feature-gated.
use crate::step_bound_v1::DeferCrossingV1 as _;
use crate::step_bound_v1::{BoundCrossedV1, ChargeV1};
use serde::{Deserialize, Serialize};

pub(crate) mod bonder;
pub(crate) mod denial;
pub(crate) mod echo;
pub(crate) mod fixed;
pub(crate) mod knowledge;
pub(crate) mod portent;
pub(crate) mod rooms;
pub(crate) mod row_hashes;
pub(crate) mod staged;
pub(crate) mod standstill;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
enum InstructionV1 {
    Frog,
    Plunder {
        normal: u8,
        from_graveyard: u8,
    },
    Tamiyo,
    TwinnedVision,
    EndstoneLand,
    KishlaSkimmer,
    ChandraEmblem,
    DiviningTop,
    OneRing,
    VeilOfSummer,
    DragonEngine,
    FlameOfAnor {
        draw: u8,
        artifact: Option<u8>,
        creature: Option<u8>,
        spec: TargetSpec,
    },
    Curie {
        combat_at: usize,
    },
    FixedRoot {
        player: PlayerRef,
        drawer: PlayerId,
        count: u32,
    },
    Minsc {
        sacrifice: usize,
    },
    Echo {
        shuffled_at: usize,
        drawer: PlayerId,
    },
    Room {
        kind: rooms::KindV1,
        entered_at: usize,
    },
    Bonder {
        resolution_at: usize,
        drawer: PlayerId,
    },
    Portent {
        queued_at: usize,
    },
    Standstill {
        triggered_at: usize,
        drawer: PlayerId,
    },
    JewelCombat,
    Outcome {
        returned_at: usize,
        count: u32,
    },
    Knowledge {
        paid_at: usize,
        second_at: Option<usize>,
    },
    Denial {
        begun_at: usize,
        drawer: PlayerId,
        count: u8,
    },
    StagedRootV1 {
        player: PlayerRef,
        drawer: PlayerId,
        count: u32,
    },
    LegacyCurie {
        fallback: u32,
    },
}

impl InstructionV1 {
    fn from_op(op: &EternalOpV1) -> Option<Self> {
        match op {
            EternalOpV1::P1bV1(crate::eternal_premodern_p1b_v1::P1bOpV1::StandstillBoundV1 {
                triggered_at,
                caster,
            }) => Some(Self::Standstill {
                triggered_at: *triggered_at,
                drawer: caster.opponent(),
            }),
            EternalOpV1::P1aV1(
                crate::eternal_premodern_p1a_v1::P1aOpV1::PortentUpkeepBoundV1 { queued_at },
            ) => Some(Self::Portent {
                queued_at: *queued_at,
            }),
            EternalOpV1::LurrusV1(LurrusOpV1::FrogDrawV1) => Some(Self::Frog),
            EternalOpV1::DrawCastFromGraveyardV1 {
                normal,
                from_graveyard,
            } => Some(Self::Plunder {
                normal: *normal,
                from_graveyard: *from_graveyard,
            }),
            EternalOpV1::DrawHalfLibraryThenNoMaximumHandSizeV1 => Some(Self::Tamiyo),
            EternalOpV1::E8bV1(E8bOpV1::TwinnedVisionV1) => Some(Self::TwinnedVision),
            EternalOpV1::E5aV1(E5aOpV1::EndstoneDrawV1) => Some(Self::EndstoneLand),
            EternalOpV1::E7bV1(E7bOpV1::DrawOneV1) => Some(Self::KishlaSkimmer),
            EternalOpV1::E8aV1(E8aOpV1::DrawOneV1) => Some(Self::ChandraEmblem),
            EternalOpV1::E5aV1(E5aOpV1::DrawThenSourceOnTopV1) => Some(Self::DiviningTop),
            EternalOpV1::BurdenCounterThenDrawV1 => Some(Self::OneRing),
            EternalOpV1::VeilOfSummerV1 => Some(Self::VeilOfSummer),
            EternalOpV1::E7aV1(E7aOpV1::DiscardHandThenDrawV1 { count: 3 }) => {
                Some(Self::DragonEngine)
            }
            EternalOpV1::LurrusV1(LurrusOpV1::FlameOfAnorV1 {
                draw: Some(draw),
                artifact,
                creature,
                spec,
            }) => Some(Self::FlameOfAnor {
                draw: *draw,
                artifact: *artifact,
                creature: *creature,
                spec: *spec,
            }),
            EternalOpV1::E7aV1(E7aOpV1::CurieDrawV1 { fallback }) => Some(Self::LegacyCurie {
                fallback: *fallback,
            }),
            EternalOpV1::E7aV1(E7aOpV1::CurieDrawBoundV1 { combat_at }) => Some(Self::Curie {
                combat_at: *combat_at,
            }),
            EternalOpV1::E7bV1(E7bOpV1::MinscDamageBoundV1 { sacrifice }) => Some(Self::Minsc {
                sacrifice: *sacrifice,
            }),
            EternalOpV1::RoomBoundV1 {
                dungeon,
                room,
                entered_at,
            } => {
                let kind = rooms::KindV1::from_room(*dungeon, *room)?;
                Some(Self::Room {
                    kind,
                    entered_at: *entered_at,
                })
            }
            _ => None,
        }
    }

    fn from_program(op: &EffectOp) -> Option<Self> {
        let EffectOp::StandardV1(StandardOpV1::EternalV1(op)) = op else {
            return None;
        };
        Self::from_op(op)
    }

    fn curie_combat(self, state: &GameState, source: SourceV1) -> Option<usize> {
        match (self, source) {
            (Self::LegacyCurie { .. }, SourceV1::Ability(source)) => {
                eternal_legacy_e7a_v1::curie::legacy_combat_at(state, source)
            }
            (Self::Curie { combat_at }, SourceV1::Ability(_)) => Some(combat_at),
            _ => None,
        }
    }

    fn count(self, state: &GameState, ctx: &ExecCtx) -> u32 {
        match self {
            Self::Frog
            | Self::EndstoneLand
            | Self::KishlaSkimmer
            | Self::ChandraEmblem
            | Self::DiviningTop => 1,
            Self::Plunder {
                normal,
                from_graveyard,
            } => graveyard_cast_count(state, ctx.source, normal, from_graveyard),
            Self::Tamiyo => half_library_count(state.players[ctx.controller.index()].library.len()),
            Self::TwinnedVision => {
                eternal_pauper_e8b_v1::twinned_vision_draw_count(state, ctx.source)
            }
            Self::OneRing => ctx
                .ability_source_contract
                .map_or(0, |source| super::e3::quote_ring_draw_count(state, source)),
            Self::VeilOfSummer => u32::from(
                super::e3::opponent_cast_blue_or_black_spell_this_turn(state, ctx.controller),
            ),
            Self::DragonEngine | Self::Standstill { .. } | Self::JewelCombat => 3,
            Self::FixedRoot { count, .. }
            | Self::Outcome { count, .. }
            | Self::StagedRootV1 { count, .. } => count,
            Self::Minsc { sacrifice } => minsc::count(state, ctx, sacrifice).unwrap_or(0),
            Self::Echo { .. } => 7,
            Self::Bonder { .. } | Self::Portent { .. } => 1,
            Self::Room { kind, .. } => kind.count(),
            Self::Denial { count, .. } => u32::from(count),
            Self::Knowledge { second_at, .. } => knowledge::count(state, second_at).unwrap_or(0),
            Self::LegacyCurie { fallback } => {
                eternal_legacy_e7a_v1::curie::legacy_draw_count(state, ctx, fallback)
            }
            Self::Curie { combat_at } => {
                eternal_legacy_e7a_v1::curie::draw_count(state, ctx, combat_at).unwrap_or(0)
            }
            Self::FlameOfAnor { draw, spec, .. } => {
                if eternal_lurrus_v1::flame_draw_target(state, ctx, draw, spec).is_some() {
                    2
                } else {
                    0
                }
            }
        }
    }

    fn draw_player(self, ctx: &ExecCtx) -> PlayerRef {
        match self {
            Self::FlameOfAnor { draw, .. } => PlayerRef::Target(draw),
            Self::FixedRoot { player, .. } | Self::StagedRootV1 { player, .. } => player,
            Self::JewelCombat => PlayerRef::Opponent,
            Self::Echo { drawer, .. }
            | Self::Bonder { drawer, .. }
            | Self::Standstill { drawer, .. }
            | Self::Denial { drawer, .. }
                if drawer != ctx.controller =>
            {
                PlayerRef::Opponent
            }
            _ => PlayerRef::Controller,
        }
    }

    fn drawer(self, ctx: &ExecCtx) -> Option<PlayerId> {
        match self {
            Self::FlameOfAnor { draw, .. } => match ctx.targets.get(usize::from(draw))? {
                Target::Player(player) => Some(*player),
                _ => None,
            },
            Self::FixedRoot { drawer, .. }
            | Self::StagedRootV1 { drawer, .. }
            | Self::Echo { drawer, .. }
            | Self::Bonder { drawer, .. }
            | Self::Standstill { drawer, .. }
            | Self::Denial { drawer, .. } => Some(drawer),
            Self::JewelCombat => Some(ctx.controller.opponent()),
            _ => Some(ctx.controller),
        }
    }

    fn program_path(self) -> &'static [u16] {
        match self {
            Self::DragonEngine => &[0],
            _ => &[],
        }
    }

    fn draw_path(self) -> &'static [u16] {
        match self {
            Self::DragonEngine => &[0, 0],
            _ => &[0],
        }
    }

    fn completion_path(self) -> &'static [u16] {
        match self {
            Self::DragonEngine => &[0, 1],
            _ => &[1],
        }
    }
}

pub(crate) fn recognizes(op: &EternalOpV1) -> bool {
    InstructionV1::from_op(op).is_some()
}

pub(crate) fn starting_draws(
    state: &GameState,
    program: &EffectOp,
    ctx: &ExecCtx,
) -> Option<(PlayerId, u32)> {
    let instruction = InstructionV1::from_program(program)?;
    Some((instruction.drawer(ctx)?, instruction.count(state, ctx)))
}

pub(crate) fn graveyard_cast_count(
    state: &GameState,
    source: ObjectId,
    normal: u8,
    from_graveyard: u8,
) -> u32 {
    let from_graveyard_cast = state.objects.try_get(source).is_some_and(|source| {
        source.zone == Zone::Stack
            && source
                .v4
                .spell_cast_origin
                .is_some_and(|origin| origin.origin_zone == Zone::Graveyard)
    });
    u32::from(if from_graveyard_cast {
        from_graveyard
    } else {
        normal
    })
}

pub(crate) fn half_library_count(library_len: usize) -> u32 {
    u32::try_from(library_len.div_ceil(2)).unwrap_or(u32::MAX)
}

pub(crate) fn draw_won_game(state: &GameState, player: PlayerId) -> bool {
    let opponent = player.opponent();
    state.players[opponent.index()].has_lost
        && !crate::game_outcome_protection_v1::cannot_lose(state, opponent)
}

/// Whether the resolving program stops because a player has won the game
/// during it (Jace, Wielder of Mysteries replacing a draw): the game ends at
/// once (104.1, 104.2a), so nothing else in the program happens. A player
/// who can't lose keeps the program running. An owned draw instruction in
/// progress stops itself through its own journal. Eternal builds only, so
/// the other catalogs' resolutions are unchanged.
pub(crate) fn program_stops_after_win(state: &GameState) -> bool {
    cfg!(feature = "eternal-fixtures")
        && state.eternal_owned_draw_progress_v1.is_none()
        && [PlayerId::P0, PlayerId::P1]
            .into_iter()
            .any(|player| draw_won_game(state, player))
}

/// Draws with no pending replacement choice. A Jace win ends the game
/// immediately, before another attempt or a following instruction.
pub(crate) fn draw_uninterrupted(state: &mut GameState, player: PlayerId, count: u32) -> bool {
    crate::event::draw_instruction(state, player, count)
}

pub(crate) fn remove_maximum_hand_size(state: &mut GameState, player: PlayerId) {
    state
        .eternal_v1
        .get_or_insert_with(Default::default)
        .no_maximum_hand_size[player.index()] = true;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
enum SourceV1 {
    Spell(StackSourceContractV4),
    Ability(AbilitySourceContractV4),
    FlameOfAnor {
        spell: StackSourceContractV4,
        drawer: PlayerId,
        other_target: Option<StackTargetContractV4>,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ProgressV1 {
    started_at: usize,
    completed: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StartedV1 {
    item: StackItemId,
    source: SourceV1,
    controller: PlayerId,
    instruction: InstructionV1,
    total: u32,
    initial_library_len: Option<usize>,
}

/// Native resolution evidence. A completed attempt can produce no Draw or
/// Treasure event because replacement can prevent both.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub enum JournalV1 {
    Started(StartedV1),
    Completed {
        started_at: usize,
        ordinal: u32,
    },
    CurieCombat {
        combat_at: usize,
        source: AbilitySourceContractV4,
    },
    CurieDeparture {
        at: usize,
        source: AbilitySourceContractV4,
        power: u32,
    },
    CurieDrawCount {
        item: StackItemId,
        combat_at: usize,
        count: u32,
    },
    /// The native start of the same instruction, with its one-time Riddler
    /// expansion separate from the base count authenticated by the source.
    StartedWithRiddlerV1 {
        started: StartedV1,
        extra: u32,
    },
    MinscSacrifice(minsc::SacrificeV1),
    MinscTarget(minsc::PublicationV1),
    MinscDamageCompleted {
        item: StackItemId,
        published_at: usize,
    },
    MinscDeparture {
        at: usize,
        departure: minsc::DepartureV1,
    },
    EchoShuffledV1 {
        item: StackItemId,
        source: StackSourceContractV4,
        first: PlayerId,
        shuffles: [usize; 2],
        first_extra: u32,
    },
    EchoShuffleCommittedV1 {
        item: StackItemId,
        commit: echo::ShuffleCommitV1,
    },
    DungeonRoomV1(super::e3::dungeons::occurrences::RoomJournalV1),
    RoomDrawRevealedV1 {
        item: StackItemId,
        draw_at: usize,
        card: crate::effect::EffectObjectBinding,
        card_def: u16,
    },
    RoomDrawFinishedV1 {
        item: StackItemId,
        started_at: usize,
        draws_end: usize,
    },
    RoomDrawAnsweredV1 {
        item: StackItemId,
        finished_at: usize,
        selected: Option<crate::effect::EffectObjectBinding>,
    },
    BonderPaidV1(bonder::PaidV1),
    BonderResolutionV1 {
        item: StackItemId,
        paid_at: usize,
        first: PlayerId,
        eligible: [bool; 2],
        first_extra: u32,
    },
    PortentV1(portent::JournalV1),
    StandstillV1(standstill::JournalV1),
    OutcomeReturnedV1 {
        item: StackItemId,
        start: usize,
    },
    FullTextDeparture {
        at: usize,
        departure: crate::full_text_v1::DepartureV1,
    },
    KnowledgeV1(knowledge::JournalV1),
    DenialV1(denial::JournalV1),
    /// The turn-based draw attempt that drew the first Miracle, and how
    /// many attempts the original instruction still owes (possibly zero).
    DrawStepMiracleV1 {
        player: PlayerId,
        draw_at: usize,
        remaining: u32,
    },
    DrawStepMiracleResumedV1 {
        player: PlayerId,
        draw_at: usize,
    },
    /// The generated draw count and its definition path before replacements begin.
    StartedLeafV1 {
        started: StartedV1,
        extra: u32,
        path: Vec<u16>,
    },
    /// The committed discard or destruction batch immediately before a generated draw.
    DrawInputBatchV1 {
        item: StackItemId,
        path: Vec<u16>,
        objects: Vec<crate::ids::ObjectId>,
    },
    /// A non-native attempt at this site, recorded before applying its replacement.
    DrawAttemptV1 {
        item: StackItemId,
        path: Vec<u16>,
    },
    /// Entry into a generated draw (including its actual choice branch).
    GeneratedDrawV1 {
        item: StackItemId,
        path: Vec<u16>,
    },
    /// The drawer and count a resolving Standard leaf fixed before staging
    /// its draw: Shanna's completed payment, Braided Quipu's artifact count,
    /// Kaito's met condition, or the controller of Ertai's target saved
    /// before it was countered or destroyed.
    StandardStagedDrawV1 {
        item: StackItemId,
        path: Vec<u16>,
        drawer: PlayerId,
        count: u32,
    },
}

impl JournalV1 {
    fn start(&self) -> Option<(StartedV1, u32)> {
        match *self {
            Self::Started(started)
                if matches!(
                    started.instruction,
                    InstructionV1::FixedRoot { .. } | InstructionV1::StagedRootV1 { .. }
                ) =>
            {
                None
            }
            Self::Started(started) => Some((started, started.total)),
            Self::StartedLeafV1 { started, .. }
                if !matches!(started.instruction, InstructionV1::StagedRootV1 { .. }) =>
            {
                None
            }
            Self::StartedLeafV1 { started, extra, .. }
            | Self::StartedWithRiddlerV1 { started, extra }
                if started.total != 0 && extra != 0 =>
            {
                Some((started, started.total.checked_add(extra)?))
            }
            _ => None,
        }
    }

    fn started_item(&self) -> Option<StackItemId> {
        match *self {
            Self::Started(started)
            | Self::StartedWithRiddlerV1 { started, .. }
            | Self::StartedLeafV1 { started, .. } => Some(started.item),
            Self::CurieDrawCount { item, .. }
            | Self::MinscDamageCompleted { item, .. }
            | Self::EchoShuffledV1 { item, .. }
            | Self::EchoShuffleCommittedV1 { item, .. }
            | Self::BonderResolutionV1 { item, .. }
            | Self::OutcomeReturnedV1 { item, .. } => Some(item),
            _ => self.room_tail_item(),
        }
    }

    fn room_tail_item(&self) -> Option<StackItemId> {
        match *self {
            Self::RoomDrawRevealedV1 { item, .. }
            | Self::RoomDrawFinishedV1 { item, .. }
            | Self::RoomDrawAnsweredV1 { item, .. } => Some(item),
            _ => None,
        }
    }
}

pub(crate) fn record(state: &mut GameState, journal: JournalV1) {
    try_record(state, journal).defer_crossing_v1();
}

pub(crate) fn try_record(
    state: &mut GameState,
    journal: JournalV1,
) -> crate::step_bound_v1::ChargeV1 {
    crate::step_bound_v1::crossed_v1(state)?;
    state
        .engine
        .event_history
        .push(CommittedEvent::EternalOwnedDrawV1 {
            journal: Box::new(journal),
        })
}

/// A suspended draw checks its start row against the resolving item again
/// after import. Only that row and its source share the live reference. A
/// second target of Flame of Anor is not the source.
pub(crate) fn active_draw_source(state: &GameState) -> Option<(usize, ObjectId)> {
    let pending = state.engine.pending_effect.as_ref()?;
    let (active, started, _) = progress(state, pending)?;
    let source = match started.source {
        SourceV1::Spell(spell) | SourceV1::FlameOfAnor { spell, .. } => spell.source,
        SourceV1::Ability(ability) => ability.source,
    };
    Some((active.started_at, source))
}

pub(crate) fn has_started(state: &GameState, item: StackItemId) -> bool {
    state
        .engine
        .event_history
        .scan_for_v1(&[EventKindV1::EternalOwnedDrawV1])
        .iter()
        .any(|event| {
            matches!(event, CommittedEvent::EternalOwnedDrawV1 { journal }
            if journal.started_item() == Some(item))
        })
}

fn selected(state: &GameState, pending: &EffectContinuation) -> Option<(InstructionV1, SourceV1)> {
    let item = &pending.resolving_item;
    if let Some(inline) = &item.inline_effect {
        if *inline == eternal_vintage_v1::coveted_jewel_changes_hands() {
            let source = item.v4.ability_source_contract?;
            return (!item.is_copy
                && item.kind == StackItemKind::TriggeredAbility
                && source.source == item.source
                && source.controller == item.controller
                && source.zone == Zone::Battlefield
                && CARD_DEFS.get(usize::from(source.card_def))?.object_name == "Coveted Jewel")
                .then_some((InstructionV1::JewelCombat, SourceV1::Ability(source)));
        }
        let instruction = match inline {
            EffectOp::Choice { .. } => InstructionV1::DragonEngine,
            _ => InstructionV1::from_program(inline)?,
        };
        if let InstructionV1::Portent { queued_at } = instruction {
            return portent::selected_draw(state, pending, queued_at)
                .then_some((instruction, SourceV1::Spell(item.v4.source_contract?)));
        }
        if let InstructionV1::Standstill {
            triggered_at,
            drawer,
        } = instruction
        {
            return standstill::selected(state, pending, triggered_at, drawer).then_some((
                instruction,
                SourceV1::Ability(item.v4.ability_source_contract?),
            ));
        }
        let source = item.v4.ability_source_contract?;
        if source.source != item.source
            || source.controller != item.controller
            || source.zone != Zone::Battlefield
        {
            return None;
        }
        let name = CARD_DEFS.get(usize::from(source.card_def))?.object_name;
        let authorized = match (instruction, item.kind, name) {
            (InstructionV1::Frog, StackItemKind::TriggeredAbility, "Psychic Frog")
            | (InstructionV1::EndstoneLand, StackItemKind::TriggeredAbility, "The Endstone") => {
                true
            }
            (
                InstructionV1::Tamiyo,
                StackItemKind::ActivatedAbility,
                "Tamiyo, Inquisitive Student",
            ) => item.v4.activated_ability_index == Some(2),
            (
                InstructionV1::DiviningTop,
                StackItemKind::ActivatedAbility,
                "Sensei's Divining Top",
            ) => item.v4.activated_ability_index == Some(1),
            (InstructionV1::OneRing, StackItemKind::ActivatedAbility, "The One Ring") => {
                item.v4.activated_ability_index == Some(0)
            }
            (
                InstructionV1::DragonEngine,
                StackItemKind::TriggeredAbility,
                "Phyrexian Dragon Engine",
            ) => {
                source.owner == source.controller
                    && source.zone_change_count > 0
                    && *inline == eternal_legacy_e7a_v1::dragon_engine_rummage()
            }
            (InstructionV1::KishlaSkimmer, StackItemKind::TriggeredAbility, "Kishla Skimmer") => {
                let source_link = ObjectLinkV4 {
                    object: source.source,
                    zone_change_count: source.zone_change_count,
                };
                state.eternal_v1.as_ref().is_some_and(|eternal| {
                    eternal.e7b.skimmer_uses.iter().any(|(used, turn)| {
                        *used == source_link
                            && turn.player == source.controller
                            && turn.turn == state.turn_key_v1()
                            && turn.active == state.active_player
                    })
                })
            }
            (
                InstructionV1::ChandraEmblem,
                StackItemKind::TriggeredAbility,
                "Chandra, Chill of Compliance",
            ) => state.eternal_v1.as_ref().is_some_and(|eternal| {
                eternal
                    .e8a
                    .chandra_emblems
                    .contains(&(item.controller, source))
            }),
            // Released triggers carry the captured ability source even when Curie
            // copied another creature. They predate the CurieCombat receipt.
            (InstructionV1::LegacyCurie { .. }, StackItemKind::TriggeredAbility, _) => {
                eternal_legacy_e7a_v1::curie::legacy_combat_at(state, source).is_some()
            }
            (InstructionV1::Curie { combat_at }, StackItemKind::TriggeredAbility, _) => {
                eternal_legacy_e7a_v1::curie::combat_source(state, combat_at) == Some(source)
            }
            (InstructionV1::Minsc { sacrifice }, StackItemKind::TriggeredAbility, _) => {
                minsc::owns(state, item, sacrifice)
            }
            (InstructionV1::Room { .. }, StackItemKind::TriggeredAbility, _) => {
                rooms::owns(state, item)
            }
            _ => false,
        };
        return authorized.then_some((instruction, SourceV1::Ability(source)));
    }
    if item.kind != StackItemKind::Spell {
        return None;
    }
    let source = item.v4.source_contract?;
    let def = CARD_DEFS.get(usize::from(source.card_def))?;
    if !matches!(
        def.object_name,
        "Plunder the Trollshaws" | "Twinned Vision" | "Veil of Summer" | "Flame of Anor"
    ) {
        return None;
    }
    state.objects.try_get(item.source)?;
    if source.zone != Zone::Stack
        || StackSourceContractV4::capture(state, item.source, source.cast_method) != source
    {
        return None;
    }
    let instruction = InstructionV1::from_program(&def.printed_mode_effect(item.mode_chosen)?)?;
    match (instruction, def.object_name) {
        (InstructionV1::Plunder { .. }, "Plunder the Trollshaws")
        | (InstructionV1::TwinnedVision, "Twinned Vision")
        | (InstructionV1::VeilOfSummer, "Veil of Summer") => {
            Some((instruction, SourceV1::Spell(source)))
        }
        (InstructionV1::FlameOfAnor { .. }, "Flame of Anor") => {
            // Every draw-bearing printed mode targets its drawer first.
            // Player targets have no generic Targeted event, so freeze the
            // full original target contracts in this native start receipt.
            let (drawer, other_target) = match item.v4.target_contracts.as_slice() {
                [StackTargetContractV4::Player(drawer)] => (*drawer, None),
                [StackTargetContractV4::Player(drawer), other @ StackTargetContractV4::Object { .. }] => {
                    (*drawer, Some(*other))
                }
                _ => return None,
            };
            Some((
                instruction,
                SourceV1::FlameOfAnor {
                    spell: source,
                    drawer,
                    other_target,
                },
            ))
        }
        _ => None,
    }
}

fn completion(instruction: InstructionV1, ordinal: u32) -> EffectFrame {
    EffectFrame::Program {
        op: super::eternal(EternalOpV1::OwnedDrawCompletedV1 { ordinal }),
        path: instruction.completion_path().to_vec(),
    }
}

fn stage(pending: &mut EffectContinuation, instruction: InstructionV1, ordinal: u32) {
    pending.frames.push(completion(instruction, ordinal));
    pending.frames.push(EffectFrame::Program {
        op: EffectOp::DrawCards {
            player: instruction.draw_player(&pending.ctx),
            count: 1,
        },
        path: instruction.draw_path().to_vec(),
    });
}

pub(crate) fn begin_jewel_combat(
    state: &mut GameState,
    pending: &mut EffectContinuation,
) -> Result<(), String> {
    crate::step_bound_v1::crossed_native_v1(state)?;
    let Some((InstructionV1::JewelCombat, source)) = selected(state, pending) else {
        return Err("Coveted Jewel lost its original combat trigger".into());
    };
    require_new_instruction(state, pending)?;
    let drawer = pending.ctx.controller.opponent();
    let count = InstructionV1::JewelCombat.count(state, &pending.ctx);
    if dredge::owned_draw_needs_stage(state, drawer, count) {
        let extra = crate::event::draw_instruction_extra(state, drawer, count);
        start_instruction(
            state,
            pending,
            InstructionV1::JewelCombat,
            source,
            count,
            extra,
        )
        .map_err(crate::step_bound_v1::BoundCrossedV1::into_native_v1)?;
    } else if draw_uninterrupted(state, drawer, count) {
        eternal_vintage_v1::finish_coveted_jewel_transfer(&pending.ctx, state);
    }
    Ok(())
}

pub(crate) fn require_new_instruction(
    state: &GameState,
    pending: &EffectContinuation,
) -> Result<(), String> {
    if state.eternal_owned_draw_progress_v1.is_some()
        || has_started(state, pending.resolving_item.v4.stack_item_id)
    {
        return Err("Eternal draw already started its original instruction".into());
    }
    Ok(())
}

pub(crate) fn begin_outcome(
    state: &mut GameState,
    pending: &mut EffectContinuation,
    source: StackSourceContractV4,
    returned_from: usize,
    count: u32,
) -> Result<(), String> {
    crate::step_bound_v1::crossed_native_v1(state)?;
    let drawer = pending.ctx.controller;
    if !dredge::owned_draw_needs_stage(state, drawer, count) {
        draw_uninterrupted(state, drawer, count);
        return crate::step_bound_v1::crossed_native_v1(state);
    }
    let returned_at = state.engine.event_history.len();
    try_record(
        state,
        JournalV1::OutcomeReturnedV1 {
            item: pending.resolving_item.v4.stack_item_id,
            start: returned_from,
        },
    )
    .map_err(|crossed| crate::step_bound_v1::StopV1::Crossed(crossed).into_native_v1())?;
    let extra = crate::event::draw_instruction_extra(state, drawer, count);
    start_instruction(
        state,
        pending,
        InstructionV1::Outcome { returned_at, count },
        SourceV1::Spell(source),
        count,
        extra,
    )
    .map_err(crate::step_bound_v1::BoundCrossedV1::into_native_v1)
}

pub(crate) fn begin(
    state: &mut GameState,
    pending: &mut EffectContinuation,
    op: &EternalOpV1,
    path: &[u16],
) -> Result<(), String> {
    crate::step_bound_v1::crossed_native_v1(state)?;
    let (instruction, source) =
        selected(state, pending).ok_or("Eternal draw lost its original source")?;
    if InstructionV1::from_op(op) != Some(instruction)
        || path != instruction.program_path()
        || !pending.frames.is_empty()
        || state.eternal_owned_draw_progress_v1.is_some()
        || has_started(state, pending.resolving_item.v4.stack_item_id)
        || matches!(instruction, InstructionV1::Portent { .. })
            && state
                .stack
                .iter()
                .any(|row| row.v4.stack_item_id == pending.resolving_item.v4.stack_item_id)
    {
        return Err("Eternal draw lost its original instruction".into());
    }
    if let InstructionV1::Standstill { triggered_at, .. } = instruction {
        if !standstill::sacrifice_once(state, pending, triggered_at)? {
            return Ok(());
        }
    }
    if instruction == InstructionV1::DragonEngine {
        let player = pending.ctx.controller;
        eternal_legacy_e7a_v1::discard_controller_hand(state, player);
        crate::step_bound_v1::crossed_native_v1(state)?;
        if state.engine.halted.is_some() {
            return Err("Dragon Engine could not complete its discard".into());
        }
        #[cfg(test)]
        crate::step_bound_v1::late_writes_v1::note_if_crossed(state, "Dragon Engine dredge scan");
        let count = instruction.count(state, &pending.ctx);
        if !dredge::owned_draw_needs_stage(state, player, count) {
            draw_uninterrupted(state, player, count);
            return Ok(());
        }
    }
    let total = match (instruction, source) {
        (InstructionV1::OneRing, SourceV1::Ability(source)) => {
            super::e3::begin_ring_draws(state, source)
        }
        (InstructionV1::Curie { combat_at }, SourceV1::Ability(_)) => {
            eternal_legacy_e7a_v1::curie::draw_count(state, &pending.ctx, combat_at)
                .ok_or("Curie draw lost its original source base power")?
        }
        (InstructionV1::Minsc { sacrifice }, SourceV1::Ability(_)) => {
            let Some(total) = minsc::damage_once(state, pending, sacrifice)? else {
                return Ok(());
            };
            total
        }
        _ => instruction.count(state, &pending.ctx),
    };
    crate::step_bound_v1::crossed_native_v1(state)?;
    if total == 0 {
        return finish_instruction(state, pending, instruction)
            .map_err(BoundCrossedV1::into_native_v1);
    }
    // Freeze Curie's base power before a draw or dredge can change it.
    if let Some(combat_at) = instruction.curie_combat(state, source) {
        try_record(
            state,
            JournalV1::CurieDrawCount {
                item: pending.resolving_item.v4.stack_item_id,
                combat_at,
                count: total,
            },
        )
        .map_err(|crossed| crate::step_bound_v1::StopV1::Crossed(crossed).into_native_v1())?;
    }
    let drawer = instruction
        .drawer(&pending.ctx)
        .ok_or("Eternal draw lost its original drawer")?;
    let extra = crate::event::draw_instruction_extra(state, drawer, total);
    start_instruction(state, pending, instruction, source, total, extra)
        .map_err(crate::step_bound_v1::BoundCrossedV1::into_native_v1)
}

fn start_instruction(
    state: &mut GameState,
    pending: &mut EffectContinuation,
    instruction: InstructionV1,
    source: SourceV1,
    total: u32,
    extra: u32,
) -> crate::step_bound_v1::ChargeV1 {
    start_with(state, pending, instruction, source, total, |started| {
        if extra == 0 {
            JournalV1::Started(started)
        } else {
            JournalV1::StartedWithRiddlerV1 { started, extra }
        }
    })
}

fn start_with(
    state: &mut GameState,
    pending: &mut EffectContinuation,
    instruction: InstructionV1,
    source: SourceV1,
    total: u32,
    journal: impl FnOnce(StartedV1) -> JournalV1,
) -> crate::step_bound_v1::ChargeV1 {
    crate::step_bound_v1::crossed_v1(state)?;
    let started_at = state.engine.event_history.len();
    let started = StartedV1 {
        item: pending.resolving_item.v4.stack_item_id,
        source,
        controller: pending.ctx.controller,
        instruction,
        total,
        initial_library_len: (instruction == InstructionV1::Tamiyo)
            .then_some(state.players[pending.ctx.controller.index()].library.len()),
    };
    try_record(state, journal(started))?;
    state.eternal_owned_draw_progress_v1 = Some(ProgressV1 {
        started_at,
        completed: 0,
    });
    stage(pending, instruction, 0);
    Ok(())
}

fn progress(
    state: &GameState,
    pending: &EffectContinuation,
) -> Option<(ProgressV1, StartedV1, u32)> {
    let progress = state.eternal_owned_draw_progress_v1?;
    let CommittedEvent::EternalOwnedDrawV1 { journal } =
        state.engine.event_history.get(progress.started_at)?
    else {
        return None;
    };
    let (started, attempts) = journal.start()?;
    let actual = match started.instruction {
        InstructionV1::FixedRoot { .. } => fixed::selected(state, pending),
        InstructionV1::StagedRootV1 { .. } => match journal.as_ref() {
            JournalV1::StartedLeafV1 { path, .. } => {
                staged::leaf(state, pending, path, progress.started_at)
                    .map(|(instruction, source, _)| (instruction, source))
            }
            _ => staged::selected(state, pending),
        },
        InstructionV1::Outcome { .. } => outcome::spell_source(state, pending)
            .map(|source| (started.instruction, SourceV1::Spell(source))),
        InstructionV1::Denial { .. } => {
            denial::matches_start(state, pending, started, progress.started_at)
                .then_some((started.instruction, started.source))
        }
        InstructionV1::Knowledge { .. } => {
            knowledge::matches_start(state, pending, started, progress.started_at)
                .then_some((started.instruction, started.source))
        }
        InstructionV1::Bonder { .. } => {
            bonder::matches_start(state, pending, started, progress.started_at)
                .then_some((started.instruction, started.source))
        }
        InstructionV1::Echo { .. } => {
            echo::matches_start(state, pending, started, progress.started_at)
                .then_some((started.instruction, started.source))
        }
        _ => selected(state, pending),
    };
    if let InstructionV1::Minsc { sacrifice } = started.instruction {
        if !minsc::completed_damage(
            state,
            &pending.resolving_item,
            sacrifice,
            progress.started_at,
        ) {
            return None;
        }
    }
    (Some((started.instruction, started.source)) == actual
        && started.item == pending.resolving_item.v4.stack_item_id
        && started.controller == pending.ctx.controller
        && progress.completed < attempts)
        .then_some((progress, started, attempts))
}

pub(crate) fn completion_matches(
    state: &GameState,
    pending: &EffectContinuation,
    ordinal: u32,
    path: &[u16],
) -> bool {
    progress(state, pending).is_some_and(|(progress, started, _)| {
        ordinal == progress.completed && path == started.instruction.completion_path()
    })
}

pub(crate) fn complete(
    state: &mut GameState,
    pending: &mut EffectContinuation,
    ordinal: u32,
    path: &[u16],
) -> Result<(), String> {
    crate::step_bound_v1::crossed_native_v1(state)?;
    let (progress, started, attempts) =
        progress(state, pending).ok_or("Eternal draw lost its native start")?;
    if ordinal != progress.completed
        || path != started.instruction.completion_path()
        || !draw_tail_matches(state, pending, started.instruction, &pending.frames)
    {
        return Err("Eternal draw completed the wrong attempt".into());
    }
    let drawer = started
        .instruction
        .drawer(&pending.ctx)
        .ok_or("Eternal draw lost its original drawer")?;
    let completed = ordinal + 1;
    try_record(
        state,
        JournalV1::Completed {
            started_at: progress.started_at,
            ordinal,
        },
    )
    .map_err(crate::step_bound_v1::BoundCrossedV1::into_native_v1)?;
    let terminal = draw_won_game(state, drawer);
    if terminal || completed == attempts {
        state.eternal_owned_draw_progress_v1 = None;
        if terminal {
            pending.frames.clear();
        } else {
            match started.instruction {
                InstructionV1::Knowledge {
                    paid_at,
                    second_at: None,
                } => {
                    knowledge::finish_first(
                        state,
                        pending,
                        paid_at,
                        progress.started_at,
                        started.source,
                    )?;
                }
                InstructionV1::Bonder {
                    resolution_at,
                    drawer,
                } => {
                    bonder::finish_leg(state, pending, resolution_at, drawer, started.source)?;
                }
                InstructionV1::Echo {
                    shuffled_at,
                    drawer,
                } if drawer == state.active_player => {
                    echo::start_draws(
                        state,
                        pending,
                        shuffled_at,
                        drawer.opponent(),
                        started.source,
                    )
                    .map_err(crate::step_bound_v1::BoundCrossedV1::into_native_v1)?;
                }
                InstructionV1::Room {
                    kind: rooms::KindV1::MadWizard,
                    ..
                } => {
                    rooms::finish(state, pending, progress.started_at)?;
                }
                _ => finish_instruction(state, pending, started.instruction)
                    .map_err(BoundCrossedV1::into_native_v1)?,
            }
        }
    } else {
        state
            .eternal_owned_draw_progress_v1
            .as_mut()
            .unwrap()
            .completed = completed;
        stage(pending, started.instruction, completed);
    }
    Ok(())
}

fn finish_instruction(
    state: &mut GameState,
    pending: &EffectContinuation,
    instruction: InstructionV1,
) -> ChargeV1 {
    match instruction {
        InstructionV1::Tamiyo => remove_maximum_hand_size(state, pending.ctx.controller),
        InstructionV1::DiviningTop => {
            crate::eternal_e5a_v1::put_draw_source_on_top(&pending.ctx, state);
        }
        InstructionV1::VeilOfSummer => {
            super::e3::apply_veil_protection(state, pending.ctx.controller)
        }
        InstructionV1::JewelCombat => {
            eternal_vintage_v1::finish_coveted_jewel_transfer(&pending.ctx, state);
        }
        InstructionV1::FlameOfAnor {
            artifact,
            creature,
            spec,
            ..
        } => {
            eternal_lurrus_v1::finish_flame_of_anor(state, &pending.ctx, artifact, creature, spec)?
        }
        _ => {}
    }
    Ok(())
}

pub(crate) fn initial_library_len(
    state: &GameState,
    player: PlayerId,
    start: usize,
) -> Option<usize> {
    let current = state.players[player.index()].library.len();
    state
        .engine
        .event_history
        .get(start..)?
        .iter()
        .rev()
        .try_fold(current, |len, event| match event {
            CommittedEvent::Draw {
                player: drawer,
                object: Some(_),
            } if *drawer == player => len.checked_add(1),
            CommittedEvent::ZoneChange {
                object, from, to, ..
            } if from != to
                && (*from == Zone::Library || *to == Zone::Library)
                && state
                    .objects
                    .try_get(*object)
                    .is_some_and(|card| card.owner == player) =>
            {
                if *from == Zone::Library {
                    len.checked_add(1)
                } else {
                    len.checked_sub(1)
                }
            }
            _ => Some(len),
        })
}

// The native individual replacements move cards from library or graveyard,
// or create Treasure. Triggered abilities wait until this instruction ends.
pub(crate) fn initial_hand_len(state: &GameState, player: PlayerId, start: usize) -> Option<usize> {
    state
        .engine
        .event_history
        .get(start..)?
        .iter()
        .rev()
        .try_fold(
            state.players[player.index()].hand.len(),
            |len, event| match event {
                CommittedEvent::Draw {
                    player: drawer,
                    object: Some(_),
                } if *drawer == player => len.checked_sub(1),
                CommittedEvent::ZoneChange {
                    object, from, to, ..
                } if from != to
                    && (*from == Zone::Hand || *to == Zone::Hand)
                    && state
                        .objects
                        .try_get(*object)
                        .is_some_and(|card| card.owner == player) =>
                {
                    if *to == Zone::Hand {
                        len.checked_sub(1)
                    } else {
                        len.checked_add(1)
                    }
                }
                _ => Some(len),
            },
        )
}

fn validate_native_progress(
    state: &GameState,
    pending: &EffectContinuation,
    progress: ProgressV1,
    started: StartedV1,
    attempts: u32,
) -> Result<(), String> {
    let ctx = &pending.ctx;
    if matches!(
        started.instruction,
        InstructionV1::Room {
            kind: rooms::KindV1::MadWizard,
            ..
        }
    ) && rooms::tail_started(state, started.item)
    {
        return Err("Mad Wizard cannot resume drawing after its cast stage".into());
    }
    let tail = progress.started_at + 1;
    let total = match (started.instruction, started.initial_library_len) {
        (InstructionV1::Tamiyo, Some(library_len))
            if initial_library_len(state, started.controller, tail) == Some(library_len) =>
        {
            Some(half_library_count(library_len))
        }
        (InstructionV1::Tamiyo, _) | (_, Some(_)) => None,
        (InstructionV1::OneRing, None) => match started.source {
            SourceV1::Ability(source) => Some(super::e3::ring_burden_count(state, source)),
            SourceV1::Spell(_) | SourceV1::FlameOfAnor { .. } => None,
        },
        (instruction @ (InstructionV1::LegacyCurie { .. } | InstructionV1::Curie { .. }), None) => {
            let SourceV1::Ability(source) = started.source else {
                return Err("Curie draw lost its original ability source".into());
            };
            let count_at = progress
                .started_at
                .checked_sub(1)
                .ok_or("Curie draw lost its native count capture")?;
            match state.engine.event_history.get(count_at) {
                Some(CommittedEvent::EternalOwnedDrawV1 { journal }) => match **journal {
                    JournalV1::CurieDrawCount {
                        item,
                        combat_at: original,
                        count,
                    } if item == started.item
                        && instruction.curie_combat(state, started.source) == Some(original) =>
                    {
                        if let InstructionV1::LegacyCurie { .. } = instruction {
                            // With no departure journal the released trigger carries
                            // its own fallback. The count receipt freezes live power.
                            Some(count)
                        } else {
                            match eternal_legacy_e7a_v1::curie::departed_count_before(
                                state, original, source, count_at,
                            ) {
                                Some(None) => Some(count),
                                Some(Some(power)) if power == count => Some(count),
                                _ => None,
                            }
                        }
                    }
                    _ => None,
                },
                _ => None,
            }
        }
        (InstructionV1::Outcome { returned_at, count }, None)
            if returned_at.checked_add(1) == Some(progress.started_at) =>
        {
            outcome::native_return_count(state, ctx, started.item, returned_at)
                .filter(|actual| *actual == count)
        }
        (InstructionV1::Outcome { .. }, None) => None,
        (instruction, None) => Some(instruction.count(state, ctx)),
    };
    if total != Some(started.total) {
        return Err("Eternal draw changed its original count".into());
    }
    let activated = matches!(started.instruction, InstructionV1::FixedRoot { .. })
        && pending.resolving_item.kind == StackItemKind::ActivatedAbility;
    let reconstruct_starting_hand = match started.instruction {
        InstructionV1::JewelCombat
        | InstructionV1::Outcome { .. }
        | InstructionV1::StagedRootV1 { .. } => true,
        InstructionV1::FixedRoot { player, count, .. } => {
            activated || eternal_vintage_v1::is_coveted_jewel_entry_draw(ctx, player, count)
        }
        _ => false,
    };
    if progress.completed == 0 || reconstruct_starting_hand {
        let drawer = started
            .instruction
            .drawer(ctx)
            .ok_or("Eternal draw lost its original drawer")?;
        let hand_len = if reconstruct_starting_hand {
            initial_hand_len(state, drawer, tail)
                .ok_or("Eternal draw lost its original hand size")?
        } else {
            state.players[drawer.index()].hand.len()
        };
        let extra = crate::event::draw_instruction_extra_at_hand_size(
            state,
            drawer,
            started.total,
            hand_len,
        );
        if attempts - started.total != extra {
            return Err("Eternal draw changed its original Riddler adjustment".into());
        }
        // Each attempt puts at most one card into the drawer's hand.
        let gained = state.players[drawer.index()]
            .hand
            .len()
            .saturating_sub(hand_len);
        if activated && gained > progress.completed as usize {
            return Err("Eternal draw lost a completed attempt".into());
        }
    }
    let completed = completed_attempts(&state.engine.event_history[tail..], progress.started_at);
    if completed != Some(progress.completed) {
        return Err("Eternal draw changed its native completed attempts".into());
    }
    Ok(())
}

fn completed_attempts(events: &[CommittedEvent], start: usize) -> Option<u32> {
    events
        .iter()
        .filter_map(|event| match event {
            CommittedEvent::EternalOwnedDrawV1 { journal } => match **journal {
                JournalV1::Completed {
                    started_at,
                    ordinal,
                } if started_at == start => Some(ordinal),
                _ => None,
            },
            _ => None,
        })
        .try_fold(0u32, |count, ordinal| {
            if count == ordinal {
                count.checked_add(1)
            } else {
                None
            }
        })
}

fn draw_tail_matches(
    state: &GameState,
    pending: &EffectContinuation,
    instruction: InstructionV1,
    tail: &[EffectFrame],
) -> bool {
    if matches!(instruction, InstructionV1::StagedRootV1 { .. }) {
        if let Some(progress) = state.eternal_owned_draw_progress_v1 {
            if let Some(CommittedEvent::EternalOwnedDrawV1 { journal }) =
                state.engine.event_history.get(progress.started_at)
            {
                if let JournalV1::StartedLeafV1 { path, .. } = journal.as_ref() {
                    return staged::leaf(state, pending, path, progress.started_at)
                        .is_some_and(|(_, _, expected)| tail == expected);
                }
            }
        }
        crate::effect::occult_draw_root(state, pending)
            .is_some_and(|(_, _, expected)| tail == expected)
    } else {
        tail.is_empty()
    }
}

pub(crate) fn draw_stage_matches(
    state: &GameState,
    pending: &EffectContinuation,
    drawer: PlayerId,
    path: &[u16],
    remaining: &[EffectFrame],
) -> bool {
    progress(state, pending).is_some_and(|(progress, started, _)| {
        Some(drawer) == started.instruction.drawer(&pending.ctx)
            && path == started.instruction.draw_path()
            && remaining.split_last().is_some_and(|(last, tail)| {
                *last == completion(started.instruction, progress.completed)
                    && draw_tail_matches(state, pending, started.instruction, tail)
            })
    })
}

/// The next attempt of an owned draw instruction, staged with no replacement
/// choice yet, while its drawer's first draw this turn (a miracle card,
/// drawn by an earlier attempt of this instruction) waits for its reveal
/// (702.94a). Its frames are exactly the stage `complete` leaves.
pub(crate) fn miracle_draw_stage<'a>(
    state: &GameState,
    pending: &'a EffectContinuation,
) -> Option<(&'a [u16], &'a [EffectFrame])> {
    let (progress, started, _) = progress(state, pending)?;
    let drawer = started.instruction.drawer(&pending.ctx)?;
    let (
        EffectFrame::Program {
            op: EffectOp::DrawCards { player, count: 1 },
            path,
        },
        below,
    ) = pending.frames.split_last()?
    else {
        return None;
    };
    let drawn_inside = crate::eternal_legacy_e5b_v1::first_miracle_draw_at(state, drawer)
        .is_some_and(|(at, _)| at > progress.started_at);
    (pending.choice.is_none()
        && pending.answered_choice_guard.is_none()
        && progress.completed > 0
        && *player == started.instruction.draw_player(&pending.ctx)
        && drawn_inside
        && draw_stage_matches(state, pending, drawer, path, below))
    .then_some((path.as_slice(), below))
}

fn dragon_before_start(pending: &EffectContinuation) -> bool {
    if pending.answered_choice_guard.is_some() {
        return false;
    }
    let root = eternal_legacy_e7a_v1::dragon_engine_rummage();
    let EffectOp::Choice {
        options: expected, ..
    } = &root
    else {
        unreachable!("Dragon Engine has one printed choice");
    };
    match (&pending.choice, pending.frames.as_slice()) {
        (None, [EffectFrame::Program { op, path }]) => match path.as_slice() {
            [] => op == &root,
            [index] => expected.get(usize::from(*index)) == Some(op),
            _ => false,
        },
        (
            Some(PendingEffectChoice::ChooseOption {
                player,
                path,
                options,
                purpose: EffectOptionChoicePurpose::Generic,
            }),
            [],
        ) => *player == pending.ctx.controller && path.is_empty() && options == expected,
        _ => false,
    }
}

pub(crate) fn validate(state: &GameState, pending: &EffectContinuation) -> Result<(), String> {
    portent::validate_parent(state, pending)?;
    if state.eternal_owned_draw_progress_v1.is_none() {
        if staged::validate_idle(state, pending)? {
            return Ok(());
        }
        if denial::validate_idle(state, pending)? {
            return Ok(());
        }
        if knowledge::validate_idle(state, pending)? {
            return Ok(());
        }
        if rooms::validate_idle(state, pending)? {
            return Ok(());
        }
        if bonder::validate_idle(state, pending)? {
            return Ok(());
        }
        let named = selected(state, pending)
            .filter(|(instruction, _)| *instruction != InstructionV1::JewelCombat);
        let is_echo = named.is_none() && echo::selected(state, pending).is_some();
        if (named.is_some() || is_echo || fixed::selected(state, pending).is_some())
            && has_started(state, pending.resolving_item.v4.stack_item_id)
        {
            return Err("Eternal draw already started its original instruction".into());
        }
        if is_echo && !echo::before_start(pending) {
            return Err("Echo of Eons lost its original shuffle stage".into());
        }
        let Some((instruction, _)) = named else {
            return Ok(());
        };
        let before_start = if instruction == InstructionV1::DragonEngine {
            dragon_before_start(pending)
        } else {
            matches!((&pending.choice, pending.frames.as_slice()),
                (None, [EffectFrame::Program { op, path }]) if InstructionV1::from_program(op) == Some(instruction) && path.is_empty())
        };
        if before_start {
            return Ok(());
        }
    } else if selected(state, pending).is_none()
        && fixed::selected(state, pending).is_none()
        && staged::selected(state, pending).is_none()
        && staged::leaf_starts(state, pending).next().is_none()
        && echo::selected(state, pending).is_none()
        && bonder::selected(state, pending).is_none()
        && outcome::spell_source(state, pending).is_none()
        && knowledge::selected(state, pending).is_none()
        && denial::selected(state, pending).is_none()
    {
        return Err("Eternal draw progress lost its original source".into());
    }
    let (progress, started, attempts) =
        progress(state, pending).ok_or("Eternal draw lost its native start")?;
    validate_native_progress(state, pending, progress, started, attempts)?;
    let (path, remaining) = match dredge::draw_stage(pending) {
        Some(stage) => stage,
        // The staged next attempt waits for a miracle reveal.
        None if miracle_draw_stage(state, pending).is_some() => return Ok(()),
        None => return Err("Eternal draw lost its original stage".into()),
    };
    let drawer = started
        .instruction
        .drawer(&pending.ctx)
        .ok_or("Eternal draw lost its original drawer")?;
    if !draw_stage_matches(state, pending, drawer, path, remaining) {
        return Err("Eternal draw changed its progress or remaining effects".into());
    }
    dredge::validate_draw_choice(state, pending, drawer, path, remaining, "Eternal draw")
}
