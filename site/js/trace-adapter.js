/**
 * Thin adapter over the mtgk-live-trace/1 contract and worker protocol.
 *
 * Isolates all schema assumptions (worker message envelope, trace fields,
 * deck metadata, permanent grouping, excitement scoring, timeline markers,
 * playback skipping, and share-link encoding) in one module so any final
 * changes from web/TRACE.md stay localized here.
 */

export const TRACE_SCHEMA = "mtgk-live-trace/1";

export const SEAT_LABELS = ["Basilisk A", "Basilisk B"];

/**
 * Fallback deck list used only before worker ready info arrives or if an
 * older worker omits `info.decks`. Live workers provide `info.decks` via
 * `{type: "ready", info: {engine, decks: [{id, name, mainboard}]}}`.
 */
export const FALLBACK_DECKS = [
  { id: "Wildfire", name: "Jund Wildfire" },
  { id: "Rally", name: "Mono-Red Rally" },
  { id: "Affinity", name: "Grixis Affinity" },
  { id: "Elves", name: "Elves" },
  { id: "Spy", name: "Spy Combo" },
  { id: "Burn", name: "Mono-Red Burn" },
  { id: "CawGates", name: "Caw-Gates" },
  { id: "Faeries", name: "Mono-Blue Faeries" },
];

/**
 * Generate a fresh unsigned 64-bit random seed string using Web Crypto.
 */
export function generateSeed64() {
  const words = new Uint32Array(2);
  crypto.getRandomValues(words);
  const value = (BigInt(words[0]) << 32n) | BigInt(words[1]);
  return value.toString(10);
}

/**
 * Generate a fresh random starting seat (0 or 1) using Web Crypto.
 */
export function generateStartingSeat() {
  const buf = new Uint8Array(1);
  crypto.getRandomValues(buf);
  return buf[0] & 1;
}

/**
 * Pick two random deck IDs from the available list (preferring distinct decks).
 */
export function pickRandomMatchup(decks) {
  const list = decks && decks.length ? decks : FALLBACK_DECKS;
  const buf = new Uint32Array(2);
  crypto.getRandomValues(buf);
  const idxA = buf[0] % list.length;
  let idxB = buf[1] % list.length;
  if (list.length > 1 && idxB === idxA) {
    idxB = (idxA + 1 + (buf[1] % (list.length - 1))) % list.length;
  }
  return [list[idxA].id, list[idxB].id];
}

/**
 * Normalize `{type: "ready", info}` payload from the engine worker.
 */
export function adaptReadyInfo(rawInfo) {
  const info = rawInfo && typeof rawInfo === "object" ? rawInfo : {};
  const rawDecks = Array.isArray(info.decks) && info.decks.length ? info.decks : FALLBACK_DECKS;
  const decks = rawDecks
    .filter((d) => d && typeof d.id === "string")
    .map((d) => ({
      id: d.id,
      name: typeof d.name === "string" && d.name.trim() ? d.name.trim() : d.id,
      mainboard: Array.isArray(d.mainboard) ? d.mainboard : [],
    }));
  const engine = info.engine && typeof info.engine === "object" ? info.engine : {};
  return {
    engine: {
      kernel_commit: engine.kernel_commit || "dev",
      bot: engine.bot || "Basilisk 3",
      bot_state_sha256: engine.bot_state_sha256 || "",
      module_sha256: engine.module_sha256 || "",
    },
    decks: decks.length ? decks : FALLBACK_DECKS.map((d) => ({ ...d, mainboard: [] })),
  };
}

/**
 * Normalize a `{type: "trace", trace, compute_ms, wasm_memory_bytes}` response.
 *
 * Note: Per engine contract, `trace.result.compute_ms` is always 0 inside the
 * trace so traces stay byte-identical for the same seed. Real timing comes from
 * the worker message envelope (`envelope.compute_ms`).
 */
export function adaptTraceResponse(rawTrace, envelope = {}) {
  const trace = rawTrace && typeof rawTrace === "object" ? rawTrace : {};
  const cards = normalizeCardTable(trace.cards);
  const rawFrames = Array.isArray(trace.frames) ? trace.frames : [];
  const frames = rawFrames.map((f, idx) => normalizeFrame(f, idx));
  const rawResult = trace.result && typeof trace.result === "object" ? trace.result : {};
  const lastState = frames.length ? frames[frames.length - 1].state : emptyState();

  const computeMs =
    typeof envelope.compute_ms === "number" && Number.isFinite(envelope.compute_ms)
      ? envelope.compute_ms
      : typeof rawResult.compute_ms === "number"
        ? rawResult.compute_ms
        : 0;

  const wasmMemoryBytes =
    typeof envelope.wasm_memory_bytes === "number" && Number.isFinite(envelope.wasm_memory_bytes)
      ? envelope.wasm_memory_bytes
      : null;

  const decks =
    Array.isArray(trace.decks) && trace.decks.length >= 2
      ? [String(trace.decks[0]), String(trace.decks[1])]
      : ["Wildfire", "Rally"];

  const startingSeat =
    trace.starting_seat === 1 || trace.startingSeat === 1 ? 1 : 0;

  const life =
    Array.isArray(rawResult.life) && rawResult.life.length >= 2
      ? [Number(rawResult.life[0]), Number(rawResult.life[1])]
      : [lastState.players[0].life, lastState.players[1].life];

  const adapted = {
    schema: trace.schema || TRACE_SCHEMA,
    engine: {
      kernel_commit: trace.engine?.kernel_commit || "unknown",
      bot: trace.engine?.bot || "Basilisk 3",
      bot_state_sha256: trace.engine?.bot_state_sha256 || "",
      module_sha256: trace.engine?.module_sha256 || "",
    },
    seed: String(trace.seed ?? "0"),
    decks,
    starting_seat: startingSeat,
    cards,
    frames,
    result: {
      winner: rawResult.winner === 0 || rawResult.winner === 1 ? rawResult.winner : null,
      reason: String(rawResult.reason || "game_end"),
      turn:
        typeof rawResult.turn === "number"
          ? rawResult.turn
          : frames.length
            ? frames[frames.length - 1].turn
            : 1,
      life,
      decisions:
        typeof rawResult.decisions === "number" ? rawResult.decisions : frames.length,
      physical_decisions:
        typeof rawResult.physical_decisions === "number"
          ? rawResult.physical_decisions
          : undefined,
      compute_ms: computeMs,
    },
    meta: {
      compute_ms: computeMs,
      wasm_memory_bytes: wasmMemoryBytes,
      is_mock: Boolean(envelope.is_mock),
    },
  };

  adapted.collapsedRuns = computeCollapsedRuns(adapted.frames);
  adapted.runByEndIndex = new Map(adapted.collapsedRuns.map((r) => [r.end, r]));
  adapted.runInteriorSet = new Set();
  for (const r of adapted.collapsedRuns) {
    for (let k = r.start; k < r.end; k++) {
      adapted.runInteriorSet.add(k);
    }
  }
  adapted.markers = computeTimelineMarkers(adapted);
  adapted.excitement = scoreGameExcitement(adapted);
  return adapted;
}

function normalizeCardTable(rawCards) {
  const out = {};
  if (!rawCards || typeof rawCards !== "object") return out;
  for (const [key, val] of Object.entries(rawCards)) {
    if (!val || typeof val !== "object") continue;
    out[key] = {
      name: String(val.name || key),
      types: Array.isArray(val.types) ? val.types.map(String) : [],
      mana_cost: typeof val.mana_cost === "string" ? val.mana_cost : "",
      power: typeof val.power === "number" ? val.power : undefined,
      toughness: typeof val.toughness === "number" ? val.toughness : undefined,
      text: typeof val.text === "string" ? val.text : "",
      token: Boolean(val.token),
    };
  }
  return out;
}

function emptyPlayer() {
  return { life: 20, library: 53, poison: 0, hand: [], battlefield: [], graveyard: [], exile: [] };
}

function emptyState() {
  return { players: [emptyPlayer(), emptyPlayer()], stack: [] };
}

function normalizeObj(raw) {
  const obj = raw && typeof raw === "object" ? raw : {};
  const id = Number(obj.id ?? 0);
  const uid = obj.uid !== undefined && obj.uid !== null ? Number(obj.uid) : id;
  return {
    id,
    uid,
    card: String(obj.card || "Unknown Card"),
    token: Boolean(obj.token),
  };
}

function normalizePermanent(raw) {
  const base = normalizeObj(raw);
  const counters =
    raw && raw.counters && typeof raw.counters === "object" ? { ...raw.counters } : undefined;
  return {
    ...base,
    tapped: Boolean(raw?.tapped),
    attacking: Boolean(raw?.attacking),
    blocking:
      typeof raw?.blocking === "number" && Number.isFinite(raw.blocking)
        ? raw.blocking
        : undefined,
    power: typeof raw?.power === "number" ? raw.power : undefined,
    toughness: typeof raw?.toughness === "number" ? raw.toughness : undefined,
    damage: typeof raw?.damage === "number" && raw.damage > 0 ? raw.damage : 0,
    counters,
    summoning_sick: Boolean(raw?.summoning_sick),
  };
}

function normalizePlayer(raw) {
  const p = raw && typeof raw === "object" ? raw : {};
  return {
    life: typeof p.life === "number" ? p.life : 20,
    library: typeof p.library === "number" ? p.library : 0,
    poison: typeof p.poison === "number" && p.poison > 0 ? p.poison : 0,
    hand: Array.isArray(p.hand) ? p.hand.map(normalizeObj) : [],
    battlefield: Array.isArray(p.battlefield) ? p.battlefield.map(normalizePermanent) : [],
    graveyard: Array.isArray(p.graveyard) ? p.graveyard.map(normalizeObj) : [],
    exile: Array.isArray(p.exile) ? p.exile.map(normalizeObj) : [],
  };
}

function normalizeFrame(raw, index) {
  const f = raw && typeof raw === "object" ? raw : {};
  const rawChoice = f.choice && typeof f.choice === "object" ? f.choice : {};
  const choice = {
    index: typeof rawChoice.index === "number" ? rawChoice.index : 0,
    label: String(rawChoice.label || "Continue"),
    kind: typeof rawChoice.kind === "string" ? rawChoice.kind : undefined,
    card: typeof rawChoice.card === "string" ? rawChoice.card : undefined,
    targets: Array.isArray(rawChoice.targets) ? rawChoice.targets.map(String) : undefined,
  };

  let candidates;
  if (Array.isArray(f.candidates) && f.candidates.length > 0) {
    candidates = f.candidates
      .map((c) => ({
        index: typeof c.index === "number" ? c.index : 0,
        label: String(c.label || ""),
        p: typeof c.p === "number" && Number.isFinite(c.p) ? Math.max(0, Math.min(1, c.p)) : 0,
        targets: Array.isArray(c.targets) ? c.targets.map(String) : undefined,
      }))
      .sort((a, b) => b.p - a.p)
      .slice(0, 5);
  }

  const rawState = f.state && typeof f.state === "object" ? f.state : emptyState();
  const rawPlayers = Array.isArray(rawState.players) ? rawState.players : [];
  const state = {
    players: [normalizePlayer(rawPlayers[0]), normalizePlayer(rawPlayers[1])],
    stack: Array.isArray(rawState.stack)
      ? rawState.stack.map((s) => ({
          id: Number(s.id ?? 0),
          label: String(s.label || s.card || "Ability"),
          controller: s.controller === 1 ? 1 : 0,
          card: typeof s.card === "string" ? s.card : undefined,
        }))
      : [],
  };

  return {
    frameIndex: index,
    turn: typeof f.turn === "number" ? f.turn : 1,
    phase: String(f.phase || "Main 1"),
    step: typeof f.step === "string" ? f.step : undefined,
    active_seat: f.active_seat === 1 || f.activeSeat === 1 ? 1 : 0,
    actor: f.actor === 1 ? 1 : 0,
    forced: Boolean(f.forced),
    choice,
    candidates,
    state,
  };
}

/**
 * Group a player's battlefield into Creatures, Other permanents, and Lands.
 * Artifact lands (e.g. Drossforge Bridge, Great Furnace) belong in Lands.
 */
export function groupBattlefield(permanents, cardsTable) {
  const creatures = [];
  const others = [];
  const lands = [];

  for (const perm of permanents) {
    const info = cardsTable[perm.card];
    const types = (info?.types || []).map((t) => t.toLowerCase());
    const hasPowerToughness =
      typeof perm.power === "number" ||
      typeof perm.toughness === "number" ||
      typeof info?.power === "number";

    if (types.includes("creature") || (!types.includes("land") && hasPowerToughness)) {
      creatures.push(perm);
    } else if (types.includes("land") || isLikelyLandName(perm.card)) {
      lands.push(perm);
    } else {
      others.push(perm);
    }
  }
  return { creatures, others, lands };
}

function isLikelyLandName(name) {
  const lower = String(name || "").toLowerCase();
  return (
    lower === "island" ||
    lower === "mountain" ||
    lower === "forest" ||
    lower === "swamp" ||
    lower === "plains" ||
    lower.includes("gate") ||
    lower.includes("bridge") ||
    lower.includes("landscape") ||
    lower.includes("furnace") ||
    lower.includes("synod") ||
    lower.includes("vault of whispers") ||
    lower.includes("beachfront") ||
    lower.includes("cabin") ||
    lower.includes("snow-covered")
  );
}

/**
 * True if a choice is a pass / no-op priority action.
 */
export function isPassChoice(choice) {
  if (!choice) return true;
  const kind = (choice.kind || "").toLowerCase();
  if (kind === "pass" || kind === "pass_priority" || kind === "yield" || kind === "skip") {
    return true;
  }
  const label = (choice.label || "").trim().toLowerCase();
  return (
    label === "pass" ||
    label === "pass priority" ||
    label === "no attackers" ||
    label === "no blocks" ||
    label === "decline" ||
    label === "done" ||
    label.startsWith("pass ")
  );
}

/**
 * Detect runs of consecutive reveal-order or repetitive library decisions for
 * the same source (such as Balustrade Spy's 39 `reveal_order` choices that
 * order 40 revealed cards before moving all 40 to the graveyard at once).
 * Auto-playback collapses each run into one beat on its final frame while
 * keeping every step individually reachable via Step buttons and arrow keys.
 */
export function computeCollapsedRuns(frames) {
  const runs = [];
  if (!frames || frames.length < 2) return runs;

  let i = 0;
  while (i < frames.length) {
    const f = frames[i];
    const kind = (f.choice?.kind || "").toLowerCase();
    const label = f.choice?.label || "";
    const sourceCard = f.choice?.card || extractSourceCardFromLabel(label);

    const isRevealOrder = kind === "reveal_order";
    const isLegacyLibraryRun =
      kind === "choose_effect_target" && label.includes("a card in the library");

    if (!isRevealOrder && !isLegacyLibraryRun) {
      i++;
      continue;
    }

    let j = i + 1;
    while (j < frames.length) {
      const nf = frames[j];
      const nKind = (nf.choice?.kind || "").toLowerCase();
      const nLabel = nf.choice?.label || "";
      const nSource = nf.choice?.card || extractSourceCardFromLabel(nLabel);
      const sameGroup = isRevealOrder
        ? nKind === "reveal_order" && nf.actor === f.actor && nf.turn === f.turn && nSource === sourceCard
        : nKind === kind && nf.actor === f.actor && nf.turn === f.turn && nLabel === label;
      if (!sameGroup) break;
      j++;
    }

    const count = j - i;
    if (count >= 3 || (isRevealOrder && count >= 2)) {
      const start = i;
      const end = j - 1;
      const beforeState = start > 0 ? frames[start - 1].state : frames[start].state;
      const endState = frames[end].state;

      let millSeat = f.actor;
      let libDrop = 0;
      let gyGain = 0;
      for (const s of [0, 1]) {
        const ld = beforeState.players[s].library - endState.players[s].library;
        const gg = endState.players[s].graveyard.length - beforeState.players[s].graveyard.length;
        if (gg > gyGain || ld > libDrop) {
          millSeat = s;
          libDrop = ld;
          gyGain = gg;
        }
      }

      const milledCards = Math.max(gyGain, libDrop);
      const isMill = milledCards >= 3;
      const summaryCaption = isMill
        ? `${sourceCard || SEAT_LABELS[f.actor]} mills ${milledCards} cards`
        : `${SEAT_LABELS[f.actor]} completes ${count} steps for ${sourceCard || label}`;

      runs.push({
        start,
        end,
        count,
        actor: f.actor,
        card: sourceCard,
        isMill,
        millSeat,
        libDrop,
        gyGain: milledCards,
        summaryCaption,
      });
    }
    i = j;
  }
  return runs;
}

function extractSourceCardFromLabel(label) {
  const m = /\bfor\s+(.+)$/i.exec(label || "");
  return m ? m[1].trim() : "";
}

/**
 * Decide whether a frame should be skipped during continuous auto-playback.
 * Forced moves, mana-tap noise, trivial passes, declining prompts, and interior
 * frames of collapsed identical runs are skipped during playback, while every
 * frame remains directly reachable via Step buttons and Left/Right arrow keys.
 */
export function isSkippableDuringPlayback(trace, index) {
  const frames = trace.frames;
  if (!frames.length) return false;
  if (index <= 0 || index >= frames.length - 1) return false;

  // Interior frames of a collapsed run jump straight to the run's dramatic final frame
  if (trace.runInteriorSet && trace.runInteriorSet.has(index)) {
    return true;
  }

  // Never skip the end of a collapsed run (e.g. Balustrade Spy milling 40 cards!)
  if (trace.runByEndIndex && trace.runByEndIndex.has(index)) {
    return false;
  }

  const frame = frames[index];
  const prev = frames[index - 1];

  // Never skip if this frame is a notable timeline marker.
  if (trace.markers && trace.markers.some((m) => m.frameIndex === index)) {
    return false;
  }

  // Never skip if life totals changed on this frame.
  const lifeDelta0 = Math.abs(frame.state.players[0].life - prev.state.players[0].life);
  const lifeDelta1 = Math.abs(frame.state.players[1].life - prev.state.players[1].life);
  if (lifeDelta0 > 0 || lifeDelta1 > 0) return false;

  // Skip forced decisions (1 legal option / automatic resolution).
  if (frame.forced) return true;

  const kind = (frame.choice?.kind || "").toLowerCase();
  const label = (frame.choice?.label || "").trim();
  const candidates = frame.candidates || [];
  const topP = candidates[0]?.p ?? 1;

  // Skip mana-tap noise ("Tap Forest for {G}", "Tap Island for {U}") during autoplay.
  // Real activated abilities (kind === "activate_ability", e.g. Food, Quirion Ranger) stay visible!
  if (kind === "activate_mana_ability") {
    return true;
  }

  // Skip routine priority passes; keep close-call passes (e.g. holding up Counterspell).
  if (isPassChoice(frame.choice) && (candidates.length <= 1 || topP >= 0.85)) {
    return true;
  }

  // Skip routine selection confirmations ("Finish choosing for Faerie Seer")
  if (kind === "finish_selection" && topP >= 0.85) {
    return true;
  }

  // Skip routine negative combat prompts ("Keep X from blocking Y", "Hold back Z")
  if (kind === "choose_blocker" && /^Keep\s+/i.test(label) && topP >= 0.9) {
    return true;
  }
  if (kind === "choose_attacker" && /^Hold back\s+/i.test(label) && topP >= 0.9) {
    return true;
  }

  return false;
}

/**
 * Return a pacing multiplier for continuous playback on frame `index`.
 * Quick crisp beats for obvious targeting/cost sub-steps, fuller beats for
 * major casts, combat declarations, collapsed mill bursts, and big swings.
 */
export function getFramePacingScale(trace, index) {
  const frame = trace?.frames?.[index];
  if (!frame) return 1;
  if (trace.runByEndIndex?.has(index)) return 1.35;

  const kind = (frame.choice?.kind || "").toLowerCase();
  const topP = frame.candidates?.[0]?.p ?? 1;
  if (
    (kind === "choose_cost_target" || kind === "choose_target" || kind === "choose_effect_color") &&
    topP >= 0.92
  ) {
    return 0.62;
  }
  return 1;
}

/**
 * Replace Rust debug mana color names ({Blue} -> {U}), structured or legacy
 * player names ("Player 1" / "seat:0" -> "Basilisk A", or "itself" when the
 * actor targets its own seat), and PascalCase cost prefixes ("SacrificeCreatures"
 * -> "Sacrifice"). Uses structured `targets` (such as ["seat:0"]) when provided.
 */
export function prettifyEngineText(text, actorSeat = null, targets = null) {
  if (!text) return "";
  const seatNameFor = (seatIdx) =>
    actorSeat === seatIdx ? "itself" : SEAT_LABELS[seatIdx];

  let out = String(text)
    .replace(/\{White\}/g, "{W}")
    .replace(/\{Blue\}/g, "{U}")
    .replace(/\{Black\}/g, "{B}")
    .replace(/\{Red\}/g, "{R}")
    .replace(/\{Green\}/g, "{G}")
    .replace(/\{Colorless\}/g, "{C}")
    .replace(/\{White\/Blue\}/g, "{W/U}")
    .replace(/\{Blue\/Black\}/g, "{U/B}")
    .replace(/\{Black\/Red\}/g, "{B/R}")
    .replace(/\{Red\/Green\}/g, "{R/G}")
    .replace(/\{Green\/White\}/g, "{G/W}")
    .replace(/\{White\/Black\}/g, "{W/B}")
    .replace(/\{Blue\/Red\}/g, "{U/R}")
    .replace(/\{Black\/Green\}/g, "{B/G}")
    .replace(/\{Red\/White\}/g, "{R/W}")
    .replace(/\{Green\/Blue\}/g, "{G/U}");

  // Apply structured seat targets if present and referenced in the label
  if (Array.isArray(targets)) {
    for (const t of targets) {
      if (t === "seat:0") {
        out = out.replace(/\b(?:seat:0|Player 1)\b/gi, seatNameFor(0));
      } else if (t === "seat:1") {
        out = out.replace(/\b(?:seat:1|Player 2)\b/gi, seatNameFor(1));
      }
    }
  }

  return out
    .replace(/\b(?:Player 1|seat:0)\b/gi, seatNameFor(0))
    .replace(/\b(?:Player 2|seat:1)\b/gi, seatNameFor(1))
    .replace(/^ReturnPermanentsToHand\s+/i, "Return ")
    .replace(/^Return[A-Z][a-zA-Z]*\s+/i, "Return ")
    .replace(/^Sacrifice(?:Creatures|Artifacts|Permanents|Lands|ArtifactOrCreature|Enchantments|NonlandPermanents)[A-Za-z]*\s+/i, "Sacrifice ")
    .replace(/^Tap(?:Creatures|Artifacts|Permanents|Lands|UntappedCreatures)[A-Za-z]*\s+/i, "Tap ")
    .replace(/^Exile(?:CardsFromGraveyard|FromGraveyard|Cards|Permanents)[A-Za-z]*\s+/i, "Exile ")
    .replace(/^Discard(?:Cards|Card)[A-Za-z]*\s+/i, "Discard ");
}

/**
 * Format counter key/value pairs from kernel object.counters cleanly
 * (e.g. plus1_plus1: 2 -> "+2/+2", minus0_minus1: 3 -> "-0/-3").
 */
export function formatCounterLabel(key, count) {
  const k = String(key || "").toLowerCase();
  if (k === "+1/+1" || k === "plus1_plus1" || k === "plus_one_plus_one" || k === "p1p1") {
    return `+${count}/+${count}`;
  }
  if (k === "-1/-1" || k === "minus1_minus1" || k === "minus_one_minus_one" || k === "m1m1") {
    return `-${count}/-${count}`;
  }
  if (k === "-0/-1" || k === "minus0_minus1") {
    return `-0/-${count}`;
  }
  if (k === "+0/+1" || k === "plus0_plus1") {
    return `+0/+${count}`;
  }
  if (k === "+1/+0" || k === "plus1_plus0") {
    return `+${count}/+0`;
  }
  const clean = k.replace(/_/g, " ");
  const title = clean.charAt(0).toUpperCase() + clean.slice(1);
  return `${title} ${count}`;
}

/**
 * Format a clean, plain-English one-line caption for a frame.
 * Only replaces the final frame of a collapsed run with the grouped mill
 * headline when `collapsedView` is true (autoplay); manual stepping and
 * scrubbing always display the individual decision.
 */
export function formatActionCaption(
  frame,
  deckNames,
  trace = null,
  { collapsedView = false } = {}
) {
  if (!frame) return "";

  if (collapsedView) {
    const collapsed = trace?.runByEndIndex?.get(frame.frameIndex);
    if (collapsed && collapsed.isMill) {
      return collapsed.summaryCaption;
    }
  }

  const seat = SEAT_LABELS[frame.actor] || "Basilisk";
  const label = prettifyEngineText(
    (frame.choice?.label || "").trim(),
    frame.actor,
    frame.choice?.targets
  );
  if (!label) return `${seat} acts`;

  if (label.startsWith("Basilisk ")) return label;

  const verbMap = [
    [/^Cast\s+/i, "casts "],
    [/^Play\s+/i, "plays "],
    [/^Plot\s+/i, "plots "],
    [/^Tap\s+/i, "taps "],
    [/^Activate\s+/i, "activates "],
    [/^Attack\s+/i, "attacks "],
    [/^Do not attack$/i, "does not attack"],
    [/^Declare\s+attackers?:\s*/i, "attacks with "],
    [/^Block\s+/i, "blocks "],
    [/^Declare\s+blockers?:\s*/i, "blocks with "],
    [/^Let\s+/i, "lets "],
    [/^Hold back\s+/i, "holds back "],
    [/^Keep\s+/i, "keeps "],
    [/^Pass\s+priority$/i, "passes priority"],
    [/^Pass$/i, "passes priority"],
    [/^No\s+attackers$/i, "declines to attack"],
    [/^No\s+blocks$/i, "declares no blockers"],
    [/^Mulligan$/i, "takes a mulligan"],
    [/^Cycle\s+/i, "cycles "],
    [/^Return\s+/i, "returns "],
    [/^Sacrifice\s+/i, "sacrifices "],
    [/^Exile\s+/i, "exiles "],
    [/^Discard\s+/i, "discards "],
    [/^Target\s+/i, "targets "],
    [/^Choose\s+/i, "chooses "],
    [/^Finish\s+/i, "finishes "],
    [/^Kick\s+/i, "kicks "],
    [/^Accept\s+/i, "accepts "],
    [/^Decline\s+/i, "declines "],
    [/^Pay\s+/i, "pays "],
    [/^Skip\s+/i, "skips "],
    [/^Turn\s+/i, "turns "],
    [/^Assign\s+/i, "assigns "],
    [/^Order\s+/i, "orders "],
    [/^Stack triggers:\s*/i, "orders triggers: "],
    [/^Resolve\s+/i, "resolves "],
  ];

  for (const [pattern, replacement] of verbMap) {
    if (pattern.test(label)) {
      return `${seat} ${label.replace(pattern, replacement)}`;
    }
  }

  void deckNames;
  return `${seat}: ${label}`;
}

const PHASE_NAMES = {
  beginning: "Beginning",
  precombat_main: "Main 1",
  combat: "Combat",
  postcombat_main: "Main 2",
  ending: "Ending",
};

const STEP_NAMES = {
  untap: "Untap",
  upkeep: "Upkeep",
  draw: "Draw",
  main1: "Main 1",
  begin_combat: "Begin Combat",
  declare_attackers: "Declare Attackers",
  declare_blockers: "Declare Blockers",
  combat_damage: "Combat Damage",
  end_combat: "End Combat",
  main2: "Main 2",
  end: "End Step",
  cleanup: "Cleanup",
};

/**
 * Format a compact phase + step label without em-dashes.
 */
export function formatPhaseLabel(frame) {
  if (!frame) return "";
  const rawPhase = String(frame.phase || "");
  const rawStep = String(frame.step || "");
  const phase = PHASE_NAMES[rawPhase.toLowerCase()] || rawPhase;
  const step = STEP_NAMES[rawStep.toLowerCase()] || rawStep;

  if (!step || step.toLowerCase() === phase.toLowerCase()) {
    return phase;
  }
  if (rawPhase.toLowerCase() === "ending" && rawStep.toLowerCase() === "end") {
    return "End Step";
  }
  return `${phase}: ${step}`;
}

/**
 * Compute timeline markers for big moments:
 *  - large life swings (|delta| >= 4)
 *  - combo / burst turns (3+ non-land actions in one turn, stack battles, or signature combo payoffs)
 *  - final blow (terminal frame)
 */
export function computeTimelineMarkers(trace) {
  const frames = trace.frames || [];
  if (frames.length < 2) return [];

  const markers = [];
  const lastIdx = frames.length - 1;
  const actionsByTurnSeat = new Map();
  const comboTurnMarked = new Set();

  const COMBO_CARDS = new Set([
    "Balustrade Spy",
    "Dread Return",
    "Lotleth Giant",
    "Goblin Bushwhacker",
    "Rally at the Hornburg",
    "Fireblast",
    "Basilisk Gate",
    "Timberwatch Elf",
    "Priest of Titania",
    "Writhing Chrysalis",
    "Myr Enforcer",
    "Krark-Clan Shaman",
  ]);

  for (let i = 1; i < frames.length; i++) {
    const f = frames[i];
    const prev = frames[i - 1];
    const d0 = f.state.players[0].life - prev.state.players[0].life;
    const d1 = f.state.players[1].life - prev.state.players[1].life;
    const maxAbsDelta = Math.max(Math.abs(d0), Math.abs(d1));

    // Final blow gets its own dedicated marker.
    if (i === lastIdx) {
      const w = trace.result.winner;
      const lifeStr = `${f.state.players[0].life} to ${f.state.players[1].life}`;
      const label =
        w === 0 || w === 1
          ? `Turn ${f.turn}: ${SEAT_LABELS[w]} wins (${lifeStr})`
          : `Turn ${f.turn}: Game ends (${lifeStr})`;
      markers.push({ frameIndex: i, type: "finish", label });
      continue;
    }

    // Large life swing (>= 4 life in one frame).
    if (maxAbsDelta >= 4) {
      const targetSeat = Math.abs(d0) >= Math.abs(d1) ? 0 : 1;
      const delta = targetSeat === 0 ? d0 : d1;
      const verb = delta < 0 ? `takes ${Math.abs(delta)}` : `gains ${delta}`;
      markers.push({
        frameIndex: i,
        type: "swing",
        label: `Turn ${f.turn}: ${SEAT_LABELS[targetSeat]} ${verb} life`,
      });
      continue;
    }

    // Collapsed mill burst (e.g. Balustrade Spy milling 40 cards!)
    const collapsed = trace.runByEndIndex?.get(i);
    if (collapsed && collapsed.isMill) {
      markers.push({
        frameIndex: i,
        type: "combo",
        label: `Turn ${f.turn}: ${collapsed.summaryCaption}`,
      });
      continue;
    }

    // Track burst/combo turns.
    const turnKey = `${f.turn}:${f.actor}`;
    const isSpellOrAbility =
      !isPassChoice(f.choice) &&
      f.choice.kind !== "play_land" &&
      !/^play\s+/i.test(f.choice.label);

    if (isSpellOrAbility) {
      const count = (actionsByTurnSeat.get(turnKey) || 0) + 1;
      actionsByTurnSeat.set(turnKey, count);

      const isStackWar = f.state.stack.length >= 2;
      const isComboCard = f.choice.card && COMBO_CARDS.has(f.choice.card);

      if (!comboTurnMarked.has(turnKey) && (count >= 3 || isStackWar || isComboCard)) {
        comboTurnMarked.add(turnKey);
        const detail = isStackWar
          ? `Stack clash (${f.choice.card || f.choice.label})`
          : isComboCard
            ? `Key play: ${f.choice.card}`
            : `${SEAT_LABELS[f.actor]} flurry (${count} plays)`;
        markers.push({
          frameIndex: i,
          type: "combo",
          label: `Turn ${f.turn}: ${detail}`,
        });
      }
    }
  }

  // Thin out overlapping non-finish markers that sit within 2 frames of each other.
  const thinned = [];
  for (const m of markers) {
    if (m.type === "finish") {
      thinned.push(m);
      continue;
    }
    const prev = thinned[thinned.length - 1];
    if (prev && prev.type !== "finish" && m.frameIndex - prev.frameIndex <= 2) {
      // Prefer life swing over combo if both land on adjacent frames.
      if (m.type === "swing" && prev.type !== "swing") {
        thinned[thinned.length - 1] = m;
      }
      continue;
    }
    thinned.push(m);
  }
  return thinned;
}

/**
 * Simple, explicit definition of "closest" / most exciting game for
 * "Most exciting of 5" mode:
 *
 *   score = decisiveBonus
 *         + closenessScore (small final life gap + winner finishing at low life)
 *         + leadChangeScore (number of times the life leader switched seats)
 *         + lengthScore (peaks around 5 to 11 turns with active decisions)
 *         + swingBonus (large life swings of 4+ life)
 */
export function scoreGameExcitement(trace) {
  const frames = trace.frames || [];
  const life = trace.result?.life || [20, 20];
  const winner = trace.result?.winner ?? null;
  const turns = trace.result?.turn || 1;

  const clampedLife0 = Math.max(0, life[0]);
  const clampedLife1 = Math.max(0, life[1]);
  const finalGap = Math.abs(clampedLife0 - clampedLife1);
  const winnerLife =
    winner === 0 || winner === 1
      ? Math.max(0, life[winner])
      : Math.min(clampedLife0, clampedLife1);

  let leadChanges = 0;
  let prevLeader = 0;
  let bigSwings = 0;
  let nonForced = 0;

  for (let i = 0; i < frames.length; i++) {
    const f = frames[i];
    if (!f.forced) nonForced++;
    const diff = f.state.players[0].life - f.state.players[1].life;
    const leader = diff > 0 ? 1 : diff < 0 ? -1 : 0;
    if (leader !== 0) {
      if (prevLeader !== 0 && leader !== prevLeader) {
        leadChanges++;
      }
      prevLeader = leader;
    }
    if (i > 0) {
      const prev = frames[i - 1];
      const d0 = Math.abs(f.state.players[0].life - prev.state.players[0].life);
      const d1 = Math.abs(f.state.players[1].life - prev.state.players[1].life);
      if (Math.max(d0, d1) >= 4) bigSwings++;
    }
  }

  const decisiveBonus = winner === 0 || winner === 1 ? 25 : 0;
  const closenessScore =
    Math.max(0, 22 - finalGap) * 1.4 + Math.max(0, 14 - winnerLife) * 1.3;
  const leadChangeScore = Math.min(leadChanges, 6) * 9.5;
  const lengthScore =
    Math.max(0, 18 - Math.abs(turns - 7) * 2.2) + Math.min(nonForced, 60) * 0.2;
  const swingBonus = Math.min(bigSwings, 5) * 3.5;

  const score =
    decisiveBonus + closenessScore + leadChangeScore + lengthScore + swingBonus;

  return {
    score: Math.round(score * 10) / 10,
    finalGap,
    winnerLife,
    leadChanges,
    turns,
    bigSwings,
  };
}

/**
 * Build share query parameter value: `<seed>-<deckA>-<deckB>-<firstSeat>`.
 */
export function encodeShareSpec({ seed, decks, startingSeat }) {
  const s = String(seed).replace(/[^0-9]/g, "") || "0";
  const a = String(decks[0]);
  const b = String(decks[1]);
  const first = startingSeat === 1 ? 1 : 0;
  return `${s}-${a}-${b}-${first}`;
}

/**
 * Parse `?g=<seed>-<deckA>-<deckB>-<firstSeat>` from a URL search string.
 * Returns null if absent or invalid.
 */
export function parseShareSpec(search, decksList) {
  const params = new URLSearchParams(search || "");
  const raw = params.get("g");
  if (!raw) return null;

  const parts = raw.trim().split("-");
  if (parts.length !== 4) return null;

  const [seed, deckA, deckB, seatStr] = parts;
  if (!/^[0-9]{1,20}$/.test(seed)) return null;
  try {
    const val = BigInt(seed);
    if (val < 0n || val > 18446744073709551615n) return null;
  } catch {
    return null;
  }

  if (seatStr !== "0" && seatStr !== "1") return null;

  const validIds = new Set((decksList || FALLBACK_DECKS).map((d) => d.id));
  if (!validIds.has(deckA) || !validIds.has(deckB)) return null;

  return {
    seed,
    decks: [deckA, deckB],
    startingSeat: Number(seatStr),
  };
}

/**
 * Group identical lands that share the same card name and tapped state
 * into compact stacks with a count badge, preserving first-seen order.
 */
export function groupLandStacks(lands) {
  const stacks = [];
  const byKey = new Map();
  for (const perm of lands) {
    const hasUniqueState =
      perm.attacking ||
      typeof perm.blocking === "number" ||
      perm.damage > 0 ||
      (perm.counters && Object.keys(perm.counters).length > 0);
    const key = hasUniqueState
      ? `unique:${perm.id}`
      : `${perm.card}|${perm.tapped ? "1" : "0"}`;
    const existing = byKey.get(key);
    if (existing) {
      existing.items.push(perm);
      existing.count++;
    } else {
      const stack = {
        key,
        card: perm.card,
        tapped: perm.tapped,
        lead: perm,
        items: [perm],
        count: 1,
      };
      byKey.set(key, stack);
      stacks.push(stack);
    }
  }
  return stacks;
}

const ENGINE_LIMIT_TOKENS = new Set([
  "max_decisions",
  "decision_limit",
  "decision_cap",
  "max_steps",
  "step_limit",
  "step_cap",
  "max_turns",
  "turn_limit",
  "turn_cap",
  "max_actions",
  "action_limit",
  "truncated",
  "limit_reached",
  "step_limit_reached",
  "decision_limit_reached",
  "turn_limit_reached",
  // The kernel's own cap reasons (rl_session.rs), sent as "<token>:<limit>".
  "physical_decision_cap_reached",
  "policy_step_cap_reached",
]);

const DRAW_REASON_TOKENS = new Set([
  "draw",
  "game_over",
  "rules_draw",
  "simultaneous_loss",
  "draw_by_rules",
]);

/**
 * Classify a non-winner terminal reason strictly by structured prefix / exact
 * reason token so diagnostic text (e.g. "fail_closed:...Escape...") is never
 * misclassified by substring matches.
 */
export function classifyNonWinnerReason(rawReason) {
  const r = String(rawReason || "").trim().toLowerCase();
  if (!r) return "other";

  // 1. Structured safety-halt prefix first (before checking any other token).
  if (r.startsWith("fail_closed:") || r === "fail_closed" || r === "halted" || r === "halt") {
    return "halt";
  }

  // 2. Exact structured reason token before any ':' diagnostic payload.
  const colonIdx = r.indexOf(":");
  const token = (colonIdx === -1 ? r : r.slice(0, colonIdx)).trim();

  if (DRAW_REASON_TOKENS.has(r) || DRAW_REASON_TOKENS.has(token)) {
    return "draw";
  }
  if (ENGINE_LIMIT_TOKENS.has(r) || ENGINE_LIMIT_TOKENS.has(token)) {
    return "limit";
  }
  if (token === "error" || token === "abort" || token === "aborted") {
    return "halt";
  }
  return "other";
}

/**
 * Format the Game-Over banner headline honestly from winner + result.reason,
 * distinguishing true draws from games stopped at an engine limit or halt.
 */
export function formatGameResultHeadline(trace, deckNames) {
  const winner = trace?.result?.winner;
  if (winner === 0 || winner === 1) {
    const deckName = Array.isArray(deckNames) ? deckNames[winner] : trace.decks?.[winner] || "";
    return `${SEAT_LABELS[winner]} (${deckName}) wins`;
  }
  const kind = classifyNonWinnerReason(trace?.result?.reason);
  if (kind === "draw") return "Game ended in a draw";
  if (kind === "limit") return "Game stopped at engine limit";
  if (kind === "halt") return "Game stopped by engine safety halt";
  return "Game ended without a winner";
}

/**
 * Describe how a game ended using strictly observed state changes (life change,
 * stack resolution, poison, empty library, or terminal reason), without
 * inferring damage attribution across attackers or blockers.
 */
export function describeFinalBlow(trace, deckNames) {
  const frames = trace?.frames || [];
  if (!frames.length) return "Game ended.";

  const last = frames[frames.length - 1];
  const prev = frames.length >= 2 ? frames[frames.length - 2] : null;
  const winner = trace.result?.winner;
  const loser = winner === 0 ? 1 : winner === 1 ? 0 : null;
  const life = trace.result?.life || [last.state.players[0].life, last.state.players[1].life];
  const turn = trace.result?.turn || last.turn;
  const rawReason = String(trace.result?.reason || "").trim();
  const r = rawReason.toLowerCase();
  const lifePart = `Final life: ${life[0]} to ${life[1]} on Turn ${turn}.`;

  // Non-decisive terminal outcomes (winner === null): classify structurally
  if (winner !== 0 && winner !== 1) {
    const kind = classifyNonWinnerReason(rawReason);
    if (kind === "draw") {
      return `The game ended in a draw on Turn ${turn}. Final life: ${life[0]} to ${life[1]}.`;
    }
    if (kind === "limit") {
      const decisions = trace.result?.decisions ?? frames.length;
      const reasonTag = rawReason ? `${rawReason}, ` : "";
      return `Stopped at the engine's cap (${reasonTag}${decisions} decisions) on Turn ${turn}. Final life: ${life[0]} to ${life[1]}.`;
    }
    if (kind === "halt") {
      return `The engine halted this game (${rawReason}) on Turn ${turn}. Final life: ${life[0]} to ${life[1]}.`;
    }
    return rawReason
      ? `Game ended without a winner (${rawReason}) on Turn ${turn}. Final life: ${life[0]} to ${life[1]}.`
      : `Game ended without a winner on Turn ${turn}. Final life: ${life[0]} to ${life[1]}.`;
  }

  // Observed life change on the final frame (never inferring damage attribution)
  const prevLoserLife = prev ? prev.state.players[loser].life : null;
  const finalLoserLife = last.state.players[loser].life;
  const lifeChanged = prevLoserLife !== null && prevLoserLife !== finalLoserLife;

  // 1. Stack spell/trigger resolved as the losing seat dropped to 0 or less
  if (
    prev &&
    prev.state.stack.length > 0 &&
    last.state.stack.length === 0 &&
    lifeChanged &&
    finalLoserLife <= 0
  ) {
    const topItem = prev.state.stack[prev.state.stack.length - 1];
    const sourceOwner = SEAT_LABELS[topItem.controller] || "Basilisk";
    return `${SEAT_LABELS[loser]} went from ${prevLoserLife} to ${finalLoserLife} life as ${sourceOwner}'s ${prettifyEngineText(topItem.label)} resolved. ${lifePart}`;
  }

  // 2. Combat step ended as the losing seat dropped to 0 or less
  if (last.phase.toLowerCase() === "combat" && lifeChanged && finalLoserLife <= 0) {
    return `${SEAT_LABELS[loser]} went from ${prevLoserLife} to ${finalLoserLife} life in Turn ${turn} combat. Final life: ${life[0]} to ${life[1]}.`;
  }

  // 3. Any other observed final-frame life drop to 0 or less
  if (lifeChanged && finalLoserLife <= 0) {
    return `${SEAT_LABELS[loser]} went from ${prevLoserLife} to ${finalLoserLife} life on Turn ${turn}. Final life: ${life[0]} to ${life[1]}.`;
  }

  // 4. Other observed terminal conditions
  if (life[loser] <= 0) {
    return `${SEAT_LABELS[loser]} finished at ${life[loser]} life on Turn ${turn}. Final life: ${life[0]} to ${life[1]}.`;
  }
  if (last.state.players[loser].poison >= 10) {
    return `${SEAT_LABELS[loser]} reached ${last.state.players[loser].poison} poison counters on Turn ${turn}. ${lifePart}`;
  }
  if (last.state.players[loser].library === 0 && !r.includes("concede")) {
    return `${SEAT_LABELS[loser]} lost with an empty library on Turn ${turn}. ${lifePart}`;
  }
  if (r.includes("concede")) {
    return `${SEAT_LABELS[loser]} conceded on Turn ${turn}. ${lifePart}`;
  }

  void deckNames;
  return `${SEAT_LABELS[winner]} won on Turn ${turn}. ${lifePart}`;
}

/**
 * Format duration in milliseconds cleanly (e.g. "420 ms" or "2.1 s").
 */
export function formatDurationMs(ms) {
  if (!Number.isFinite(ms) || ms <= 0) return "< 1 ms";
  if (ms < 1000) return `${Math.round(ms)} ms`;
  return `${(ms / 1000).toFixed(1)} s`;
}
