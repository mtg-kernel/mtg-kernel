import { useMemo, useState } from "react";
import LimitedDeckBuilder from "@/components/limited/LimitedDeckBuilder";
import { useLimitedBuildStore } from "@/components/limited/useLimitedBuildStore";
import { Button } from "@/components/ui/button";
import type { DraftCard } from "@/types/limited";
import { toDraftCard } from "./Draft";
import type { BuildView, Card, Submit } from "./pod";

interface Props {
  session: string;
  view: BuildView;
  busy: boolean;
  submit: Submit;
}

export function Build({ session, view, busy, submit }: Props) {
  const pool = useMemo(() => view.pool.map(toDraftCard), [view.pool]);
  const [main, setMain] = useState<DraftCard[]>([]);
  const basicIds = new Map(view.basics.map((c) => [c.name, c.id]));
  const ids = main.map((c) => basicIds.get(c.name) ?? Number(c.id));
  const drafted = new Map(pool.map((card) => [card.id, card.name]));
  const nonbasics = main.filter((card) => !basicIds.has(card.name));
  const canPlay =
    !busy &&
    ids.length === 40 &&
    nonbasics.every((card) => drafted.get(card.id) === card.name) &&
    new Set(nonbasics.map((card) => card.id)).size === nonbasics.length;

  function adjust(card: Card, delta: number) {
    useLimitedBuildStore.getState().edit(session, (allocation) => {
      if (delta > 0) {
        const land = { ...toDraftCard(card), id: crypto.randomUUID() };
        return {
          ...allocation,
          basics: [...allocation.basics, land],
          mainIds: [...allocation.mainIds, land.id],
        };
      }
      const land = allocation.basics.find(
        (b) => b.name === card.name && allocation.mainIds.includes(b.id),
      );
      if (!land) return allocation;
      return {
        ...allocation,
        basics: allocation.basics.filter((b) => b.id !== land.id),
        mainIds: allocation.mainIds.filter((id) => id !== land.id),
      };
    });
  }

  return (
    <>
      <div className="pod-build">
        <div className="pod-lands" role="group" aria-label="Basic lands">
          {view.basics.map((land) => {
            const count = main.filter((card) => card.name === land.name).length;
            return (
              <div key={land.id}>
                <button
                  disabled={!count || busy}
                  aria-label={"Remove " + land.name}
                  onClick={() => adjust(land, -1)}
                >
                  −
                </button>
                <span>
                  {land.name} <b>{count}</b>
                </span>
                <button
                  disabled={busy}
                  aria-label={"Add " + land.name}
                  onClick={() => adjust(land, 1)}
                >
                  +
                </button>
              </div>
            );
          })}
        </div>
        <span role="status" title="Exactly 40 cards are required">
          {main.length} / 40
        </span>
        <Button
          variant="primary"
          size="sm"
          disabled={!canPlay}
          onClick={() => submit({ kind: "build", cards: ids })}
        >
          Play round 1
        </Button>
      </div>
      <div className="min-h-0 flex-1">
        <LimitedDeckBuilder
          sessionKey={session}
          pool={pool}
          format="draft"
          targetMainSize={40}
          defaultDeckName="Cube pod"
          onChange={(deck) => setMain(deck.main)}
        />
      </div>
    </>
  );
}
