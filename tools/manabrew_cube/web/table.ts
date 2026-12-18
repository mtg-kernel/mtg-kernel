import { GAME_CARD_DEFAULTS } from "@/lib/gameCard";
import type { CardDto, GameViewDto, PlayerDto, StepKind, TargetRef, ZoneDto } from "@/protocol";
import { peekCard, useScryfallStore } from "@/stores/useScryfallStore";
import { opponent, type Card, type Round, type Seat } from "./pod";

export type Opening = {
  opening: {
    human_seat: Seat;
    starting_player: Seat;
    phase: "mulligan" | "bottom";
    can_keep: boolean;
    can_mulligan: boolean;
    required_bottom: number;
    mulligans_taken: number;
    opponent_hand_count: number;
    hand: { name: string; card_id: number; index: number }[];
  };
  card_text: Card[];
};
type Ref = { handle: string; name: string; owner: Seat; controller: Seat };
type Permanent = {
  stable: Ref;
  characteristics: {
    type_flags: Record<string, boolean>;
    effective_power: number | null;
    effective_toughness: number | null;
    effective_keywords: Record<string, boolean>;
  };
  tapped: boolean;
  damage: number;
  summoning_sick: boolean;
  counters: Record<string, number>;
  attachments: Ref[];
  is_token: boolean;
  face_index: number;
};
type Target =
  | { target_kind: "player"; player: Seat }
  | { target_kind: "object"; object: Ref }
  | { target_kind: "stack_item"; stack_index: number | null };
type Pair<T> = [T, T];
type Public = {
  turn: number;
  phase: string;
  active_player: Seat;
  priority_player: Seat;
  initiative: Seat | null;
  life_totals: Pair<number>;
  mana_pools: Pair<number[]>;
  hand_counts: Pair<number>;
  library_counts: Pair<number>;
  battlefield: Pair<Permanent[]>;
  phased_out?: {
    card: Permanent;
    phased_out_with?: Ref;
    phases_in_attached_to?: Ref;
  }[];
  graveyards: Pair<Permanent[]>;
  exile: Permanent[];
  stack: {
    stack_index: number;
    source: Ref;
    controller: Seat;
    targets: Target[];
    is_copy: boolean;
  }[];
  combat: { ordered_attackers: Ref[]; attacker_to_ordered_blockers: [Ref, Ref[]][] };
  object_relations: { object: Ref; attached_to?: Ref }[];
};
export type Action = { action_index: number; label: string };
export type Decision = {
  public: Public;
  human_seat: Seat;
  hand: Ref[];
  actions: Action[];
  poison: Pair<number>;
  card_text: Record<string, string>;
  known_hand: Pair<{ stable: Ref }[]>;
  known_library: Pair<{ position: number; card: { stable: Ref } }[]>;
  known_face_down: { object: Ref; name: string }[];
  restricted_mana: Pair<{ color: string; source_name: string; restriction: string }[]>;
  search: { cards: { stable: Ref }[] } | null;
  context: {
    current_stage: string;
    private_combat_selection?: { selected: Ref[]; current_candidate: Ref } | null;
  };
};

export const player = (seat: Seat) => (seat === "p0" ? "player-0" : "player-1");
const steps: Record<string, StepKind> = {
  untap: "untap",
  upkeep: "upkeep",
  draw: "draw",
  main1: "main1",
  main2: "main2",
  begin_combat: "combatBegin",
  declare_attackers: "combatDeclareAttackers",
  declare_blockers: "combatDeclareBlockers",
  combat_damage: "combatDamage",
  end_combat: "combatEnd",
  end: "endOfTurn",
  cleanup: "cleanup",
};
const title = (s: string) => s.replaceAll("_", " ").replace(/^\w/, (c) => c.toUpperCase());

function visibleCard(ref: Ref, text?: string, permanent?: Permanent, board?: Public): CardDto {
  const facts = permanent?.characteristics;
  const print = peekCard(useScryfallStore.getState().cards, { name: ref.name });
  const types = facts
    ? Object.keys(facts.type_flags)
        .filter((k) => facts.type_flags[k])
        .map(title)
    : [];
  const counterNames: Record<string, string> = { plus1_plus1: "P1P1", minus1_minus1: "M1M1" };
  const attacking = board?.combat.ordered_attackers.some((a) => a.handle === ref.handle) ?? false;
  return {
    ...GAME_CARD_DEFAULTS,
    id: ref.handle,
    identity: { name: ref.name, setCode: "", cardNumber: "", isToken: !!permanent?.is_token },
    ownerId: player(ref.owner),
    controllerId: player(ref.controller),
    text: text ?? print?.oracle_text ?? "",
    manaCost: print?.mana_cost ?? "",
    cmc: print?.cmc ?? 0,
    types,
    power: facts?.effective_power?.toString() ?? null,
    toughness: facts?.effective_toughness?.toString() ?? null,
    keywords: facts
      ? Object.keys(facts.effective_keywords)
          .filter((k) => facts.effective_keywords[k])
          .map(title)
      : [],
    counters: Object.fromEntries(
      Object.entries(permanent?.counters ?? {})
        .filter(([, n]) => n !== 0)
        .map(([key, n]) => [counterNames[key] ?? title(key), n]),
    ),
    tapped: !!permanent?.tapped,
    summoningSick: !!permanent?.summoning_sick,
    damage: permanent?.damage ?? 0,
    faceIndex: permanent?.face_index,
    isTransformed: permanent?.face_index === 1,
    isAttacking: attacking,
    attachmentIds: permanent?.attachments.map((a) => a.handle) ?? [],
    attachedTo: board?.object_relations.find((r) => r.object.handle === ref.handle && r.attached_to)
      ?.attached_to?.handle,
  };
}

function target(t: Target): TargetRef[] {
  if (t.target_kind === "player") return [{ kind: "player", id: player(t.player) }];
  if (t.target_kind === "object") return [{ kind: "card", id: t.object.handle }];
  return t.stack_index == null ? [] : [{ kind: "spell", id: "stack-" + t.stack_index }];
}

export function table(view: Decision | Opening, round: Round, gameId: string): GameViewDto {
  const d = "public" in view ? view : undefined;
  const board = d?.public;
  const opening = "opening" in view ? view.opening : undefined;
  const me = round.human_seat;
  const players: PlayerDto[] = [];
  const zones: ZoneDto[] = [];
  const hand =
    "opening" in view
      ? view.opening.hand.map((c) =>
          visibleCard(
            {
              name: c.name,
              handle: "hand-" + c.index,
              owner: me,
              controller: me,
            },
            view.card_text.find((info) => info.id === c.card_id)?.text ?? undefined,
          ),
        )
      : view.hand.map((ref) => visibleCard(ref, view.card_text[ref.name]));
  const face = (p: Permanent) => visibleCard(p.stable, d?.card_text[p.stable.name], p, board);
  for (const seat of ["p0", "p1"] as const) {
    const index = seat === "p0" ? 0 : 1;
    const id = player(seat);
    const zone = (kind: ZoneDto["zone"], items: CardDto[], count = items.length) =>
      zones.push({
        zone: kind,
        ownerId: id,
        count,
        cards: items.map((card) => ({ ...card, visibility: "visible" })),
      });
    const handSize =
      board?.hand_counts[index] ?? (me === seat ? hand.length : opening!.opponent_hand_count);
    zone("hand", me === seat ? hand : [], handSize);
    zone("library", [], board?.library_counts[index] ?? 40 - handSize);
    zone("battlefield", board?.battlefield[index].map(face) ?? []);
    zone("graveyard", board?.graveyards[index].map(face) ?? []);
    zone("exile", board?.exile.filter((c) => c.stable.owner === seat).map(face) ?? []);
    players.push({
      id,
      name: seat === me ? "You" : "Seat " + (opponent(round) + 1),
      status: "playing",
      isHuman: seat === me,
      life: board?.life_totals[index] ?? 20,
      counters: { poison: d?.poison[index] ?? 0 },
      manaPool: Object.fromEntries(
        (board?.mana_pools[index] ?? []).map((n, i) => ["WUBRGC"[i], n]),
      ),
      maxHandSize: 7,
      unlimitedHandSize: false,
      landsPlayedThisTurn: 0,
      maxLandPlaysPerTurn: 1,
      unlimitedLandPlays: false,
      cardsDrawnThisTurn: 0,
      damagePrevention: 0,
      isExtraTurn: false,
      extraTurnCount: 0,
      playerKeywords: [],
      commanderCasts: {},
      commanderDamage: {},
      hasCityBlessing: false,
      hasEnduringStory: false,
      ringLevel: 0,
      speed: 0,
    });
  }
  return {
    gameId,
    players,
    zones,
    turn: board?.turn ?? 0,
    step: board ? steps[board.phase] : "upkeep",
    activePlayerId: player(board?.active_player ?? opening!.starting_player),
    priorityPlayerId: player(board?.priority_player ?? me),
    combatAssignments:
      board?.combat.attacker_to_ordered_blockers.flatMap(([a, blockers]) =>
        blockers.map((b) => ({ attackerId: a.handle, blockerId: b.handle })),
      ) ?? [],
    stack:
      board?.stack.map((item) => {
        const sourceCard = visibleCard(item.source, d?.card_text[item.source.name]);
        return {
          id: "stack-" + item.stack_index,
          sourceId: item.source.handle,
          controllerId: player(item.controller),
          ownerId: player(item.source.owner),
          identity: sourceCard.identity,
          sourceCard,
          text: item.source.name,
          targets: item.targets.flatMap(target),
          isPermanentSpell: false,
          isCasting: false,
        };
      }) ?? [],
    gameOver: false,
    winnerId: null,
    monarchId: null,
    initiativeHolderId: board?.initiative ? player(board.initiative) : null,
    dayTime: "neither",
    checkpoints: [],
    restoreVote: null,
    snapshotRecording: false,
  };
}
