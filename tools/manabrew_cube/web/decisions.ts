import type { AvailableAction, CardDto, GameViewDto, Prompt, PromptOutput } from "@/protocol";
import { player, type Decision, type Opening } from "./table";
import type { Submit } from "./pod";

// Card handles are local to one projection. A shortcut is optional. The
// complete legal menu and the submitted indices always come from the engine.
function shortcuts(view: Decision, revision: number): AvailableAction[] {
  const actions: AvailableAction[] = [];
  const visible = [
    ...view.hand,
    ...view.public.battlefield.flat().map((c) => c.stable),
    ...view.public.graveyards.flat().map((c) => c.stable),
    ...view.public.exile.map((c) => c.stable),
  ];
  for (const { label, action_index } of view.actions) {
    const id = revision + "/" + action_index;
    const source = visible.find((card) => {
      const name = card.name + " [" + card.handle + "]";
      return (
        label === "Play " + name + " as your land for the turn" ||
        label === "Begin casting " + name ||
        label.startsWith("Activate " + name + ":") ||
        label.startsWith("Tap " + name + ":")
      );
    });
    if (!source) continue;
    if (label.startsWith("Play ") || label.startsWith("Begin casting ")) {
      actions.push({ id, type: "cast", cardId: source.handle, label, mode: { type: "normal" } });
    } else {
      actions.push({
        id,
        type: "activateAbility",
        cardId: source.handle,
        abilityIndex: action_index,
        description: label,
        isManaAbility: label.includes(": add {"),
      });
    }
  }
  return actions;
}

export function interaction(
  view: Decision | Opening,
  board: GameViewDto,
  revision: number,
  submit: Submit,
): { prompt: Prompt | null; respond: (output: PromptOutput["output"]) => Promise<void> } {
  const identity = {
    promptId: String(revision),
    decidingPlayerId: player("opening" in view ? view.opening.human_seat : view.human_seat),
  };
  if ("opening" in view) {
    const o = view.opening;
    const hand = board.zones.find(
      (zone) => zone.zone === "hand" && zone.ownerId === player(o.human_seat),
    );
    const cards: CardDto[] =
      hand?.cards.flatMap((c) => (c.visibility === "visible" ? [c] : [])) ?? [];
    const handCardIds = cards.map((c) => c.id);
    const prompt: Prompt =
      o.phase === "bottom"
        ? {
            ...identity,
            input: { type: "mulliganPutBack", handCardIds, cards, count: o.required_bottom },
          }
        : {
            ...identity,
            input: { type: "mulligan", handCardIds, mulliganCount: o.mulligans_taken },
          };
    return {
      prompt,
      respond: async (output) => {
        if (o.phase === "bottom" && output.type === "mulliganPutBackDecision") {
          const order = output.cardIds.map((id) => o.hand[handCardIds.indexOf(id)]?.index);
          await submit({ kind: "bottom", order });
        }
        if (
          o.phase === "mulligan" &&
          output.type === "mulliganDecision" &&
          (output.keep ? o.can_keep : o.can_mulligan)
        ) {
          await submit({ kind: output.keep ? "keep" : "mulligan" });
        }
      },
    };
  }
  const pass = view.actions.find((action) => action.label === "Pass priority");
  const actions = shortcuts(view, revision);
  // An incomplete chooseAction list can trigger Manabrew's mana-only auto-pass.
  // For every other decision use the engine's exact ordered options instead.
  if (!pass || actions.length + 1 !== view.actions.length) {
    return {
      prompt: {
        ...identity,
        input: {
          type: "chooseFromSelection",
          presentation: { title: "Choose an action", targets: [] },
          minTotal: 1,
          maxTotal: 1,
          options: view.actions.map(({ label }) => ({ label, weight: 1, canRepeat: false })),
        },
      },
      respond: async (output) => {
        if (output.type !== "selectionDecision" || output.chosenIndices.length !== 1) return;
        const choice = view.actions[output.chosenIndices[0]];
        if (choice) await submit({ kind: "action", action_index: choice.action_index });
      },
    };
  }
  return {
    prompt: { ...identity, input: { type: "chooseAction", actions } },
    respond: async (output) => {
      if (output.type === "pass") {
        await submit({ kind: "action", action_index: pass.action_index });
      } else if (output.type === "act" && actions.some((a) => a.id === output.actionId)) {
        await submit({ kind: "action", action_index: Number(output.actionId.split("/")[1]) });
      }
    },
  };
}
