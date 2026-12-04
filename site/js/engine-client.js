/**
 * Engine client managing the WebAssembly Web Worker (./engine/worker.js).
 *
 * No automatic fallback to simulated games: if ./engine/ is missing or fails
 * to load, load() rejects with a clear error so the UI shows an error state
 * with a Retry button.
 *
 * The development simulator in ../dev/mock-engine.js is only loaded via
 * dynamic import when explicitly requested with `?mock=1`.
 */

import { adaptReadyInfo, adaptTraceResponse } from "./trace-adapter.js";

// Must match the `tag` field in web/engine/release.json so updated engine and
// bot binaries bypass browser caches on both default and demotape builds.
export const ENGINE_ASSET_VERSION = "web-engine-basilisk3-v1";

const DEFAULT_WORKER_PATH = "./engine/worker.js";
const DEFAULT_WASM_PATH = "./engine/engine.wasm.gz";
const DEFAULT_BOT_PATH = "./engine/basilisk-3.bin";

function resolveRelativeUrl(relPath) {
  return new URL(relPath, window.location.href).href;
}

function withAssetVersion(rawUrl) {
  const url = new URL(rawUrl);
  url.searchParams.set("v", ENGINE_ASSET_VERSION);
  return url.href;
}

/**
 * Resolve absolute URLs for the same-origin worker and for the wasm/bot assets.
 *
 * In the default build, all assets resolve relative to the page under ./engine/.
 * In the demotape build, `<meta name="mtgk-engine-base" content="https://...">`
 * points `wasmUrl` and `botUrl` at the remote CORS-enabled engine base while
 * keeping `worker.js` and `engine.js` same-origin. Both builds append `?v=...`
 * using `ENGINE_ASSET_VERSION`.
 */
function resolveEngineAssetUrls() {
  const workerUrl = resolveRelativeUrl(DEFAULT_WORKER_PATH);
  const meta = document.querySelector('meta[name="mtgk-engine-base"]');
  const rawBase = (meta?.getAttribute("content") || "").trim();
  if (rawBase) {
    const normalizedBase = rawBase.endsWith("/") ? rawBase : `${rawBase}/`;
    return {
      workerUrl,
      wasmUrl: withAssetVersion(new URL("engine.wasm.gz", normalizedBase).href),
      botUrl: withAssetVersion(new URL("basilisk-3.bin", normalizedBase).href),
      remoteBase: normalizedBase,
    };
  }
  return {
    workerUrl,
    wasmUrl: withAssetVersion(resolveRelativeUrl(DEFAULT_WASM_PATH)),
    botUrl: withAssetVersion(resolveRelativeUrl(DEFAULT_BOT_PATH)),
    remoteBase: null,
  };
}

export class EngineClient {
  constructor() {
    this.worker = null;
    this.readyInfo = null;
    this.isMock = false;
    this.loadMs = 0;
    this._mockModule = null;
    this._playQueue = [];
  }

  /**
   * Load the live WebAssembly engine worker (or dev mock when forceMock is true).
   * Rejects on missing assets or worker load failure; never falls back silently.
   */
  async load({ onStatus, forceMock = false } = {}) {
    if (this.readyInfo) return this.readyInfo;
    const t0 = performance.now();

    if (forceMock) {
      onStatus?.("Loading development mock simulator (?mock=1)...");
      try {
        const dev = await import("../dev/dev-loader.js");
        this._mockModule = dev.createMockDriver();
      } catch (err) {
        const msg = err instanceof Error ? err.message : String(err);
        throw new Error(`Development mock module could not be loaded: ${msg}`);
      }
      await delay(180);
      this.isMock = true;
      this.loadMs = Math.round(performance.now() - t0);
      this.readyInfo = adaptReadyInfo(this._mockModule.getReadyInfo());
      return this.readyInfo;
    }

    const { workerUrl, wasmUrl, botUrl } = resolveEngineAssetUrls();

    onStatus?.("Checking WebAssembly engine bundle...");
    const probe = await this._probeWorker(workerUrl);
    if (!probe.ok) {
      throw new Error(probe.message);
    }

    onStatus?.("Downloading WebAssembly rules engine and Basilisk 3 weights (~9 MB)...");
    try {
      const info = await this._bootWorker(workerUrl, wasmUrl, botUrl, onStatus);
      this.isMock = false;
      this.loadMs = Math.round(performance.now() - t0);
      this.readyInfo = adaptReadyInfo(info);
      return this.readyInfo;
    } catch (err) {
      this.dispose();
      throw err instanceof Error ? err : new Error(String(err));
    }
  }

  async _probeWorker(workerUrl) {
    try {
      const resp = await fetch(workerUrl, { method: "HEAD", cache: "no-cache" });
      if (resp.ok) return { ok: true };
      return {
        ok: false,
        message: `WebAssembly engine worker was not found at ./engine/worker.js (HTTP ${resp.status}). Make sure engine.js, worker.js, engine.wasm.gz, and basilisk-3.bin are deployed in ./engine/.`,
      };
    } catch (err) {
      const detail = err instanceof Error ? err.message : String(err);
      return {
        ok: false,
        message: `Could not reach ./engine/worker.js (${detail}). Check your connection or local static server and retry.`,
      };
    }
  }

  _bootWorker(workerUrl, wasmUrl, botUrl, onStatus) {
    return new Promise((resolve, reject) => {
      let settled = false;
      const finishError = (msg) => {
        if (settled) return;
        settled = true;
        reject(new Error(msg));
      };

      let worker;
      try {
        worker = new Worker(workerUrl, { type: "module" });
      } catch (err) {
        finishError(
          `Could not create WebAssembly module worker: ${err instanceof Error ? err.message : String(err)}`
        );
        return;
      }

      this.worker = worker;

      worker.onerror = (ev) => {
        const msg = ev?.message || "WebAssembly engine worker crashed while loading.";
        if (!settled) {
          finishError(msg);
        } else {
          while (this._playQueue.length) {
            this._playQueue.shift().reject(new Error(msg));
          }
        }
      };

      worker.onmessage = (ev) => {
        const msg = ev.data;
        if (!msg || typeof msg !== "object") return;

        if (msg.type === "progress" && typeof msg.message === "string") {
          onStatus?.(msg.message);
          return;
        }

        if (msg.type === "ready") {
          if (!settled) {
            settled = true;
            resolve(msg.info || {});
          }
          return;
        }

        if (msg.type === "trace") {
          const entry = this._playQueue.shift();
          if (entry) {
            entry.resolve(
              adaptTraceResponse(msg.trace, {
                compute_ms: msg.compute_ms,
                wasm_memory_bytes: msg.wasm_memory_bytes,
                is_mock: false,
              })
            );
          }
          return;
        }

        if (msg.type === "error") {
          const errMsg = msg.message || "WebAssembly engine returned an error.";
          if (!settled) {
            finishError(errMsg);
          } else {
            const entry = this._playQueue.shift();
            if (entry) entry.reject(new Error(errMsg));
          }
        }
      };

      worker.postMessage({ type: "load", wasmUrl, botUrl });
    });
  }

  /**
   * Play a single complete game and return an adapted trace.
   */
  async play({ seed, decks, startingSeat }) {
    if (!this.readyInfo) {
      throw new Error("Engine is not loaded yet.");
    }

    if (this.isMock) {
      await delay(75);
      const raw = this._mockModule.playGame({ seed, decks, startingSeat });
      return adaptTraceResponse(raw.trace, {
        compute_ms: raw.compute_ms,
        wasm_memory_bytes: raw.wasm_memory_bytes,
        is_mock: true,
      });
    }

    if (!this.worker) {
      throw new Error("Engine worker is unavailable.");
    }

    return new Promise((resolve, reject) => {
      this._playQueue.push({ resolve, reject });
      this.worker.postMessage({
        type: "play",
        seed: String(seed),
        decks: [String(decks[0]), String(decks[1])],
        startingSeat: startingSeat === 1 ? 1 : 0,
      });
    });
  }

  dispose() {
    if (this.worker) {
      try {
        this.worker.terminate();
      } catch {
        // Ignore terminate errors.
      }
      this.worker = null;
    }
    this.readyInfo = null;
    while (this._playQueue.length) {
      this._playQueue.shift().reject(new Error("Engine client reset."));
    }
  }
}

function delay(ms) {
  return new Promise((r) => setTimeout(r, ms));
}
