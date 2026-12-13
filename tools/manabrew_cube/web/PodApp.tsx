// Use Pixi's CSP-compatible shader and buffer implementations.
import "pixi.js/unsafe-eval";
import { I18nProvider } from "@lingui/react";
import { ThemeProvider } from "next-themes";
import { createMemoryRouter, RouterProvider } from "react-router-dom";
import { Button } from "@/components/ui/button";
import { TooltipProvider } from "@/components/ui/tooltip";
import { Toaster } from "@/components/ui/sonner";
import { LimitedTableSurface } from "@/components/limited/LimitedTableSurface";
import { useApplyTheme } from "@/hooks/useTheme";
import { useVisualViewport } from "@/hooks/useVisualViewport";
import { i18n } from "@/i18n/i18n";
import { useState } from "react";
import { usePod, opponent, verdict, type Frame } from "./pod";
import { Draft } from "./Draft";
import { Build } from "./Build";
import { Table } from "./TableView";
import { Standings } from "./Standings";
import "./pod.css";

function podTitle(frame: Frame) {
  switch (frame.event) {
    case "pick":
      return "Pack " + (frame.view.round + 1) + " / 3 · Pick " + (frame.view.pick + 1) + " / 15";
    case "build":
      return "Build your deck";
    case "complete":
      return "Final standings";
    case "stopped":
      return "Pod stopped";
    case "scoring":
      return "Waiting for the other tables";
    case "opening":
    case "decision":
      return frame.round
        ? "Round " + (frame.round.round + 1) + " / 3 · vs Seat " + (opponent(frame.round) + 1)
        : "";
    default:
      return "Starting";
  }
}

function Pod() {
  const { frame, busy, offline, submit } = usePod();
  const [acknowledged, setAcknowledged] = useState(0);
  const [dismissed, setDismissed] = useState(-1);
  if (offline || !frame) {
    return (
      <main className="pod-center">
        <p role="status">{offline || "Preparing your Cube pod…"}</p>
        {offline && (
          <Button variant="primary" onClick={() => location.reload()}>
            Reconnect
          </Button>
        )}
      </main>
    );
  }
  const intermission =
    frame.event === "opening" &&
    frame.view.opening.mulligans_taken === 0 &&
    frame.results.length > acknowledged;
  const playing = !intermission && (frame.event === "opening" || frame.event === "decision");
  const results = frame.results.map(verdict);
  const label = frame.seat_package?.startsWith("Shakedown")
    ? "Shakedown draft · Random play"
    : "Uniform stand-ins";
  return (
    <div className="pod-shell">
      <header className="pod-header">
        <span className="pod-brand">
          <img src="/favicon.svg" alt="" /> Manabrew <span>Cube</span>
        </span>
        <strong aria-live="polite">{intermission ? "Round complete" : podTitle(frame)}</strong>
        <div className="pod-meta">
          {results.length > 0 && <span>{results.map((r) => r[0]).join(" · ")}</span>}
          {frame.seat_package && <span title={frame.seat_package}>{label}</span>}
        </div>
      </header>
      {frame.message && dismissed !== frame.revision && (
        <div role="alert" className="pod-error">
          {frame.message}
          <Button size="sm" variant="ghost" onClick={() => setDismissed(frame.revision)}>
            Dismiss
          </Button>
        </div>
      )}
      <main className="pod-main" aria-busy={busy}>
        {frame.event === "stopped" ? (
          <div className="pod-center">
            <h1>Session stopped</h1>
            <p>
              The engine could not finish this pod. Check the local launcher. The operator can check
              the private journal.
            </p>
          </div>
        ) : playing && frame.round ? (
          <Table frame={frame} round={frame.round} busy={busy} submit={submit} />
        ) : intermission || frame.event === "complete" || frame.event === "scoring" ? (
          <Standings frame={frame} next={() => setAcknowledged(frame.results.length)} />
        ) : (
          <LimitedTableSurface className="px-4 pb-3 sm:px-6 lg:px-8">
            {frame.event === "pick" && (
              <Draft
                session={frame.session}
                seat={frame.human_chair}
                view={frame.view}
                busy={busy}
                submit={submit}
              />
            )}
            {frame.event === "build" && (
              <Build session={frame.session} view={frame.view} busy={busy} submit={submit} />
            )}
          </LimitedTableSurface>
        )}
      </main>
    </div>
  );
}

// A data router keeps the client's existing game navigation guards active.
// Refreshing the single URL reattaches to the same human chair.
const router = createMemoryRouter([{ path: "*", element: <Pod /> }]);

function Appearance() {
  useApplyTheme();
  useVisualViewport();
  return (
    <TooltipProvider delayDuration={120}>
      <RouterProvider router={router} />
      <Toaster />
    </TooltipProvider>
  );
}

export default function PodApp() {
  return (
    <I18nProvider i18n={i18n}>
      <ThemeProvider attribute="class" defaultTheme="dark">
        <Appearance />
      </ThemeProvider>
    </I18nProvider>
  );
}
