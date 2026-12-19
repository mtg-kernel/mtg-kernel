// A destination only authorizes consecutive *offered* priority passes.
// Never infer a pass from its menu position, from mana or from a phase.
const phases = ["untap", "upkeep", "draw", "main1", "begin_combat", "declare_attackers",
  "declare_blockers", "combat_damage", "end_combat", "main2", "end", "cleanup"];
const position = phase => phases.indexOf(phase);
export const stops = [
  ["untap", "Start"], ["main1", "Main 1"], ["begin_combat", "Combat"], ["main2", "Main 2"], ["end", "End"],
];
export const stage = phase => stops.findLastIndex(([start]) => position(start) <= position(phase));
export const passAction = frame => !frame?.opening && frame?.prompt?.actions.find(a => a.label === "Pass priority");

export const passDelay = (automatic, canAutoPass) =>
  automatic === "destination" ? 120 : automatic === "mana" && canAutoPass ? 900 : 0;

export function passOptions(frame, manual = false) {
  if (!passAction(frame)) return [];
  const { phase, stack, active_player } = frame.prompt.state.public;
  const once = { target: "once", label: "Pass once" };
  if (stack.length || position(phase) < 0) return [once];
  const mine = active_player === "p0";
  const options = [
    { target: "main1", label: "To main" },
    { target: "begin_combat", label: "To combat" },
    { target: "main2", label: "To main 2" },
    { target: "end", label: "To end step" },
  ].filter(({ target }) => position(target) > position(phase));
  options.push({ target: "turn", label: mine ? "End turn" : "My turn" }, once);
  // Preserve each response window when creatures are fighting.
  const fighting = frame.prompt.state.public.combat.ordered_attackers.length > 0;
  let preferred = options[0].target;
  if (!mine && stage(phase) < 4) preferred = "end";
  if (frame.canAutoPass && (!mine || phase === "main1" || phase === "main2")) preferred = "turn";
  if (manual || fighting) preferred = "once";
  return [options.find(o => o.target === preferred), ...options.filter(o => o.target !== preferred)];
}

// The same card can acquire a different public handle in each prompt.
// Compare visible facts, never identities from a replay or a hidden zone.
function boardState(field) {
  const cards = rows => rows.map(c => [c.stable.name, c.face_index, c.tapped, c.damage, c.counters]);
  return JSON.stringify([field.life_totals, field.battlefield.map(cards), field.graveyards.map(cards), cards(field.exile)]);
}

export function keepPassing(before, after, target) {
  if (!passAction(before) || !passAction(after)) return false;
  const a = before.prompt.state.public;
  const b = after.prompt.state.public;
  if (a.turn !== b.turn || a.active_player !== b.active_player || a.stack.length || b.stack.length) return false;
  if (position(a.phase) < 0 || position(b.phase) <= position(a.phase)) return false;
  if (target !== "turn" && position(b.phase) >= position(target)) return false;
  if (b.combat.ordered_attackers.length && ["declare_attackers", "declare_blockers"].includes(b.phase)) return false;
  return boardState(a) === boardState(b);
}
