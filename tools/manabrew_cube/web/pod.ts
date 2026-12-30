import { useCallback, useEffect, useRef, useState } from "react";
import type { Decision, Opening } from "./table";

export type Seat = "p0" | "p1";
export type Card = { id: number; name: string; text: string | null };
export type PickView = {
  round: number;
  pick: number;
  direction: "left" | "right";
  pool: Card[];
  pack: Card[];
};
export type BuildView = { pool: Card[]; basics: Card[] };
export type Round = {
  round: number;
  human_seat: Seat;
  play_chair: number;
  draw_chair: number;
};
export type Result = Round & { result: "Draw" | { Win: { winner: Seat } }; reason: string };
export type Frame = {
  revision: number;
  session: string;
  human_chair: number;
  seat_package: string;
  round?: Round;
  standings?: { chair: number; points: number }[];
  results: Result[];
  message: string | null;
} & (
  | { event: "pick"; view: PickView }
  | { event: "build"; view: BuildView }
  | { event: "opening"; view: Opening }
  | { event: "decision"; view: Decision }
  | { event: "waiting" | "scoring" | "complete" | "stopped" }
);
export type Choice =
  | { kind: "pick"; card: number }
  | { kind: "build"; cards: number[] }
  | { kind: "action"; action_index: number }
  | { kind: "bottom"; order: number[] }
  | { kind: "concede" | "keep" | "mulligan" };
export type Submit = (choice: Choice) => Promise<void>;

export function opponent(round: Round) {
  return round.human_seat === "p0" ? round.draw_chair : round.play_chair;
}

export function verdict(game: Result) {
  if (game.result === "Draw") return "Draw";
  return game.result.Win.winner === game.human_seat ? "Win" : "Loss";
}

const tokenKey = "cube-seat";
const token = location.hash.slice(1) || sessionStorage.getItem(tokenKey) || "";
if (location.hash) {
  sessionStorage.setItem(tokenKey, token);
  history.replaceState(null, "", location.pathname);
}

// A refresh only reads the last published snapshot. Retrying a POST could
// apply a previous choice to another pack, round or decision.
export function usePod() {
  const [frame, setFrame] = useState<Frame>();
  const [busy, setBusy] = useState(true);
  const [offline, setOffline] = useState("");
  const locked = useRef(false);
  const revision = useRef(0);
  const request = useCallback(async (choice?: Choice, expected?: number) => {
    if (locked.current || (choice && expected !== revision.current)) return;
    locked.current = true;
    setBusy(true);
    try {
      let payload = choice ? JSON.stringify({ revision: expected, choice }) : undefined;
      for (let attempt = 0; ; attempt++) {
        const response = await fetch("/api/pod", {
          method: payload ? "POST" : "GET",
          body: payload,
          headers: { "Content-Type": "application/json", "X-Pod-Token": token },
          cache: "no-store",
          signal: AbortSignal.timeout(15000),
        });
        if (response.status === 403) {
          setOffline("Open the private link from the pod launcher in this tab.");
          return;
        }
        if (!response.ok && response.status !== 409) throw new Error("Disconnected");
        const next: Frame = await response.json();
        payload = undefined;
        if (next.event !== "waiting") {
          revision.current = next.revision;
          setFrame(next);
        }
        if (next.event !== "waiting" && next.event !== "scoring") break;
        await new Promise((resolve) => setTimeout(resolve, attempt < 5 ? 65 : 400));
      }
    } catch {
      setOffline("The pod connection was interrupted. Reconnect to check your last choice.");
    } finally {
      locked.current = false;
      setBusy(false);
    }
  }, []);
  useEffect(() => {
    void request();
  }, [request]);
  const submit: Submit = useCallback(
    (choice) => request(choice, frame?.revision),
    [request, frame?.revision],
  );
  return { frame, busy, offline, submit };
}
