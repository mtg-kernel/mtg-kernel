/**
 * Main application controller for the mtg-kernel live Pauper game table.
 * Handles mobile/Save-Data gating, error state + Retry (no silent mock fallback),
 * "Closest of 5" batch execution, short Thinking-beat playback choreography,
 * timeline markers, keyboard shortcuts, deck pickers, and share links.
 */

import {
  FALLBACK_DECKS,
  SEAT_LABELS,
  adaptTraceResponse,
  encodeShareSpec,
  formatDurationMs,
  generateSeed64,
  generateStartingSeat,
  getFramePacingScale,
  isSkippableDuringPlayback,
  parseShareSpec,
  pickRandomMatchup,
} from "./trace-adapter.js";
import { EngineClient } from "./engine-client.js";
import { BoardRenderer } from "./board-renderer.js";

const RANDOM_DECK_VALUE = "__random__";
const BASE_DWELL_MS = 1050;
const BASE_THINK_BEAT_MS = 380;
const REDUCED_MOTION_MQ = window.matchMedia("(prefers-reduced-motion: reduce)");

class LiveArenaApp {
  constructor() {
    this.engine = new EngineClient();
    this.renderer = null;
    this.decks = [...FALLBACK_DECKS];

    this.currentTrace = null;
    this.batchTraces = [];
    this.batchBestIndex = 0;
    this.batchSelectedIndex = 0;
    this.batchTotalMs = 0;

    this.frameIndex = 0;
    this._previewingIndex = null;
    this.isPlaying = false;
    this.speed = 1;
    this._timerId = null;
    this._thinkTimerId = null;
    this._dealGeneration = 0;
    this._hasStarted = false;
    this._coldStartAt = performance.now();

    this.metrics = {
      coldStartToEngineReadyMs: null,
      coldStartToFirstGameMs: null,
      perGameComputeMs: [],
      wasmMemoryBytes: null,
      isMock: false,
    };
    window.__mtgkMetrics = this.metrics;

    this.els = {
      engineDot: document.getElementById("engine-dot"),
      liveBannerText: document.getElementById("live-banner-text"),
      runtimeModePill: document.getElementById("runtime-mode-pill"),

      deckASelect: document.getElementById("deck-a-select"),
      deckBSelect: document.getElementById("deck-b-select"),
      bestOf5Toggle: document.getElementById("best-of-5-toggle"),
      dealBtn: document.getElementById("deal-btn"),
      bannerDealBtn: document.getElementById("banner-deal-btn"),
      replayBtn: document.getElementById("replay-btn"),

      dataGateOverlay: document.getElementById("data-gate-overlay"),
      gateReason: document.getElementById("gate-reason"),
      gateSharedNote: document.getElementById("gate-shared-note"),
      gateStartBtn: document.getElementById("gate-start-btn"),

      loadingOverlay: document.getElementById("loading-overlay"),
      loadingTitle: document.getElementById("loading-title"),
      loadingStatus: document.getElementById("loading-status"),
      loadingBarFill: document.getElementById("loading-bar-fill"),
      batchProgressDots: document.getElementById("batch-progress-dots"),

      errorOverlay: document.getElementById("error-overlay"),
      errorTitle: document.getElementById("error-title"),
      errorMessage: document.getElementById("error-message"),
      errorRetryBtn: document.getElementById("error-retry-btn"),

      stepBackBtn: document.getElementById("step-back-btn"),
      playPauseBtn: document.getElementById("play-pause-btn"),
      iconPause: document.getElementById("icon-pause"),
      iconPlay: document.getElementById("icon-play"),
      stepFwdBtn: document.getElementById("step-fwd-btn"),
      speedBtns: [...document.querySelectorAll(".speed-btn")],
      frameCounter: document.getElementById("frame-counter"),
      timelineSlider: document.getElementById("timeline-slider"),
      timelineMarkers: document.getElementById("timeline-markers"),

      proofSeed: document.getElementById("proof-seed"),
      proofMatchup: document.getElementById("proof-matchup"),
      proofFirst: document.getElementById("proof-first"),
      proofCompute: document.getElementById("proof-compute"),

      shareUrlInput: document.getElementById("share-url-input"),
      copyLinkBtn: document.getElementById("copy-link-btn"),
      copyStatus: document.getElementById("copy-status"),
      bannerShareInput: document.getElementById("banner-share-input"),
      bannerCopyBtn: document.getElementById("banner-copy-btn"),
      bannerCopyStatus: document.getElementById("banner-copy-status"),

      batchSummary: document.getElementById("batch-summary"),
      batchSummaryReason: document.getElementById("batch-summary-reason"),
      batchGamePills: document.getElementById("batch-game-pills"),
    };
  }

  async init() {
    const cardImages = await this._loadCardImages();
    this.renderer = new BoardRenderer(cardImages);
    this.renderer.setDeckNames(this.decks);
    this.renderer.setProbabilityFootnote({ isLiveRealEngine: false, hasTrace: false });
    this._populateDeckPickers(this.decks);
    this._bindEvents();

    const params = new URLSearchParams(window.location.search);
    this.forceMock = params.get("mock") === "1";

    // Dev-only sample loader (?sample=spy-faeries) kept strictly in ../dev/dev-loader.js
    const sampleParam = params.get("sample");
    if (sampleParam) {
      await this._loadDevSample(sampleParam);
      return;
    }

    const initialShare = parseShareSpec(window.location.search, this.decks);
    const gateCheck = this._detectDataGate();

    if (gateCheck.gate && params.get("autostart") !== "1") {
      this._showDataGate(gateCheck.reason, initialShare);
      return;
    }

    await this._startEngineAndDeal(initialShare);
  }

  async _loadDevSample(sampleParam) {
    this._hasStarted = true;
    this._hideError();
    this._showLoading("Loading recorded engine sample...", sampleParam, 50);
    try {
      const dev = await import("../dev/dev-loader.js");
      const { raw, source } = await dev.fetchDevSample(sampleParam);
      const adapted = adaptTraceResponse(raw, { compute_ms: 0, is_mock: false });
      this._hideLoading();
      this._setControlsDisabled(false);
      this.els.liveBannerText.textContent = `Recorded Basilisk 3 sample (${source}).`;
      this.els.runtimeModePill.hidden = false;
      this.els.runtimeModePill.textContent = "Recorded sample";
      this.els.runtimeModePill.className = "mode-pill live";
      this.els.engineDot.className = "status-dot";
      this.renderer.setProbabilityFootnote({ isLiveRealEngine: true, hasTrace: true });
      this._loadTrace(adapted, { computeSummary: `Sample (${source})` });
    } catch (err) {
      this._hideLoading();
      this._showError(
        "Could not load sample trace",
        err instanceof Error ? err.message : String(err)
      );
    }
  }

  async _loadCardImages() {
    try {
      const resp = await fetch("./cards.json");
      if (!resp.ok) return {};
      const data = await resp.json();
      return data && typeof data.cards === "object" ? data.cards : {};
    } catch {
      return {};
    }
  }

  _detectDataGate() {
    const conn =
      navigator.connection || navigator.mozConnection || navigator.webkitConnection;

    if (conn?.saveData === true) {
      return {
        gate: true,
        reason:
          "Data Saver is enabled in your browser. Tap below to download the WebAssembly engine and deal a fresh Pauper game locally.",
      };
    }

    const slowTypes = new Set(["slow-2g", "2g", "3g"]);
    if (
      (conn?.effectiveType && slowTypes.has(conn.effectiveType)) ||
      (typeof conn?.downlink === "number" && conn.downlink > 0 && conn.downlink < 1.5)
    ) {
      return {
        gate: true,
        reason:
          "Your browser reports a slower connection. Tap below when you are ready to download the WebAssembly engine and play locally.",
      };
    }

    const isNarrowPhone = window.matchMedia("(max-width: 640px)").matches;
    const isCoarseSmall =
      window.matchMedia("(pointer: coarse)").matches && window.innerWidth <= 820;
    if (isNarrowPhone || isCoarseSmall) {
      return {
        gate: true,
        reason:
          "On phones, the WebAssembly engine waits for your tap before downloading. Two copies of Basilisk 3, a neural network trained with reinforcement learning, will play right in your tab.",
      };
    }

    return { gate: false, reason: "" };
  }

  _showDataGate(reason, shareSpec) {
    this.els.gateReason.textContent = reason;
    if (shareSpec) {
      this.els.gateSharedNote.hidden = false;
      this.els.gateSharedNote.textContent = `Shared game ready to replay: ${shareSpec.decks[0]} vs ${shareSpec.decks[1]} (seed ${shareSpec.seed}).`;
      this.els.liveBannerText.textContent = "Tap below to download the engine (~9 MB) and replay this shared game.";
    } else {
      this.els.gateSharedNote.hidden = true;
      this.els.liveBannerText.textContent = "Tap below to download the engine (~9 MB) and deal.";
    }
    this.els.engineDot.className = "status-dot idle";
    this.els.runtimeModePill.hidden = true;
    this.els.dataGateOverlay.hidden = false;
    this.els.loadingOverlay.hidden = true;
    this.els.errorOverlay.hidden = true;
  }

  _showError(title, message) {
    this.pause({ settlePreview: false });
    this.els.loadingOverlay.hidden = true;
    this.els.dataGateOverlay.hidden = true;
    this.els.errorTitle.textContent = title;
    this.els.errorMessage.textContent = message;
    this.els.errorOverlay.hidden = false;
    this.els.engineDot.className = "status-dot error";
    this.els.liveBannerText.textContent = "Live engine unavailable.";
    this.els.runtimeModePill.hidden = true;
    this.renderer.setProbabilityFootnote({ isLiveRealEngine: false, hasTrace: false });
    this._setControlsDisabled(true);
  }

  _hideError() {
    this.els.errorOverlay.hidden = true;
  }

  async _startEngineAndDeal(shareSpec = null) {
    this._hasStarted = true;
    this._hideError();
    this.els.dataGateOverlay.hidden = true;
    this._showLoading(
      "Shuffling and dealing a fresh game...",
      "Downloading WebAssembly rules engine (~9 MB)...",
      18
    );
    this._setControlsDisabled(true);
    this.els.engineDot.className = "status-dot busy";
    this.els.liveBannerText.textContent = "Loading live WebAssembly engine...";

    try {
      const readyInfo = await this.engine.load({
        forceMock: this.forceMock,
        onStatus: (msg) => this._updateLoadingStatus(msg, 42),
      });

      this.metrics.coldStartToEngineReadyMs = Math.round(
        performance.now() - this._coldStartAt
      );
      this.metrics.isMock = this.engine.isMock;

      this.decks = readyInfo.decks;
      this.renderer.setDeckNames(this.decks);
      this._populateDeckPickers(this.decks);
      this._updateRuntimeBadge();

      const validShare = shareSpec || parseShareSpec(window.location.search, this.decks);
      if (validShare) {
        this.els.deckASelect.value = validShare.decks[0];
        this.els.deckBSelect.value = validShare.decks[1];
        await this.dealSpecificGame(validShare, { isSharedLink: true });
      } else {
        await this.dealFresh();
      }
    } catch (err) {
      const msg = err instanceof Error ? err.message : String(err);
      this.engine.dispose();
      this._showError("Could not load the live engine", msg);
    }
  }

  _updateRuntimeBadge() {
    if (this.engine.isMock) {
      this.els.runtimeModePill.hidden = false;
      this.els.runtimeModePill.textContent = "Dev mock (?mock=1)";
      this.els.runtimeModePill.className = "mode-pill";
      this.els.engineDot.className = "status-dot mock";
    } else {
      this.els.runtimeModePill.hidden = false;
      this.els.runtimeModePill.textContent = "Live WebAssembly";
      this.els.runtimeModePill.className = "mode-pill live";
      this.els.engineDot.className = "status-dot";
    }
  }

  _populateDeckPickers(decks) {
    const prevA = this.els.deckASelect.value || RANDOM_DECK_VALUE;
    const prevB = this.els.deckBSelect.value || RANDOM_DECK_VALUE;

    const buildOptions = (selectEl, prevVal) => {
      selectEl.innerHTML = "";
      const randOpt = document.createElement("option");
      randOpt.value = RANDOM_DECK_VALUE;
      randOpt.textContent = "Random deck";
      selectEl.appendChild(randOpt);

      for (const d of decks) {
        const opt = document.createElement("option");
        opt.value = d.id;
        opt.textContent = d.name;
        selectEl.appendChild(opt);
      }

      const validValues = new Set([RANDOM_DECK_VALUE, ...decks.map((d) => d.id)]);
      selectEl.value = validValues.has(prevVal) ? prevVal : RANDOM_DECK_VALUE;
    };

    buildOptions(this.els.deckASelect, prevA);
    buildOptions(this.els.deckBSelect, prevB);
  }

  _pickDecksForDeal() {
    const selA = this.els.deckASelect.value;
    const selB = this.els.deckBSelect.value;
    const [randA, randB] = pickRandomMatchup(this.decks);

    if (selA === RANDOM_DECK_VALUE && selB === RANDOM_DECK_VALUE) {
      return [randA, randB];
    }
    if (selA === RANDOM_DECK_VALUE) {
      const other = randA !== selB ? randA : randB;
      return [other, selB];
    }
    if (selB === RANDOM_DECK_VALUE) {
      const other = randB !== selA ? randB : randA;
      return [selA, other];
    }
    return [selA, selB];
  }

  /**
   * Deal a brand-new game (or 5 fresh games in "Closest of 5" mode).
   */
  async dealFresh() {
    const gen = ++this._dealGeneration;
    this.pause({ settlePreview: false });
    this._hideError();
    this._setControlsDisabled(true);
    this.els.engineDot.className = "status-dot busy";

    const useBestOf5 = this.els.bestOf5Toggle.checked;
    const count = useBestOf5 ? 5 : 1;
    this.els.liveBannerText.textContent = useBestOf5
      ? "Playing 5 fresh games in your browser..."
      : "Dealing a fresh game in your browser...";

    this._showLoading(
      useBestOf5 ? "Dealing 5 brand-new games..." : "Shuffling and dealing a fresh game...",
      useBestOf5 ? "Playing game 1 of 5 in your browser..." : "Playing game in your browser...",
      25,
      useBestOf5 ? 5 : 0
    );

    const traces = [];
    let totalMs = 0;

    try {
      for (let i = 0; i < count; i++) {
        if (gen !== this._dealGeneration) return;
        if (useBestOf5) {
          this._updateBatchDots(i, count);
          this._updateLoadingStatus(
            `Playing game ${i + 1} of ${count} in your browser...`,
            25 + Math.round(((i + 0.5) / count) * 70)
          );
        }

        const decks = this._pickDecksForDeal();
        const seed = generateSeed64();
        const startingSeat = generateStartingSeat();
        const trace = await this.engine.play({ seed, decks, startingSeat });
        if (gen !== this._dealGeneration) return;
        traces.push(trace);
        totalMs += trace.meta.compute_ms || 0;
        this.metrics.perGameComputeMs.push(trace.meta.compute_ms || 0);
        if (typeof trace.meta.wasm_memory_bytes === "number") {
          this.metrics.wasmMemoryBytes = trace.meta.wasm_memory_bytes;
        }
      }

      if (useBestOf5) {
        this._updateBatchDots(count, count);
      }

      let bestIdx = 0;
      for (let i = 1; i < traces.length; i++) {
        if (traces[i].excitement.score > traces[bestIdx].excitement.score) {
          bestIdx = i;
        }
      }

      this.batchTraces = traces;
      this.batchBestIndex = bestIdx;
      this.batchSelectedIndex = bestIdx;
      this.batchTotalMs = totalMs;

      if (this.metrics.coldStartToFirstGameMs === null) {
        this.metrics.coldStartToFirstGameMs = Math.round(
          performance.now() - this._coldStartAt
        );
      }

      this._hideLoading();
      this._setControlsDisabled(false);
      this._updateRuntimeBadge();
      this.renderer.setProbabilityFootnote({
        isLiveRealEngine: !this.engine.isMock,
        hasTrace: true,
      });

      if (useBestOf5) {
        this._updateBatchStatusText();
        this._renderBatchTray();
      } else {
        this.els.liveBannerText.textContent =
          "A brand-new game, dealt just now in your browser.";
        this.els.batchSummary.hidden = true;
      }

      this._loadTrace(traces[bestIdx], {
        computeSummary: useBestOf5
          ? `5 games in ${formatDurationMs(totalMs)} (this game: ${formatDurationMs(traces[bestIdx].meta.compute_ms)})`
          : `${formatDurationMs(traces[bestIdx].meta.compute_ms)} in browser`,
      });
    } catch (err) {
      if (gen !== this._dealGeneration) return;
      const msg = err instanceof Error ? err.message : String(err);
      this._showError("Game simulation failed", msg);
    }
  }

  /**
   * Play and show one specific seed / deck pairing (e.g. from ?g= share URL).
   */
  async dealSpecificGame({ seed, decks, startingSeat }, { isSharedLink = false } = {}) {
    const gen = ++this._dealGeneration;
    this.pause({ settlePreview: false });
    this._hideError();
    this._setControlsDisabled(true);
    this.els.engineDot.className = "status-dot busy";
    this.els.liveBannerText.textContent = isSharedLink
      ? "Computing shared seed live in your browser..."
      : "Dealing a fresh game in your browser...";
    this.els.batchSummary.hidden = true;

    this._showLoading(
      "Replaying shared seed live...",
      `Computing ${decks[0]} vs ${decks[1]} (seed ${seed}) in your browser...`,
      55
    );

    try {
      const trace = await this.engine.play({ seed, decks, startingSeat });
      if (gen !== this._dealGeneration) return;

      this.batchTraces = [trace];
      this.batchBestIndex = 0;
      this.batchSelectedIndex = 0;
      this.batchTotalMs = trace.meta.compute_ms || 0;
      this.metrics.perGameComputeMs.push(trace.meta.compute_ms || 0);
      if (typeof trace.meta.wasm_memory_bytes === "number") {
        this.metrics.wasmMemoryBytes = trace.meta.wasm_memory_bytes;
      }
      if (this.metrics.coldStartToFirstGameMs === null) {
        this.metrics.coldStartToFirstGameMs = Math.round(
          performance.now() - this._coldStartAt
        );
      }

      this._hideLoading();
      this._setControlsDisabled(false);
      this._updateRuntimeBadge();
      this.renderer.setProbabilityFootnote({
        isLiveRealEngine: !this.engine.isMock,
        hasTrace: true,
      });

      this.els.liveBannerText.textContent = isSharedLink
        ? "Replaying this shared seed live, computed just now in your browser."
        : "A brand-new game, dealt just now in your browser.";

      this._loadTrace(trace, {
        computeSummary: `${formatDurationMs(trace.meta.compute_ms)} in browser`,
      });
    } catch (err) {
      if (gen !== this._dealGeneration) return;
      const msg = err instanceof Error ? err.message : String(err);
      this._showError("Could not replay shared game", msg);
    }
  }

  _loadTrace(trace, { computeSummary }) {
    this.pause({ settlePreview: false });
    this.currentTrace = trace;
    this.frameIndex = 0;
    this.renderer.resetTracking();

    const maxIdx = Math.max(0, trace.frames.length - 1);
    this.els.timelineSlider.min = "0";
    this.els.timelineSlider.max = String(maxIdx);
    this.els.timelineSlider.value = "0";

    this._renderTimelineMarkers(trace);
    this._renderProvenance(trace, computeSummary);
    this._goToFrame(0, { animate: false });
    this.play();
  }

  _renderProvenance(trace, computeSummary) {
    const nameA = this.renderer.getDeckDisplayName(trace.decks[0]);
    const nameB = this.renderer.getDeckDisplayName(trace.decks[1]);

    this.els.proofSeed.textContent = trace.seed;
    this.els.proofMatchup.textContent = `${nameA} vs ${nameB}`;
    this.els.proofFirst.textContent = `${SEAT_LABELS[trace.starting_seat]} (${
      trace.starting_seat === 0 ? nameA : nameB
    })`;

    const memPart =
      typeof trace.meta.wasm_memory_bytes === "number" && trace.meta.wasm_memory_bytes > 0
        ? ` | ${(trace.meta.wasm_memory_bytes / (1024 * 1024)).toFixed(1)} MB WASM`
        : "";
    this.els.proofCompute.textContent = `${computeSummary}${memPart}`;

    const shareUrl = this._buildShareUrl(trace);
    this.els.shareUrlInput.value = shareUrl;
    this.els.bannerShareInput.value = shareUrl;
    this.els.copyStatus.textContent = "";
    this.els.bannerCopyStatus.textContent = "";
  }

  _buildShareUrl(trace) {
    const url = new URL(window.location.href);
    url.search = "";
    url.hash = "";
    url.searchParams.set(
      "g",
      encodeShareSpec({
        seed: trace.seed,
        decks: trace.decks,
        startingSeat: trace.starting_seat,
      })
    );
    return url.href;
  }

  _updateBatchStatusText() {
    if (this.batchTraces.length <= 1) return;
    const count = this.batchTraces.length;
    if (this.batchSelectedIndex === this.batchBestIndex) {
      this.els.liveBannerText.textContent = `Your browser just played ${count} new games. Showing the closest one.`;
    } else {
      this.els.liveBannerText.textContent = `Your browser just played ${count} new games. Showing Game #${this.batchSelectedIndex + 1} (closest was Game #${this.batchBestIndex + 1}).`;
    }
  }

  _renderBatchTray() {
    if (this.batchTraces.length <= 1) {
      this.els.batchSummary.hidden = true;
      return;
    }

    const chosen = this.batchTraces[this.batchSelectedIndex];
    const ex = chosen.excitement;
    const parts = [];
    if (ex.leadChanges > 0) {
      parts.push(`${ex.leadChanges} lead ${ex.leadChanges === 1 ? "change" : "changes"}`);
    }
    parts.push(`final gap ${ex.finalGap} life`);
    parts.push(`${ex.turns} turns`);
    const closestNote =
      this.batchSelectedIndex === this.batchBestIndex ? ", closest" : "";
    this.els.batchSummaryReason.textContent = `Showing Game ${this.batchSelectedIndex + 1} (${parts.join(", ")}${closestNote})`;

    this.els.batchGamePills.innerHTML = "";
    this.batchTraces.forEach((tr, idx) => {
      const btn = document.createElement("button");
      btn.type = "button";
      btn.className = `batch-pill${idx === this.batchSelectedIndex ? " is-selected" : ""}`;
      btn.setAttribute("aria-pressed", String(idx === this.batchSelectedIndex));

      const top = document.createElement("strong");
      top.textContent = `#${idx + 1}`;
      const sub = document.createElement("span");
      sub.textContent = `T${tr.result.turn} ${tr.result.life[0]}/${tr.result.life[1]}`;
      btn.append(top, sub);
      btn.title = `Game ${idx + 1}: ${this.renderer.getDeckDisplayName(tr.decks[0])} vs ${this.renderer.getDeckDisplayName(tr.decks[1])} (closeness score ${tr.excitement.score})`;

      btn.addEventListener("click", () => {
        if (idx === this.batchSelectedIndex) return;
        this.batchSelectedIndex = idx;
        this._updateBatchStatusText();
        this._renderBatchTray();
        this._loadTrace(this.batchTraces[idx], {
          computeSummary: `5 games in ${formatDurationMs(this.batchTotalMs)} (Game #${idx + 1}: ${formatDurationMs(tr.meta.compute_ms)})`,
        });
      });
      this.els.batchGamePills.appendChild(btn);
    });

    this.els.batchSummary.hidden = false;
  }

  _renderTimelineMarkers(trace) {
    this.els.timelineMarkers.innerHTML = "";
    const maxIdx = Math.max(1, trace.frames.length - 1);
    for (const m of trace.markers || []) {
      const pct = (m.frameIndex / maxIdx) * 100;
      const btn = document.createElement("button");
      btn.type = "button";
      btn.className = `marker-pip ${m.type}`;
      btn.style.left = `${pct}%`;
      btn.title = m.label;
      btn.setAttribute("aria-label", `Jump to ${m.label}`);
      btn.addEventListener("click", () => {
        this.pause({ settlePreview: false });
        this._goToFrame(m.frameIndex, { animate: true, collapsedView: false });
      });
      this.els.timelineMarkers.appendChild(btn);
    }
  }

  _goToFrame(
    idx,
    {
      animate = true,
      fromThinkingBeat = false,
      cinematicFinal = false,
      collapsedView = false,
    } = {}
  ) {
    if (!this.currentTrace || !this.currentTrace.frames.length) return;
    const maxIdx = this.currentTrace.frames.length - 1;
    const clamped = Math.max(0, Math.min(idx, maxIdx));
    this.frameIndex = clamped;
    this._previewingIndex = null;

    this.els.timelineSlider.value = String(clamped);
    const frame = this.currentTrace.frames[clamped];
    const forcedTag = frame.forced ? " (forced)" : "";
    this.els.frameCounter.textContent = `Step ${clamped + 1} / ${maxIdx + 1}${forcedTag}`;
    this.els.stepBackBtn.disabled = clamped <= 0;
    this.els.stepFwdBtn.disabled = clamped >= maxIdx;

    this.renderer.renderFrame(this.currentTrace, clamped, {
      animate,
      fromThinkingBeat,
      cinematicFinal,
      collapsedView,
    });
  }

  play({ restartIfAtEnd = true } = {}) {
    if (!this.currentTrace || !this.currentTrace.frames.length) return;
    if (this.frameIndex >= this.currentTrace.frames.length - 1) {
      if (!restartIfAtEnd) return;
      this.renderer.resetTracking();
      this._goToFrame(0, { animate: false });
    }
    this.isPlaying = true;
    this._syncPlayButton();
    this._scheduleNextFrame();
  }

  pause({ settlePreview = true } = {}) {
    this.isPlaying = false;
    if (this._timerId !== null) {
      clearTimeout(this._timerId);
      this._timerId = null;
    }
    if (this._thinkTimerId !== null) {
      clearTimeout(this._thinkTimerId);
      this._thinkTimerId = null;
    }
    const pendingPreview = this._previewingIndex;
    this._previewingIndex = null;
    if (settlePreview && pendingPreview !== null && this.currentTrace) {
      // Keep board, panel, slider, and step counter synchronized on pause
      this._goToFrame(pendingPreview, { animate: false, collapsedView: false });
    }
    this._syncPlayButton();
  }

  togglePlayPause() {
    if (this.isPlaying) {
      this.pause();
    } else {
      this.play();
    }
  }

  stepBy(delta) {
    if (!this.currentTrace) return;
    const baseIdx =
      this._previewingIndex !== null
        ? delta > 0
          ? this._previewingIndex - 1
          : this._previewingIndex
        : this.frameIndex;
    this.pause({ settlePreview: false });
    this._goToFrame(baseIdx + delta, { animate: true, collapsedView: false });
  }

  _findNextPlayableIndex(fromIndex) {
    const frames = this.currentTrace.frames;
    let nextIdx = fromIndex + 1;
    while (
      nextIdx < frames.length - 1 &&
      isSkippableDuringPlayback(this.currentTrace, nextIdx)
    ) {
      nextIdx++;
    }
    return nextIdx;
  }

  _scheduleNextFrame() {
    if (!this.isPlaying || !this.currentTrace) return;
    const frames = this.currentTrace.frames;
    if (this.frameIndex >= frames.length - 1) {
      this.pause();
      return;
    }

    const nextIdx = this._findNextPlayableIndex(this.frameIndex);
    const nextFrame = frames[nextIdx];
    const isBigMoment = (this.currentTrace.markers || []).some(
      (m) => m.frameIndex === this.frameIndex
    );

    const pacingScale = getFramePacingScale(this.currentTrace, this.frameIndex);
    const isCollapsedRunEnd = Boolean(this.currentTrace.runByEndIndex?.has(nextIdx));
    const nextIsFastSubstep = getFramePacingScale(this.currentTrace, nextIdx) < 0.8;

    const hasRealChoice =
      nextFrame &&
      !nextFrame.forced &&
      !isCollapsedRunEnd &&
      !nextIsFastSubstep &&
      Array.isArray(nextFrame.candidates) &&
      nextFrame.candidates.length > 0;
    const useThinkingBeat = hasRealChoice && !REDUCED_MOTION_MQ.matches;

    const dwellMs = Math.max(
      140,
      Math.round((BASE_DWELL_MS * pacingScale + (isBigMoment ? 280 : 0)) / this.speed)
    );
    const thinkMs = useThinkingBeat
      ? Math.max(110, Math.round(BASE_THINK_BEAT_MS / this.speed))
      : 0;

    this._timerId = setTimeout(() => {
      this._timerId = null;
      if (!this.isPlaying || !this.currentTrace) return;

      if (useThinkingBeat) {
        // Short "thinking" beat: render exact pre-decision board state
        // (frames[nextIdx - 1].state) alongside decision nextIdx's odds
        const preIdx = Math.max(0, nextIdx - 1);
        this.frameIndex = preIdx;
        this._previewingIndex = nextIdx;
        this.els.timelineSlider.value = String(preIdx);
        this.els.frameCounter.textContent = `Step ${nextIdx + 1} / ${frames.length} (choosing)`;
        this.els.stepBackBtn.disabled = preIdx <= 0;
        this.els.stepFwdBtn.disabled = false;

        this.renderer.renderThinkingPreview(this.currentTrace, nextIdx, { animate: true });
        this._thinkTimerId = setTimeout(() => {
          this._thinkTimerId = null;
          if (!this.isPlaying || !this.currentTrace) return;
          this._previewingIndex = null;
          this._commitPlaybackFrame(nextIdx, true);
        }, thinkMs);
      } else {
        this._commitPlaybackFrame(nextIdx, false);
      }
    }, dwellMs);
  }

  _commitPlaybackFrame(nextIdx, fromThinkingBeat) {
    const isFinal = nextIdx >= this.currentTrace.frames.length - 1;
    const collapsedView = Boolean(this.currentTrace.runByEndIndex?.has(nextIdx));
    this._goToFrame(nextIdx, {
      animate: true,
      fromThinkingBeat,
      cinematicFinal: isFinal,
      collapsedView,
    });
    if (isFinal) {
      this.pause({ settlePreview: false });
    } else {
      this._scheduleNextFrame();
    }
  }

  _syncPlayButton() {
    this.els.iconPause.toggleAttribute("hidden", !this.isPlaying);
    this.els.iconPlay.toggleAttribute("hidden", this.isPlaying);
    this.els.playPauseBtn.setAttribute(
      "aria-label",
      this.isPlaying ? "Pause playback (Space)" : "Play playback (Space)"
    );
  }

  _showLoading(title, status, progressPct, batchCount = 0) {
    this.els.loadingTitle.textContent = title;
    this.els.loadingStatus.textContent = status;
    this.els.loadingBarFill.style.width = `${progressPct}%`;
    if (batchCount > 1) {
      this.els.batchProgressDots.hidden = false;
      this.els.batchProgressDots.innerHTML = "";
      for (let i = 0; i < batchCount; i++) {
        const dot = document.createElement("span");
        dot.className = "batch-dot";
        dot.textContent = String(i + 1);
        this.els.batchProgressDots.appendChild(dot);
      }
    } else {
      this.els.batchProgressDots.hidden = true;
    }
    this.els.loadingOverlay.hidden = false;
  }

  _updateLoadingStatus(status, progressPct) {
    this.els.loadingStatus.textContent = status;
    if (typeof progressPct === "number") {
      this.els.loadingBarFill.style.width = `${progressPct}%`;
    }
  }

  _updateBatchDots(activeIndex, total) {
    const dots = this.els.batchProgressDots.querySelectorAll(".batch-dot");
    dots.forEach((dot, idx) => {
      dot.classList.toggle("done", idx < activeIndex);
      dot.classList.toggle("active", idx === activeIndex && activeIndex < total);
    });
  }

  _hideLoading() {
    this.els.loadingOverlay.hidden = true;
  }

  _setControlsDisabled(disabled) {
    this.els.dealBtn.disabled = disabled;
    this.els.deckASelect.disabled = disabled;
    this.els.deckBSelect.disabled = disabled;
    this.els.bestOf5Toggle.disabled = disabled;
  }

  async _copyFromInput(inputEl, statusEl) {
    const url = inputEl.value;
    if (!url) return;

    let copied = false;
    try {
      if (navigator.clipboard && typeof navigator.clipboard.writeText === "function") {
        await Promise.race([
          navigator.clipboard.writeText(url),
          new Promise((_, reject) => setTimeout(() => reject(new Error("timeout")), 300)),
        ]);
        copied = true;
      }
    } catch {
      // Quietly fall back when Permissions-Policy blocks clipboard-write (e.g. demotape.ai).
    }

    if (copied) {
      statusEl.textContent = "Copied share link.";
      return;
    }

    inputEl.focus();
    inputEl.select();
    inputEl.setSelectionRange(0, url.length);
    statusEl.textContent = "Link selected. Press Ctrl+C to copy.";
  }

  _bindEvents() {
    this.els.gateStartBtn.addEventListener("click", () => {
      const share = parseShareSpec(window.location.search, this.decks);
      this._startEngineAndDeal(share);
    });

    this.els.errorRetryBtn.addEventListener("click", () => {
      this.engine.dispose();
      const share = parseShareSpec(window.location.search, this.decks);
      this._startEngineAndDeal(share);
    });

    const onDealAnother = () => {
      if (!this._hasStarted || !this.engine.readyInfo) {
        this._startEngineAndDeal(null);
      } else {
        this.dealFresh();
      }
    };
    this.els.dealBtn.addEventListener("click", onDealAnother);
    this.els.bannerDealBtn.addEventListener("click", onDealAnother);
    this.els.replayBtn.addEventListener("click", () => {
      this.renderer.resetTracking();
      this._goToFrame(0, { animate: false });
      this.play();
    });

    const onDeckChanged = () => {
      if (this._hasStarted && this.engine.readyInfo) this.dealFresh();
    };
    this.els.deckASelect.addEventListener("change", onDeckChanged);
    this.els.deckBSelect.addEventListener("change", onDeckChanged);

    this.els.playPauseBtn.addEventListener("click", () => this.togglePlayPause());
    this.els.stepBackBtn.addEventListener("click", () => this.stepBy(-1));
    this.els.stepFwdBtn.addEventListener("click", () => this.stepBy(1));

    this.els.speedBtns.forEach((btn) => {
      btn.addEventListener("click", () => {
        const val = Number(btn.dataset.speed) || 1;
        this.speed = val;
        this.els.speedBtns.forEach((b) => b.classList.toggle("active", b === btn));
        if (!this.isPlaying || !this.currentTrace) return;

        // Reschedule active timers at the new speed without ever restarting a finished game
        if (this._previewingIndex !== null) {
          const pendingIdx = this._previewingIndex;
          if (this._thinkTimerId !== null) {
            clearTimeout(this._thinkTimerId);
            this._thinkTimerId = null;
          }
          const thinkMs = Math.max(110, Math.round(BASE_THINK_BEAT_MS / this.speed));
          this._thinkTimerId = setTimeout(() => {
            this._thinkTimerId = null;
            if (!this.isPlaying || !this.currentTrace) return;
            this._previewingIndex = null;
            this._commitPlaybackFrame(pendingIdx, true);
          }, thinkMs);
          return;
        }

        if (this._timerId !== null) {
          clearTimeout(this._timerId);
          this._timerId = null;
        }
        if (this.frameIndex < this.currentTrace.frames.length - 1) {
          this._scheduleNextFrame();
        } else {
          this.pause({ settlePreview: false });
        }
      });
    });

    this.els.timelineSlider.addEventListener("input", () => {
      this.pause({ settlePreview: false });
      const idx = Number(this.els.timelineSlider.value) || 0;
      this._goToFrame(idx, { animate: false, collapsedView: false });
    });

    this.els.copyLinkBtn.addEventListener("click", () =>
      this._copyFromInput(this.els.shareUrlInput, this.els.copyStatus)
    );
    this.els.shareUrlInput.addEventListener("click", () => {
      this.els.shareUrlInput.select();
    });

    this.els.bannerCopyBtn.addEventListener("click", () =>
      this._copyFromInput(this.els.bannerShareInput, this.els.bannerCopyStatus)
    );
    this.els.bannerShareInput.addEventListener("click", () => {
      this.els.bannerShareInput.select();
    });

    document.addEventListener("keydown", (ev) => {
      // Disable all playback shortcuts while an inspector dialog is open
      if (this.renderer?.isModalOpen()) {
        if (ev.key === "Escape") {
          ev.preventDefault();
          this.renderer.closeModal();
        }
        return;
      }

      const tag = (ev.target?.tagName || "").toUpperCase();
      if (tag === "INPUT" || tag === "TEXTAREA" || tag === "SELECT") {
        return;
      }

      if (ev.code === "Space" || ev.key === " ") {
        if (tag === "BUTTON" || tag === "A") return;
        ev.preventDefault();
        this.togglePlayPause();
      } else if (ev.key === "ArrowLeft") {
        ev.preventDefault();
        this.stepBy(-1);
      } else if (ev.key === "ArrowRight") {
        ev.preventDefault();
        this.stepBy(1);
      }
    });
  }
}

const app = new LiveArenaApp();
app.init();
