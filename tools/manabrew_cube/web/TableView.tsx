import { useLayoutEffect, useRef, useState } from "react";
import Game from "@/views/Game";
import { applySnapshot, applyState, applyPrompt } from "@/stores/gameStore.constants";
import { useGameStore } from "@/stores/useGameStore";
import { usePromptPreferencesStore } from "@/stores/usePromptPreferencesStore";
import { useGameUIStore } from "@/stores/useGameUIStore";
import { Button } from "@/components/ui/button";
import {
  Dialog,
  DialogContent,
  DialogHeader,
  DialogTitle,
  DialogDescription,
  DialogFooter,
} from "@/components/ui/dialog";
import { interaction } from "./decisions";
import { table, player, type Decision, type Opening } from "./table";
import type { Frame, Round, Submit } from "./pod";

type PlayFrame = Extract<Frame, { event: "opening" | "decision" }>;
interface Props {
  frame: PlayFrame;
  round: Round;
  busy: boolean;
  submit: Submit;
}

export function Table({ frame, round, busy, submit }: Props) {
  const gameId = frame.session + "-" + round.round;
  const [ready, setReady] = useState(false);
  const [confirming, setConfirming] = useState(false);
  const paused = useRef(false);
  useLayoutEffect(() => {
    paused.current = busy || confirming;
  }, [busy, confirming]);
  useLayoutEffect(() => {
    const store = useGameStore;
    const previous = store.getState();
    const preferences = usePromptPreferencesStore.getState();
    preferences.setFullControl(true);
    useGameUIStore.getState().resetAll();
    store.setState({
      gameView: null,
      isGameActive: true,
      gameConfig: { formatId: "draft", startingLife: 20 },
      myPlayerSlot: player(round.human_seat),
      isHost: true,
      isMultiplayer: false,
      currentPrompt: null,
      deferredQueue: [],
      isFlashing: false,
      isWaitingForResponse: false,
    });
    return () => {
      store.setState(previous, true);
      preferences.setFullControl(preferences.fullControl);
      useGameUIStore.getState().resetAll();
    };
  }, [gameId, round.human_seat]);
  useLayoutEffect(() => {
    const { getState, setState } = useGameStore;
    const board = table(frame.view, round, gameId);
    const { prompt, respond } = interaction(frame.view, board, frame.revision, submit);
    const confirm = async () => setConfirming(true);
    setState({
      // The board's global shortcuts and timed passes bypass DOM inertness.
      respond: async (output) => {
        if (!paused.current) await respond(output);
      },
      concede: confirm,
      endGame: confirm,
      currentPrompt: null,
    });
    applyState(board, "Cube", setState, getState);
    // A fixed-seat frame already contains the resulting board and decision.
    // Do not expose the next choice over the previous board during a turn flash.
    const queue = getState().deferredQueue;
    if (queue.length) {
      setState({ deferredQueue: [] });
      for (const snapshot of queue)
        applySnapshot({ ...snapshot, transitions: [] }, setState, getState);
    }
    if (prompt) applyPrompt(prompt, "Cube", setState, getState);
    setConfirming(false);
    setReady(true);
  }, [frame, gameId, round, submit]);
  const opening = frame.event === "opening" ? frame.view.opening : null;
  return (
    <div className="pod-table">
      <div className="pod-board" inert={busy || confirming}>
        {ready && <Game />}
      </div>
      <aside className="pod-menu" aria-label="Game decisions">
        {frame.event === "decision" && (
          <Menu key={frame.revision} decision={frame.view} submit={submit} busy={busy} />
        )}
        {opening && (
          <div className="pod-list">
            <h2>Opening hand</h2>
            <span>
              {opening.human_seat === opening.starting_player ? "You play first" : "You draw first"}{" "}
              · {opening.mulligans_taken} {opening.mulligans_taken === 1 ? "mulligan" : "mulligans"}
            </span>
            <Hand key={frame.revision} opening={opening} busy={busy} submit={submit} />
          </div>
        )}
        <Button size="sm" variant="ghost" disabled={busy} onClick={() => setConfirming(true)}>
          Concede game
        </Button>
      </aside>
      <Dialog open={confirming} onOpenChange={setConfirming}>
        <DialogContent className="max-w-sm">
          <DialogHeader>
            <DialogTitle>Concede this game?</DialogTitle>
            <DialogDescription>
              This counts as a loss for round {round.round + 1}.
            </DialogDescription>
          </DialogHeader>
          <DialogFooter>
            <Button variant="primary" onClick={() => setConfirming(false)}>
              Keep playing
            </Button>
            <Button variant="secondary" disabled={busy} onClick={() => submit({ kind: "concede" })}>
              Confirm concession
            </Button>
          </DialogFooter>
        </DialogContent>
      </Dialog>
    </div>
  );
}

function Hand({
  opening,
  busy,
  submit,
}: {
  opening: Opening["opening"];
  busy: boolean;
  submit: Submit;
}) {
  const [order, setOrder] = useState<number[]>([]);
  const bottom = opening.phase === "bottom";
  if (!bottom)
    return (
      <>
        <ul>
          {opening.hand.map((card) => (
            <li key={card.index}>{card.name}</li>
          ))}
        </ul>
        {opening.can_keep && (
          <Button variant="primary" disabled={busy} onClick={() => submit({ kind: "keep" })}>
            Keep
          </Button>
        )}
        {opening.can_mulligan && (
          <Button variant="secondary" disabled={busy} onClick={() => submit({ kind: "mulligan" })}>
            Mulligan
          </Button>
        )}
      </>
    );
  const ready = order.length === opening.required_bottom;
  return (
    <>
      <p>Choose {opening.required_bottom} here in order. The last card goes on the bottom.</p>
      {opening.hand.map(({ name, index }) => {
        const at = order.indexOf(index);
        return (
          <button
            key={index}
            aria-pressed={at !== -1}
            disabled={busy || (ready && at === -1)}
            onClick={() =>
              setOrder(at !== -1 ? order.filter((other) => other !== index) : [...order, index])
            }
          >
            {at !== -1 && <b>{at + 1} · </b>}
            {name}
          </button>
        );
      })}
      <Button
        variant="primary"
        disabled={busy || !ready}
        onClick={() => submit({ kind: "bottom", order })}
      >
        Put back {opening.required_bottom}
      </Button>
    </>
  );
}

function VisibleCards({ decision }: { decision: Decision }) {
  const me = decision.human_seat === "p0" ? 0 : 1;
  const board = decision.public;
  const line = ({ name, handle }: Decision["hand"][number]) => name + " [" + handle + "]";
  return (
    <details className="pod-visible">
      <summary>Card references</summary>
      <h3>Your hand</h3>
      {decision.hand.map((card) => (
        <p key={card.handle}>{line(card)}</p>
      ))}
      {board.battlefield.map(
        (cards, i) =>
          cards.length > 0 && (
            <div key={i}>
              <h3>{i === me ? "Your" : "Their"} battlefield</h3>
              {cards.map((c) => (
                <p key={c.stable.handle}>
                  {line(c.stable)}
                  {c.tapped && " · Tapped"}
                  {c.characteristics.type_flags.creature &&
                    " · " +
                      c.characteristics.effective_power +
                      "/" +
                      c.characteristics.effective_toughness}
                  {c.damage > 0 && " · " + c.damage + " damage"}
                </p>
              ))}
            </div>
          ),
      )}
      {board.stack.length > 0 && <h3>Stack</h3>}
      {board.stack.map((item) => (
        <p key={item.stack_index}>
          {line(item.source)}
          {item.is_copy && " · Copy"}
        </p>
      ))}
    </details>
  );
}

function PhasedOut({ decision }: { decision: Decision }) {
  const rows = decision.public.phased_out;
  if (!rows?.length) return null;
  const counters: Record<string, string> = { plus1_plus1: "+1/+1", minus1_minus1: "-1/-1" };
  const label = (ref: Decision["hand"][number]) => ref.name + " [" + ref.handle + "]";
  return (
    <section aria-label="Phased out">
      <h3>Phased out</h3>
      {rows.map(({ card, phased_out_with, phases_in_attached_to }) => (
        <p key={card.stable.handle}>
          {label(card.stable)}
          {card.stable.controller === decision.human_seat ? " · Yours" : " · Theirs"}
          {card.is_token && " · Token"}
          {card.tapped && " · Tapped"}
          {card.damage > 0 && " · " + card.damage + " damage"}
          {Object.entries(card.counters).map(([name, count]) =>
            count ? (
              <span key={name}> · {count} {counters[name] ?? name.replaceAll("_", " ")} counters</span>
            ) : null,
          )}
          {phased_out_with && " · Phased out with " + label(phased_out_with)}
          {phases_in_attached_to && " · Returns attached to " + label(phases_in_attached_to)}
        </p>
      ))}
    </section>
  );
}

function Menu({ decision, busy, submit }: { decision: Decision; busy: boolean; submit: Submit }) {
  const [filter, setFilter] = useState("");
  const [limit, setLimit] = useState(100);
  const options = decision.actions.filter((a) =>
    a.label.toLowerCase().includes(filter.toLowerCase()),
  );
  const other = decision.human_seat === "p0" ? 1 : 0;
  const known = decision.known_hand[other].map((c) => c.stable.name);
  const combat = decision.context.private_combat_selection;
  const choices = decision.search?.cards ?? [];
  return (
    <>
      <h2>
        Legal actions <span>{decision.actions.length}</span>
      </h2>
      {combat && (
        <p>
          Choosing for {combat.current_candidate.name} [{combat.current_candidate.handle}]
        </p>
      )}
      {combat && combat.selected.length > 0 && (
        <p>Selected · {combat.selected.map((c) => c.name).join(", ")}</p>
      )}
      {choices.length > 0 && (
        <details>
          <summary>Searchable cards ({choices.length})</summary>
          {choices.map(({ stable }) => (
            <p key={stable.handle}>
              {stable.name} [{stable.handle}]
            </p>
          ))}
        </details>
      )}
      {known.length > 0 && <p>Revealed · {known.join(", ")}</p>}
      {decision.known_library.map(
        (cards, i) =>
          cards.length > 0 && (
            <details key={i}>
              <summary>{i === other ? "Their" : "Your"} known library cards</summary>
              {cards.map(({ card, position }) => (
                <p key={position}>
                  {position + 1} · {card.stable.name}
                </p>
              ))}
            </details>
          ),
      )}
      {decision.known_face_down.map(({ object, name }) => (
        <p key={object.handle}>
          Face down [{object.handle}] · {name}
        </p>
      ))}
      {decision.restricted_mana.map((mana, i) =>
        mana.map((m, j) => (
          <p key={i + "-" + j}>
            {i === other ? "Their" : "Your"} {m.color} from {m.source_name} ·{" "}
            {m.restriction.replace(/([a-z])([A-Z])/g, "$1 $2")}
          </p>
        )),
      )}
      <PhasedOut decision={decision} />
      <VisibleCards decision={decision} />
      {decision.actions.length > 8 && (
        <input
          aria-label="Filter actions"
          type="search"
          placeholder="Filter actions"
          value={filter}
          onChange={(e) => {
            setFilter(e.target.value);
            setLimit(100);
          }}
        />
      )}
      <div className="pod-list">
        {options.slice(0, limit).map((a) => (
          <button
            key={a.action_index}
            disabled={busy}
            data-pass={a.label === "Pass priority"}
            onClick={() => submit({ kind: "action", action_index: a.action_index })}
          >
            {a.label}
          </button>
        ))}
        {!options.length && <span>No matching actions</span>}
        {options.length > limit && (
          <Button size="sm" variant="secondary" onClick={() => setLimit(limit + 100)}>
            Show more
          </Button>
        )}
      </div>
    </>
  );
}
