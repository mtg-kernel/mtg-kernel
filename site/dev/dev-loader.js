/**
 * Development-only loader for ?sample=<name> and ?mock=1.
 * Kept strictly in site/dev/ so production packaging can omit site/dev/
 * completely and nothing on the default shipped path imports it.
 */

import { getMockReadyInfo, playMockGame } from "./mock-engine.js";

const SAMPLE_SLUGS = {
  "spy-faeries": "spy-faeries.json",
  "elves-caw-gates": "elves-caw-gates.json",
  "faeries-affinity": "faeries-affinity.json",
};

export function createMockDriver() {
  return {
    getReadyInfo: getMockReadyInfo,
    playGame: playMockGame,
  };
}

/**
 * Fetch a recorded engine sample trace by short slug (e.g. "spy-faeries")
 * or safe relative JSON path. Checks ../web/engine/samples/ (when served from
 * worktree root at /site/) and ./dev/samples/ (when served from site/).
 */
export async function fetchDevSample(sampleParam) {
  const clean = String(sampleParam || "").trim();
  const candidates = [];

  if (SAMPLE_SLUGS[clean]) {
    const file = SAMPLE_SLUGS[clean];
    candidates.push(`../web/engine/samples/${file}`);
    candidates.push(`./dev/samples/${file}`);
  } else if (/^(\.\/|\.\.\/)[a-zA-Z0-9._/-]+\.json$/.test(clean)) {
    candidates.push(clean);
  } else {
    throw new Error(
      `Unknown sample "${clean}". Expected one of: ${Object.keys(SAMPLE_SLUGS).join(", ")}.`
    );
  }

  let lastErr = "Not found";
  for (const url of candidates) {
    try {
      const resp = await fetch(url, { cache: "no-cache" });
      if (resp.ok) {
        const raw = await resp.json();
        return { raw, source: url.split("/").pop() || clean };
      }
      lastErr = `HTTP ${resp.status} at ${url}`;
    } catch (err) {
      lastErr = err instanceof Error ? err.message : String(err);
    }
  }
  throw new Error(`Could not fetch sample "${clean}" (${lastErr}).`);
}
