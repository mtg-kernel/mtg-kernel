import { useMemo } from "react";
import { DraftWorkspace } from "@/components/limited/DraftWorkspace";
import type { DraftCard, DraftState } from "@/types/limited";
import type { Card, PickView, Submit } from "./pod";

export function toDraftCard(card: Card): DraftCard {
  return { id: String(card.id), name: card.name, setCode: "", cardNumber: "" };
}

interface Props {
  session: string;
  seat: number;
  view: PickView;
  busy: boolean;
  submit: Submit;
}

export function Draft({ session, seat, view, busy, submit }: Props) {
  const draft = useMemo<DraftState>(
    () => ({
      sessionId: session,
      revision: view.pool.length,
      round: view.round + 1,
      totalRounds: 3,
      pickNumber: view.pick + 1,
      packSize: 15,
      currentPack: view.pack.map(toDraftCard),
      pickedPile: view.pool.map(toDraftCard),
      seatSummaries: [],
      isRoundOver: false,
      isComplete: false,
      awaitingHuman: true,
      picksPerPass: 1,
      picksRemainingInPack: 1,
      passDirection: view.direction,
    }),
    [view, session],
  );

  return (
    <>
      <div className="pod-progress" aria-label="Draft progress">
        <span>Seat {seat + 1} of 8</span>
        <progress value={view.pool.length} max={45} aria-label="Cards drafted" />
        <span>
          {view.pool.length} / 45 · Pass {view.direction}
        </span>
      </div>
      <DraftWorkspace
        draft={draft}
        viewerSeat={seat}
        pickPending={busy}
        onPick={(card) => submit({ kind: "pick", card: Number(card.id) })}
      />
      <details className="pod-cards">
        <summary>Pack list and card text</summary>
        <ul>
          {view.pack.map((card) => (
            <li key={card.id}>
              <button disabled={busy} onClick={() => submit({ kind: "pick", card: card.id })}>
                Pick {card.name}
              </button>
              {card.text && <span>{card.text}</span>}
            </li>
          ))}
        </ul>
      </details>
    </>
  );
}
