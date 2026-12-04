/**
 * Felt game table DOM renderer, FLIP card motion, land stacking, fanned hands,
 * combat clash SVG arcs, floating damage badges, Thinking-beat animation,
 * dramatic game-over banner, and card/pile inspector modal.
 */

import {
  SEAT_LABELS,
  describeFinalBlow,
  formatActionCaption,
  formatCounterLabel,
  formatGameResultHeadline,
  formatPhaseLabel,
  groupBattlefield,
  groupLandStacks,
  prettifyEngineText,
} from "./trace-adapter.js";

const REDUCED_MOTION_MQ = window.matchMedia("(prefers-reduced-motion: reduce)");

export class BoardRenderer {
  constructor(cardImagesMap) {
    this.cardImages = cardImagesMap || {};
    this.prevLife = [null, null];
    this.prevGyCount = [null, null];
    this.prevPermDamage = new Map();
    this.lastTrace = null;
    this.lastFrame = null;
    this.deckNameMap = new Map();
    this.bannerDismissed = false;
    this._lifeRollRafs = [null, null];
    this._bannerDelayTimer = null;
    this._effectTimers = new Set();
    this._millAnimations = new Set();
    this._modalOpener = null;
    this._modalOpenerInfo = null;
    this._announcedFinalKey = null;

    this.els = {
      tabletop: document.getElementById("tabletop"),
      combatArrows: document.getElementById("combat-arrows"),
      turnPill: document.getElementById("turn-pill"),
      phasePill: document.getElementById("phase-pill"),
      actionCaption: document.getElementById("action-caption"),
      showResultChip: document.getElementById("show-result-chip"),
      stackStrip: document.getElementById("stack-strip"),
      stackItems: document.getElementById("stack-items"),

      gameOverBanner: document.getElementById("game-over-banner"),
      gameOverEyebrow: document.getElementById("game-over-eyebrow"),
      gameOverHeadline: document.getElementById("game-over-headline"),
      gameOverDetail: document.getElementById("game-over-detail"),
      inspectBoardBtn: document.getElementById("inspect-board-btn"),

      thinkingPanel: document.getElementById("thinking-panel"),
      thinkingConfidence: document.getElementById("thinking-confidence"),
      thinkingActorLine: document.getElementById("thinking-actor-line"),
      thinkingChosenCallout: document.getElementById("chosen-callout"),
      thinkingChosenEyebrow: document.getElementById("chosen-eyebrow"),
      thinkingChosenLabel: document.getElementById("thinking-chosen-label"),
      thinkingCandidates: document.getElementById("thinking-candidates"),
      thinkingForcedNote: document.getElementById("thinking-forced-note"),
      thinkingProbNote: document.getElementById("thinking-prob-note"),

      modal: document.getElementById("inspect-modal"),
      modalTitle: document.getElementById("modal-title"),
      modalBody: document.getElementById("modal-body"),
      modalCloseBtn: document.getElementById("modal-close-btn"),
    };

    this.seatEls = [0, 1].map((s) => ({
      zone: document.getElementById(`seat-${s}-zone`),
      deck: document.getElementById(`seat-${s}-deck`),
      first: document.getElementById(`seat-${s}-first`),
      turnTag: document.getElementById(`seat-${s}-turn-tag`),
      lib: document.getElementById(`seat-${s}-lib`),
      gyBtn: document.getElementById(`seat-${s}-gy-btn`),
      gyCount: document.getElementById(`seat-${s}-gy-count`),
      exileBtn: document.getElementById(`seat-${s}-exile-btn`),
      exileCount: document.getElementById(`seat-${s}-exile-count`),
      poison: document.getElementById(`seat-${s}-poison`),
      lifeBox: document.getElementById(`seat-${s}-life-box`),
      life: document.getElementById(`seat-${s}-life`),
      lifeDelta: document.getElementById(`seat-${s}-life-delta`),
      handWrap: document.getElementById(`seat-${s}-hand-wrap`),
      handCount: document.getElementById(`seat-${s}-hand-count`),
      hand: document.getElementById(`seat-${s}-hand`),
      backrow: document.getElementById(`seat-${s}-backrow`),
      creaturesZone: document.getElementById(`seat-${s}-creatures-zone`),
      creatures: document.getElementById(`seat-${s}-creatures`),
      otherZone: document.getElementById(`seat-${s}-other-zone`),
      other: document.getElementById(`seat-${s}-other`),
      landsZone: document.getElementById(`seat-${s}-lands-zone`),
      lands: document.getElementById(`seat-${s}-lands`),
    }));

    this._bindModalEvents();
    this._bindBannerEvents();
    window.addEventListener("resize", () => this.drawCombatArrows());
  }

  setDeckNames(decks) {
    this.deckNameMap.clear();
    for (const d of decks || []) {
      this.deckNameMap.set(d.id, d.name || d.id);
    }
  }

  getDeckDisplayName(id) {
    return this.deckNameMap.get(id) || id;
  }

  resetTracking() {
    this.prevLife = [null, null];
    this.prevGyCount = [null, null];
    this.prevPermDamage.clear();
    this.bannerDismissed = false;
    this._announcedFinalKey = null;
    this._cancelPendingBanner();
    this._clearTransientEffects();
    for (const s of [0, 1]) {
      if (this._lifeRollRafs[s]) {
        cancelAnimationFrame(this._lifeRollRafs[s]);
        this._lifeRollRafs[s] = null;
      }
    }
  }

  _scheduleEffectTimer(fn, ms) {
    const id = setTimeout(() => {
      this._effectTimers.delete(id);
      fn();
    }, ms);
    this._effectTimers.add(id);
    return id;
  }

  _clearTransientEffects() {
    for (const id of this._effectTimers) {
      clearTimeout(id);
    }
    this._effectTimers.clear();

    for (const anim of this._millAnimations) {
      try {
        anim.cancel();
      } catch {
        // Ignore cancel errors on finished animations.
      }
    }
    this._millAnimations.clear();

    for (const el of this.els.tabletop.querySelectorAll(".mill-card-particle, .mill-count-float")) {
      el.remove();
    }
    this.els.tabletop.classList.remove("impact-flash");

    for (const s of [0, 1]) {
      const sEls = this.seatEls[s];
      sEls.gyBtn.classList.remove("pulse-mill");
      sEls.life.classList.remove("life-loss", "life-gain");
      sEls.lifeBox.classList.remove("pulse-loss", "pulse-gain");
      sEls.lifeDelta.classList.remove("show-loss", "show-gain", "is-massive");
      sEls.lifeDelta.textContent = "";
    }
  }

  _cancelPendingBanner() {
    if (this._bannerDelayTimer !== null) {
      clearTimeout(this._bannerDelayTimer);
      this._bannerDelayTimer = null;
    }
  }

  /**
   * Show the real Basilisk 3 probability explanation ONLY with real engine output.
   */
  setProbabilityFootnote({ isLiveRealEngine, hasTrace }) {
    const el = this.els.thinkingProbNote;
    if (!hasTrace) {
      el.hidden = true;
      el.textContent = "";
      return;
    }
    el.hidden = false;
    if (isLiveRealEngine) {
      el.textContent =
        "These are Basilisk 3's own odds for each move at this moment. It picks by sampling from them.";
    } else {
      el.textContent =
        "Development mock mode (?mock=1): synthetic choices, not Basilisk 3.";
    }
  }

  lookupImage(cardName, isToken = false) {
    if (!cardName) return null;
    const trimmed = cardName.trim();
    if (isToken) {
      // Per web/TRACE.md: a card and its token can share a catalog key (e.g. Sacred Cat).
      if (this.cardImages[`${trimmed} Embalmed Token`]) {
        return this.cardImages[`${trimmed} Embalmed Token`];
      }
      if (this.cardImages[`${trimmed} Token`]) {
        return this.cardImages[`${trimmed} Token`];
      }
    }
    if (this.cardImages[cardName]) return this.cardImages[cardName];
    if (this.cardImages[trimmed]) return this.cardImages[trimmed];
    if (trimmed.endsWith(" Token")) {
      const bare = trimmed.slice(0, -6);
      if (this.cardImages[bare]) return this.cardImages[bare];
    } else if (this.cardImages[`${trimmed} Token`]) {
      return this.cardImages[`${trimmed} Token`];
    }
    return null;
  }

  /**
   * Shared helper to paint a specific state snapshot onto the felt tabletop,
   * using `headerMeta` ({ turn, phase, step, active_seat }) for turn/phase/seat
   * indicators so both pre-decision previews and committed frames render
   * accurate board state.
   */
  _renderBoardState(trace, stateObj, headerMeta, deckNames, { shouldAnimate, isFinal }) {
    const prevRects = shouldAnimate ? this._captureCardRects() : null;
    const nextDamageMap = new Map();
    let massiveHit = false;

    for (const seat of [0, 1]) {
      const hitSize = this._renderSeat(
        seat,
        trace,
        stateObj.players[seat],
        headerMeta.active_seat === seat,
        deckNames[seat],
        shouldAnimate,
        nextDamageMap,
        isFinal
      );
      if (hitSize >= 8 || (isFinal && hitSize > 0)) {
        massiveHit = true;
      }
    }
    this.prevPermDamage = nextDamageMap;

    if (shouldAnimate && massiveHit) {
      this.els.tabletop.classList.remove("impact-flash");
      void this.els.tabletop.offsetWidth;
      this.els.tabletop.classList.add("impact-flash");
      this._scheduleEffectTimer(() => this.els.tabletop.classList.remove("impact-flash"), 900);
    }

    this.els.turnPill.textContent = `Turn ${headerMeta.turn}`;
    this.els.phasePill.textContent = formatPhaseLabel(headerMeta);
    this._renderStack(stateObj.stack);

    if (shouldAnimate && prevRects) {
      this._playFlipAnimations(prevRects);
    }
    this.drawCombatArrows();
    requestAnimationFrame(() => this.drawCombatArrows());

    return { massiveHit };
  }

  /**
   * Phase 1 of a real decision during playback:
   * Render the exact pre-decision board state (`frames[frameIndex - 1].state`)
   * onto the tabletop while the Thinking panel grows Basilisk 3's candidate
   * bars from 0% to their true odds for decision `frameIndex`.
   */
  renderThinkingPreview(trace, frameIndex, { animate = true } = {}) {
    if (!trace || !trace.frames[frameIndex]) return;
    const frame = trace.frames[frameIndex];
    const candidates = frame.candidates || [];
    if (frame.forced || !candidates.length) return;

    this._cancelPendingBanner();
    this._announcedFinalKey = null;
    this.bannerDismissed = false;
    this.els.gameOverBanner.hidden = true;
    this.els.showResultChip.hidden = true;

    const deckNames = [
      this.getDeckDisplayName(trace.decks[0]),
      this.getDeckDisplayName(trace.decks[1]),
    ];
    const shouldAnimate = animate && !REDUCED_MOTION_MQ.matches;

    // Render the exact pre-decision board state (frames[frameIndex - 1].state).
    const preIdx = frameIndex > 0 ? frameIndex - 1 : 0;
    const preFrame = trace.frames[preIdx];
    this.lastTrace = trace;
    this.lastFrame = preFrame;
    this._renderBoardState(trace, preFrame.state, frame, deckNames, {
      shouldAnimate,
      isFinal: false,
    });

    const actor = frame.actor;
    const actorName = SEAT_LABELS[actor];
    this.els.actionCaption.textContent = `${actorName} is choosing...`;

    this.els.thinkingPanel.classList.add("is-evaluating");
    this.els.thinkingChosenCallout.classList.add("is-evaluating");
    this.els.thinkingChosenCallout.classList.toggle("seat-1", actor === 1);
    this.els.thinkingChosenEyebrow.textContent = "Weighing options";
    this.els.thinkingChosenLabel.textContent = `${actorName} is choosing...`;
    this.els.thinkingActorLine.textContent = `${actorName} (${deckNames[actor]}) on Turn ${frame.turn}, ${formatPhaseLabel(frame)}`;
    this.els.thinkingConfidence.textContent = "Thinking...";
    this.els.thinkingConfidence.className = "confidence-pill thinking";
    this.els.thinkingForcedNote.hidden = true;

    this.els.thinkingCandidates.innerHTML = "";
    const frag = document.createDocumentFragment();
    const fills = [];

    candidates.forEach((cand, idx) => {
      const labelText = prettifyEngineText(cand.label, actor, cand.targets);
      const row = document.createElement("div");
      row.className = `candidate-row${actor === 1 ? " seat-1" : ""}`;

      const top = document.createElement("div");
      top.className = "candidate-top";

      const left = document.createElement("div");
      left.className = "candidate-left";
      const rank = document.createElement("span");
      rank.className = "candidate-rank";
      rank.textContent = `${idx + 1}.`;
      const name = document.createElement("span");
      name.className = "candidate-name";
      name.textContent = labelText;
      left.append(rank, name);

      const right = document.createElement("div");
      right.className = "candidate-right";
      const pct = document.createElement("span");
      pct.className = "candidate-pct";
      pct.textContent = `${(cand.p * 100).toFixed(1)}%`;
      right.appendChild(pct);

      top.append(left, right);

      const track = document.createElement("div");
      track.className = "prob-track";
      const fill = document.createElement("div");
      fill.className = "prob-fill";
      fill.style.width = "0%";
      track.appendChild(fill);
      fills.push({ fill, pct: Math.max(1.5, Math.min(100, cand.p * 100)) });

      row.append(top, track);
      frag.appendChild(row);
    });

    this.els.thinkingCandidates.appendChild(frag);

    // Trigger smooth bar growth on next animation frame
    requestAnimationFrame(() => {
      requestAnimationFrame(() => {
        for (const item of fills) {
          item.fill.style.width = `${item.pct}%`;
        }
      });
    });
  }

  /**
   * Render a committed trace frame onto the felt table + Thinking panel,
   * applying FLIP zone transitions, mill cascades, cinematic lethal count-down,
   * floating damage, and chosen highlight.
   */
  renderFrame(
    trace,
    frameIndex,
    {
      animate = true,
      fromThinkingBeat = false,
      cinematicFinal = false,
      collapsedView = false,
    } = {}
  ) {
    if (!trace || !trace.frames.length) return;
    const clampedIdx = Math.max(0, Math.min(frameIndex, trace.frames.length - 1));
    const frame = trace.frames[clampedIdx];
    const shouldAnimate = animate && !REDUCED_MOTION_MQ.matches;

    this._cancelPendingBanner();

    this.lastTrace = trace;
    this.lastFrame = frame;

    const deckNames = [
      this.getDeckDisplayName(trace.decks[0]),
      this.getDeckDisplayName(trace.decks[1]),
    ];

    const isFinal = clampedIdx === trace.frames.length - 1;
    const { massiveHit } = this._renderBoardState(trace, frame.state, frame, deckNames, {
      shouldAnimate,
      isFinal,
    });

    // Dramatic Game-Over Winner Banner + once-per-finish live-region announcement
    if (isFinal) {
      const headline = formatGameResultHeadline(trace, deckNames);
      const detail = describeFinalBlow(trace, deckNames);
      this.els.gameOverEyebrow.textContent = `Game over | Turn ${frame.turn}`;
      this.els.gameOverHeadline.textContent = headline;
      this.els.gameOverDetail.textContent = detail;

      const finalKey = `${trace.seed}:${trace.decks.join(",")}:${trace.starting_seat}:${clampedIdx}`;
      if (this._announcedFinalKey !== finalKey) {
        this._announcedFinalKey = finalKey;
        this.els.actionCaption.textContent = `${headline}. ${detail}`;
      }

      if (cinematicFinal && shouldAnimate && massiveHit && !this.bannerDismissed) {
        // Let the visitor watch the lethal damage count-down before revealing the banner
        this.els.gameOverBanner.hidden = true;
        this.els.showResultChip.hidden = true;
        this._bannerDelayTimer = setTimeout(() => {
          this._bannerDelayTimer = null;
          if (!this.bannerDismissed) {
            this.els.gameOverBanner.hidden = false;
          }
        }, 980);
      } else {
        this.els.gameOverBanner.hidden = this.bannerDismissed;
        this.els.showResultChip.hidden = !this.bannerDismissed;
      }
    } else {
      this._announcedFinalKey = null;
      this.bannerDismissed = false;
      this.els.gameOverBanner.hidden = true;
      this.els.showResultChip.hidden = true;
      this.els.actionCaption.textContent = formatActionCaption(frame, deckNames, trace, {
        collapsedView,
      });
    }

    // Thinking panel (committed choice lights up!)
    this._renderThinkingPanel(trace, frame, deckNames, {
      highlightGlow: shouldAnimate && fromThinkingBeat,
      collapsedView,
    });
  }

  _renderSeat(seat, trace, player, isActive, deckName, shouldAnimate, nextDamageMap, isFinal) {
    const sEls = this.seatEls[seat];

    sEls.zone.classList.toggle("is-active", isActive);
    sEls.deck.textContent = deckName;
    sEls.first.hidden = trace.starting_seat !== seat;
    sEls.turnTag.hidden = !isActive;

    const prevGy = this.prevGyCount[seat];
    const gyDelta = prevGy !== null ? player.graveyard.length - prevGy : 0;
    sEls.lib.textContent = String(player.library);
    sEls.gyCount.textContent = String(player.graveyard.length);
    sEls.exileCount.textContent = String(player.exile.length);
    this.prevGyCount[seat] = player.graveyard.length;

    if (shouldAnimate && gyDelta >= 4) {
      this._animateMillCascade(seat, gyDelta);
    }

    if (player.poison > 0) {
      sEls.poison.hidden = false;
      sEls.poison.textContent = `${player.poison} poison`;
    } else {
      sEls.poison.hidden = true;
    }

    // Life counter with bold pulse, floating damage/gain, and cinematic count-down on huge/lethal hits
    const prev = this.prevLife[seat];
    let lossMagnitude = 0;
    if (prev !== null && prev !== player.life) {
      const delta = player.life - prev;
      if (delta < 0) lossMagnitude = Math.abs(delta);
      this._animateLifeChange(seat, sEls, prev, player.life, shouldAnimate, isFinal);
    } else {
      sEls.life.textContent = String(player.life);
    }
    this.prevLife[seat] = player.life;

    // Fanned hand (hidden when empty)
    sEls.handCount.textContent = String(player.hand.length);
    sEls.handWrap.hidden = player.hand.length === 0;
    if (player.hand.length > 0) {
      this._renderHandFan(sEls.hand, player.hand, trace.cards);
    } else {
      sEls.hand.innerHTML = "";
    }

    // Battlefield grouped into creatures, other permanents, and compact stacked lands
    // Empty zones stay hidden so the felt table never shows "None" boxes!
    const grouped = groupBattlefield(player.battlefield, trace.cards);
    for (const p of player.battlefield) {
      if (p.damage > 0) nextDamageMap.set(p.id, p.damage);
    }

    sEls.creaturesZone.hidden = grouped.creatures.length === 0;
    if (grouped.creatures.length > 0) {
      this._renderPermanentRail(sEls.creatures, grouped.creatures, trace.cards, shouldAnimate);
    } else {
      sEls.creatures.innerHTML = "";
    }

    sEls.otherZone.hidden = grouped.others.length === 0;
    if (grouped.others.length > 0) {
      this._renderPermanentRail(sEls.other, grouped.others, trace.cards, shouldAnimate);
    } else {
      sEls.other.innerHTML = "";
    }

    const landStacks = groupLandStacks(grouped.lands);
    sEls.landsZone.hidden = landStacks.length === 0;
    if (landStacks.length > 0) {
      this._renderLandStacks(sEls.lands, landStacks, trace.cards);
    } else {
      sEls.lands.innerHTML = "";
    }

    sEls.backrow.hidden = landStacks.length === 0 && grouped.others.length === 0;
    return lossMagnitude;
  }

  _animateLifeChange(seat, sEls, fromLife, toLife, shouldAnimate, isFinal) {
    if (this._lifeRollRafs[seat]) {
      cancelAnimationFrame(this._lifeRollRafs[seat]);
      this._lifeRollRafs[seat] = null;
    }

    const delta = toLife - fromLife;
    const isLoss = delta < 0;
    const isMassive = Math.abs(delta) >= 8 || (isFinal && toLife <= 0 && isLoss);

    sEls.life.classList.remove("life-loss", "life-gain");
    sEls.lifeBox.classList.remove("pulse-loss", "pulse-gain");
    sEls.lifeDelta.classList.remove("show-loss", "show-gain", "is-massive");

    if (!shouldAnimate) {
      sEls.life.textContent = String(toLife);
      return;
    }

    void sEls.life.offsetWidth;
    sEls.life.classList.add(isLoss ? "life-loss" : "life-gain");
    sEls.lifeBox.classList.add(isLoss ? "pulse-loss" : "pulse-gain");
    sEls.lifeDelta.textContent = isLoss ? `${delta}` : `+${delta}`;
    sEls.lifeDelta.classList.add(isLoss ? "show-loss" : "show-gain");
    if (isMassive) {
      sEls.lifeDelta.classList.add("is-massive");
    }

    if (isMassive) {
      // Dramatic count-down / count-up roll (e.g. 20 -> -13 on Lotleth Giant!)
      const duration = 760;
      const start = performance.now();
      const step = (now) => {
        const t = Math.min(1, (now - start) / duration);
        const eased = 1 - Math.pow(1 - t, 3);
        const current = Math.round(fromLife + delta * eased);
        sEls.life.textContent = String(current);
        if (t < 1) {
          this._lifeRollRafs[seat] = requestAnimationFrame(step);
        } else {
          this._lifeRollRafs[seat] = null;
          sEls.life.textContent = String(toLife);
        }
      };
      this._lifeRollRafs[seat] = requestAnimationFrame(step);
    } else {
      sEls.life.textContent = String(toLife);
    }

    this._scheduleEffectTimer(() => {
      sEls.life.classList.remove("life-loss", "life-gain");
      sEls.lifeBox.classList.remove("pulse-loss", "pulse-gain");
    }, isMassive ? 920 : 480);
  }

  /**
   * Dramatic library-to-graveyard card stream animation for big mill events
   * (e.g. Balustrade Spy milling 40 cards in one beat).
   */
  _animateMillCascade(seat, count) {
    const sEls = this.seatEls[seat];
    const baseRect = this.els.tabletop.getBoundingClientRect();
    const libRect = sEls.lib.parentElement?.getBoundingClientRect();
    const gyRect = sEls.gyBtn.getBoundingClientRect();
    if (!libRect || !gyRect || libRect.width === 0 || gyRect.width === 0) return;

    const x1 = libRect.left + libRect.width / 2 - baseRect.left - 11;
    const y1 = libRect.top + libRect.height / 2 - baseRect.top - 15;
    const x2 = gyRect.left + gyRect.width / 2 - baseRect.left - 11;
    const y2 = gyRect.top + gyRect.height / 2 - baseRect.top - 15;

    const particleCount = Math.min(9, Math.max(4, Math.ceil(count / 4)));
    for (let i = 0; i < particleCount; i++) {
      const p = document.createElement("div");
      p.className = "mill-card-particle";
      p.setAttribute("aria-hidden", "true");
      p.style.left = `${x1}px`;
      p.style.top = `${y1}px`;
      this.els.tabletop.appendChild(p);

      const dx = x2 - x1;
      const dy = y2 - y1;
      const arcY = seat === 0 ? -36 - (i % 3) * 8 : 36 + (i % 3) * 8;
      const anim = p.animate(
        [
          { transform: "translate(0, 0) rotate(-14deg) scale(0.8)", opacity: 0.95 },
          {
            transform: `translate(${dx * 0.5}px, ${dy * 0.5 + arcY}px) rotate(${8 + i * 7}deg) scale(1.05)`,
            opacity: 1,
          },
          { transform: `translate(${dx}px, ${dy}px) rotate(18deg) scale(0.65)`, opacity: 0 },
        ],
        {
          duration: 520,
          delay: i * 52,
          easing: "cubic-bezier(0.22, 1, 0.36, 1)",
          fill: "forwards",
        }
      );
      this._millAnimations.add(anim);
      const cleanupParticle = () => {
        this._millAnimations.delete(anim);
        p.remove();
      };
      anim.onfinish = cleanupParticle;
      anim.oncancel = cleanupParticle;
    }

    sEls.gyBtn.classList.add("pulse-mill");
    this._scheduleEffectTimer(() => sEls.gyBtn.classList.remove("pulse-mill"), 950);

    const badge = document.createElement("span");
    badge.className = "mill-count-float";
    badge.setAttribute("aria-hidden", "true");
    badge.textContent = `+${count} milled`;
    badge.style.left = `${Math.max(8, x2 - 22)}px`;
    badge.style.top = `${Math.max(8, y2 - 14)}px`;
    this.els.tabletop.appendChild(badge);
    this._scheduleEffectTimer(() => badge.remove(), 1350);
  }

  _renderHandFan(container, items, cardsTable) {
    container.innerHTML = "";
    const frag = document.createDocumentFragment();
    const n = items.length;
    const mid = (n - 1) / 2;

    items.forEach((item, i) => {
      const el = this._createCardElement(item, cardsTable[item.card], { zone: "hand" });
      if (n > 1) {
        const offset = i - mid;
        const rot = Math.max(-7, Math.min(7, offset * 2.1));
        const arcY = Math.min(6, Math.abs(offset) * 1.1);
        el.style.setProperty("--fan-rot", `${rot.toFixed(1)}deg`);
        el.style.setProperty("--fan-y", `${arcY.toFixed(1)}px`);
      }
      frag.appendChild(el);
    });
    container.appendChild(frag);
  }

  _renderPermanentRail(container, items, cardsTable, shouldAnimate) {
    container.innerHTML = "";
    const frag = document.createDocumentFragment();
    for (const item of items) {
      const prevDmg = this.prevPermDamage.get(item.id) || 0;
      const dmgDelta = item.damage > prevDmg ? item.damage - prevDmg : 0;
      frag.appendChild(
        this._createCardElement(item, cardsTable[item.card], {
          zone: "battlefield",
          dmgDelta: shouldAnimate ? dmgDelta : 0,
        })
      );
    }
    container.appendChild(frag);
  }

  _renderLandStacks(container, stacks, cardsTable) {
    container.innerHTML = "";
    const frag = document.createDocumentFragment();
    for (const stack of stacks) {
      frag.appendChild(
        this._createCardElement(stack.lead, cardsTable[stack.card], {
          zone: "battlefield",
          stackCount: stack.count,
          stackUids: stack.items.map((x) => x.uid ?? x.id),
        })
      );
    }
    container.appendChild(frag);
  }

  _createCardElement(
    item,
    cardDef,
    { zone, stackCount = 1, stackUids = null, dmgDelta = 0 } = {}
  ) {
    const btn = document.createElement("button");
    btn.type = "button";
    btn.className = "card-item";
    btn.dataset.cardUid = String(item.uid ?? item.id);
    if (stackUids && stackUids.length > 1) {
      btn.dataset.stackUids = stackUids.join(",");
    }
    btn.dataset.cardName = item.card;

    if (zone === "battlefield") {
      btn.dataset.permId = String(item.id);
      if (item.tapped) btn.classList.add("is-tapped");
      if (item.attacking) btn.classList.add("is-attacking");
      if (typeof item.blocking === "number") {
        btn.classList.add("is-blocking");
        btn.dataset.blocking = String(item.blocking);
      }
      if (item.summoning_sick) btn.classList.add("is-sick");
      if (stackCount > 1) {
        btn.classList.add("is-land-stack", stackCount >= 3 ? "stack-depth-3" : "stack-depth-2");
      }
    }

    const statusDesc = [];
    if (stackCount > 1) statusDesc.push(`${stackCount} copies`);
    if (item.tapped) statusDesc.push("tapped");
    if (item.attacking) statusDesc.push("attacking");
    if (typeof item.blocking === "number") statusDesc.push("blocking");
    if (item.damage > 0) statusDesc.push(`${item.damage} damage`);
    btn.setAttribute(
      "aria-label",
      statusDesc.length ? `${item.card} (${statusDesc.join(", ")})` : item.card
    );
    btn.title = `${item.card}${statusDesc.length ? ` (${statusDesc.join(", ")})` : ""} (click to inspect)`;

    // Card frame: exact 488:680 image container with zero bottom overlays
    const frame = document.createElement("div");
    frame.className = "card-frame";

    const imgEntry = this.lookupImage(item.card, Boolean(item.token || cardDef?.token));
    if (imgEntry && imgEntry.small) {
      const img = document.createElement("img");
      img.src = imgEntry.small;
      img.alt = item.card;
      img.loading = "eager";
      img.decoding = "async";
      img.referrerPolicy = "no-referrer";
      img.onerror = () => {
        img.replaceWith(this._createTextCardFallback(item, cardDef));
      };
      frame.appendChild(img);
    } else {
      frame.appendChild(this._createTextCardFallback(item, cardDef));
    }

    // Top-edge status pips only (leaves bottom Scryfall artist/copyright clear)
    const topBadges = document.createElement("div");
    topBadges.className = "card-top-badges";
    if (zone === "battlefield") {
      if (stackCount > 1) topBadges.appendChild(makePip(`x${stackCount}`, "pip-stack"));
      if (item.attacking) topBadges.appendChild(makePip("ATK", "pip-atk"));
      if (typeof item.blocking === "number") topBadges.appendChild(makePip("BLK", "pip-blk"));
      if (item.tapped && !item.attacking) topBadges.appendChild(makePip("TAP", "pip-tap"));
      if (item.damage > 0) topBadges.appendChild(makePip(`${item.damage} dmg`, "pip-dmg"));
      if (item.counters) {
        for (const [k, v] of Object.entries(item.counters)) {
          if (v) {
            topBadges.appendChild(makePip(formatCounterLabel(k, v), "pip-cnt"));
          }
        }
      }
      if (item.summoning_sick && !item.tapped && !item.attacking) {
        topBadges.appendChild(makePip("sick", "pip-sick"));
      }
    }
    if (topBadges.childElementCount > 0) {
      frame.appendChild(topBadges);
    }

    if (stackCount > 1) {
      const stackWrap = document.createElement("div");
      stackWrap.className = "card-stack-wrap";
      stackWrap.appendChild(frame);
      btn.appendChild(stackWrap);
    } else {
      btn.appendChild(frame);
    }

    // Floating creature damage burst when new damage lands on this permanent
    if (dmgDelta > 0) {
      const dmgPop = document.createElement("span");
      dmgPop.className = "creature-dmg-float";
      dmgPop.setAttribute("aria-hidden", "true");
      dmgPop.textContent = `-${dmgDelta}`;
      btn.appendChild(dmgPop);
    }

    // Slim metadata bar BELOW the image (never overlapping card art or copyright)
    const meta = document.createElement("div");
    meta.className = "card-meta-bar";

    const nameEl = document.createElement("span");
    nameEl.className = "card-meta-name";
    nameEl.textContent = stackCount > 1 ? `${item.card} x${stackCount}` : item.card;
    meta.appendChild(nameEl);

    const pwr = typeof item.power === "number" ? item.power : cardDef?.power;
    const tgh = typeof item.toughness === "number" ? item.toughness : cardDef?.toughness;
    if (typeof pwr === "number" && typeof tgh === "number") {
      const pt = document.createElement("span");
      pt.className = "card-pt-pill";
      pt.textContent = `${pwr}/${tgh}`;
      meta.appendChild(pt);
    }
    btn.appendChild(meta);

    btn.addEventListener("click", () => {
      this.openCardModal(item, cardDef, btn);
    });

    return btn;
  }

  _createTextCardFallback(item, cardDef) {
    const isFaceDown = item.card === "Face-down card";
    const box = document.createElement("div");
    box.className = `text-card-fallback${item.token || cardDef?.token ? " is-token" : ""}${isFaceDown ? " is-facedown" : ""}`;

    if (isFaceDown) {
      const label = document.createElement("span");
      label.className = "text-card-type";
      label.textContent = "Face-down";
      box.appendChild(label);
      return box;
    }

    const head = document.createElement("div");
    head.className = "text-card-head";
    const title = document.createElement("span");
    title.textContent = item.card;
    head.appendChild(title);
    if (cardDef?.mana_cost) {
      const cost = document.createElement("span");
      cost.textContent = prettifyEngineText(cardDef.mana_cost);
      head.appendChild(cost);
    }
    box.appendChild(head);

    const typeLine = document.createElement("span");
    typeLine.className = "text-card-type";
    const types = cardDef?.types?.length ? cardDef.types.join(" ") : item.token ? "Token" : "Card";
    typeLine.textContent = item.token || cardDef?.token ? `Token ${types}` : types;
    box.appendChild(typeLine);

    if (cardDef?.text) {
      const rules = document.createElement("span");
      rules.className = "text-card-rules";
      rules.textContent = cardDef.text;
      box.appendChild(rules);
    }

    const pwr = typeof item.power === "number" ? item.power : cardDef?.power;
    const tgh = typeof item.toughness === "number" ? item.toughness : cardDef?.toughness;
    if (typeof pwr === "number" && typeof tgh === "number") {
      const pt = document.createElement("span");
      pt.className = "text-card-pt";
      pt.textContent = `${pwr}/${tgh}`;
      box.appendChild(pt);
    }
    return box;
  }

  _renderStack(stack) {
    if (!stack || stack.length === 0) {
      this.els.stackStrip.hidden = true;
      this.els.stackItems.innerHTML = "";
      return;
    }

    this.els.stackStrip.hidden = false;
    this.els.stackItems.innerHTML = "";

    const ordered = [...stack].reverse();
    for (const item of ordered) {
      const chip = document.createElement("button");
      chip.type = "button";
      chip.className = `stack-chip seat-${item.controller}`;
      chip.dataset.cardUid = String(item.id);
      chip.textContent = `${SEAT_LABELS[item.controller]}: ${prettifyEngineText(item.label)}`;
      if (item.card) {
        chip.addEventListener("click", () => {
          this.openCardModal({ id: item.id, card: item.card }, this.lastTrace?.cards?.[item.card], chip);
        });
      }
      this.els.stackItems.appendChild(chip);
    }
  }

  _renderThinkingPanel(
    trace,
    frame,
    deckNames,
    { highlightGlow = false, collapsedView = false } = {}
  ) {
    const actor = frame.actor;
    const actorName = SEAT_LABELS[actor];
    const deckName = deckNames[actor];
    const collapsed = collapsedView ? trace.runByEndIndex?.get(frame.frameIndex) : null;

    this.els.thinkingPanel.classList.remove("is-evaluating");
    this.els.thinkingChosenCallout.classList.remove("is-evaluating");
    this.els.thinkingChosenCallout.classList.toggle("seat-1", actor === 1);
    this.els.thinkingActorLine.textContent = `${actorName} (${deckName}) on Turn ${frame.turn}, ${formatPhaseLabel(frame)}`;

    const candidates = frame.candidates || [];
    this.els.thinkingCandidates.innerHTML = "";

    if (collapsed && collapsed.isMill) {
      this.els.thinkingChosenEyebrow.textContent = "Collapsed combo beat";
      this.els.thinkingChosenLabel.textContent = collapsed.summaryCaption;
      this.els.thinkingConfidence.textContent = `${collapsed.count} steps`;
      this.els.thinkingConfidence.className = "confidence-pill high";
      this.els.thinkingForcedNote.hidden = false;
      this.els.thinkingForcedNote.innerHTML = "";
      const strong = document.createElement("strong");
      strong.textContent = `${collapsed.count} library-ordering steps collapsed`;
      const p = document.createElement("p");
      p.textContent = `All ${collapsed.gyGain} revealed cards moved from library to graveyard together. Use Left and Right step arrows to inspect every ordering choice.`;
      this.els.thinkingForcedNote.append(strong, p);
      return;
    }

    this.els.thinkingChosenEyebrow.textContent = "Selected move";
    this.els.thinkingChosenLabel.textContent = prettifyEngineText(
      frame.choice.label,
      actor,
      frame.choice.targets
    );

    if (frame.forced || candidates.length === 0) {
      this.els.thinkingForcedNote.hidden = false;
      this.els.thinkingForcedNote.innerHTML = "";
      const strong = document.createElement("strong");
      strong.textContent = "Forced play (1 legal choice)";
      const p = document.createElement("p");
      p.textContent = "Only one action was legal here. Auto-playback skips forced steps, while Left and Right arrows let you inspect every single one.";
      this.els.thinkingForcedNote.append(strong, p);
      this.els.thinkingConfidence.textContent = "Forced play";
      this.els.thinkingConfidence.className = "confidence-pill";
      return;
    }

    this.els.thinkingForcedNote.hidden = true;

    const topP = candidates[0]?.p ?? 0;
    const secondP = candidates[1]?.p ?? 0;
    const gap = topP - secondP;
    if (topP >= 0.72 || gap >= 0.45) {
      this.els.thinkingConfidence.textContent = "High conviction";
      this.els.thinkingConfidence.className = "confidence-pill high";
    } else if (gap < 0.16 && candidates.length >= 2) {
      this.els.thinkingConfidence.textContent = "Close call";
      this.els.thinkingConfidence.className = "confidence-pill close";
    } else {
      this.els.thinkingConfidence.textContent = "Leaning";
      this.els.thinkingConfidence.className = "confidence-pill";
    }

    const frag = document.createDocumentFragment();
    let chosenMatched = false;

    const appendCandidateRow = ({
      rankText,
      labelText,
      prob,
      isChosen,
      pctText = null,
      showBar = true,
      outsideNote = "",
    }) => {
      const row = document.createElement("div");
      row.className = `candidate-row${isChosen ? " is-chosen" : ""}${isChosen && highlightGlow ? " just-chosen" : ""}${!showBar ? " is-outside-top5" : ""}${actor === 1 ? " seat-1" : ""}`;

      const top = document.createElement("div");
      top.className = "candidate-top";

      const left = document.createElement("div");
      left.className = "candidate-left";
      const rank = document.createElement("span");
      rank.className = "candidate-rank";
      rank.textContent = rankText;
      const name = document.createElement("span");
      name.className = "candidate-name";
      name.textContent = labelText;
      left.append(rank, name);

      const right = document.createElement("div");
      right.className = "candidate-right";
      if (isChosen) {
        const tag = document.createElement("span");
        tag.className = "chosen-tag";
        tag.textContent = "Chosen";
        right.appendChild(tag);
      }
      const pct = document.createElement("span");
      pct.className = "candidate-pct";
      pct.textContent = pctText !== null ? pctText : `${(prob * 100).toFixed(1)}%`;
      right.appendChild(pct);

      top.append(left, right);
      row.appendChild(top);

      if (showBar) {
        const track = document.createElement("div");
        track.className = "prob-track";
        const fill = document.createElement("div");
        fill.className = "prob-fill";
        fill.style.width = `${Math.max(1.5, Math.min(100, prob * 100))}%`;
        track.appendChild(fill);
        row.appendChild(track);
      } else if (outsideNote) {
        const note = document.createElement("p");
        note.className = "candidate-outside-note";
        note.textContent = outsideNote;
        row.appendChild(note);
      }

      row.addEventListener("mouseenter", () => this._highlightCardsMentionedIn(labelText));
      row.addEventListener("mouseleave", () => this._clearCardHighlights());

      frag.appendChild(row);
    };

    candidates.forEach((cand, idx) => {
      const isChosen = cand.index === frame.choice.index;
      if (isChosen) chosenMatched = true;
      appendCandidateRow({
        rankText: `${idx + 1}.`,
        labelText: prettifyEngineText(cand.label, actor, cand.targets),
        prob: cand.p,
        isChosen,
      });
    });

    // Per web/TRACE.md: chosen index can fall outside the top-5 list.
    // A move ranked 6+ cannot exceed the 5th-ranked move's probability (nor
    // the remaining omitted probability mass). Show the tight upper bound with
    // no bar so we never misrepresent combined omitted mass as one move's odds.
    if (!chosenMatched) {
      const topSum = candidates.reduce((acc, c) => acc + c.p, 0);
      const remainingMass = Math.max(0, 1 - topSum);
      const rankFloor = candidates.length >= 5 ? candidates[candidates.length - 1].p : remainingMass;
      const upperBound = Math.max(0, Math.min(rankFloor, remainingMass));
      const boundPct = `${(upperBound * 100).toFixed(1)}%`;
      appendCandidateRow({
        rankText: "6+",
        labelText: prettifyEngineText(frame.choice.label, actor, frame.choice.targets),
        prob: upperBound,
        isChosen: true,
        pctText: `<= ${boundPct}`,
        showBar: false,
        outsideNote: `Outside the top 5 (at most rank ${candidates.length}'s ${boundPct} odds)`,
      });
    }

    this.els.thinkingCandidates.appendChild(frag);
  }

  _highlightCardsMentionedIn(label) {
    this._clearCardHighlights();
    if (!label) return;
    const lower = label.toLowerCase();
    const cards = this.els.tabletop.querySelectorAll(".card-item[data-card-name]");
    for (const el of cards) {
      const name = (el.dataset.cardName || "").toLowerCase();
      if (name.length >= 3 && lower.includes(name)) {
        el.classList.add("is-highlighted");
      }
    }
  }

  _clearCardHighlights() {
    for (const el of this.els.tabletop.querySelectorAll(".card-item.is-highlighted")) {
      el.classList.remove("is-highlighted");
    }
  }

  _captureCardRects() {
    const rects = new Map();
    const nodes = this.els.tabletop.querySelectorAll("[data-card-uid]");
    for (const el of nodes) {
      const rect = el.getBoundingClientRect();
      if (rect.width === 0 || rect.height === 0) continue;
      const uid = el.dataset.cardUid;
      if (uid) rects.set(uid, rect);
      if (el.dataset.stackUids) {
        for (const memberUid of el.dataset.stackUids.split(",")) {
          rects.set(memberUid, rect);
        }
      }
    }
    return rects;
  }

  _playFlipAnimations(prevRects) {
    const nodes = this.els.tabletop.querySelectorAll("[data-card-uid]");
    for (const el of nodes) {
      const uid = el.dataset.cardUid;
      if (!uid) continue;
      const target = el.querySelector(".card-frame") || el;
      const next = el.getBoundingClientRect();
      if (next.width === 0 || next.height === 0) continue;

      let prev = prevRects.get(uid);
      if (!prev && el.dataset.stackUids) {
        for (const mUid of el.dataset.stackUids.split(",")) {
          if (prevRects.has(mUid)) {
            prev = prevRects.get(mUid);
            break;
          }
        }
      }

      if (prev && prev.width > 0) {
        const dx = prev.left - next.left;
        const dy = prev.top - next.top;
        if (Math.abs(dx) > 2 || Math.abs(dy) > 2) {
          const sx = prev.width / next.width;
          const sy = prev.height / next.height;
          target.animate(
            [
              { transform: `translate(${dx}px, ${dy}px) scale(${sx}, ${sy})` },
              { transform: "translate(0, 0) scale(1, 1)" },
            ],
            { duration: 330, easing: "cubic-bezier(0.22, 1, 0.36, 1)" }
          );
        }
      } else {
        target.animate(
          [
            { opacity: 0.2, transform: "translateY(10px) scale(0.86)" },
            { opacity: 1, transform: "translateY(0) scale(1)" },
          ],
          { duration: 250, easing: "ease-out" }
        );
      }
    }
  }

  drawCombatArrows() {
    const svg = this.els.combatArrows;
    if (!svg) return;
    svg.innerHTML = "";

    const blockers = this.els.tabletop.querySelectorAll("[data-blocking]");
    if (!blockers.length) return;

    const baseRect = this.els.tabletop.getBoundingClientRect();
    const ns = "http://www.w3.org/2000/svg";

    const defs = document.createElementNS(ns, "defs");
    const marker = document.createElementNS(ns, "marker");
    marker.setAttribute("id", "blk-arrow-head");
    marker.setAttribute("viewBox", "0 0 10 10");
    marker.setAttribute("refX", "7");
    marker.setAttribute("refY", "5");
    marker.setAttribute("markerWidth", "6");
    marker.setAttribute("markerHeight", "6");
    marker.setAttribute("orient", "auto-start-reverse");
    const tip = document.createElementNS(ns, "path");
    tip.setAttribute("d", "M 0 1.5 L 8 5 L 0 8.5 z");
    tip.setAttribute("fill", "#f7c366");
    marker.appendChild(tip);
    defs.appendChild(marker);
    svg.appendChild(defs);

    for (const blkEl of blockers) {
      const atkId = blkEl.dataset.blocking;
      const atkEl = this.els.tabletop.querySelector(`[data-perm-id="${CSS.escape(atkId)}"]`);
      if (!atkEl) continue;

      const b = blkEl.getBoundingClientRect();
      const a = atkEl.getBoundingClientRect();
      if (b.width === 0 || a.width === 0) continue;

      const x1 = b.left + b.width / 2 - baseRect.left;
      const y1 = b.top + b.height / 2 - baseRect.top;
      const x2 = a.left + a.width / 2 - baseRect.left;
      const y2 = a.top + a.height / 2 - baseRect.top;
      const cx = (x1 + x2) / 2 + (x1 < x2 ? -22 : 22);
      const cy = (y1 + y2) / 2;

      const path = document.createElementNS(ns, "path");
      path.setAttribute("d", `M ${x1} ${y1} Q ${cx} ${cy} ${x2} ${y2}`);
      path.setAttribute("marker-end", "url(#blk-arrow-head)");
      svg.appendChild(path);
    }
  }

  _bindBannerEvents() {
    this.els.inspectBoardBtn.addEventListener("click", () => {
      this.bannerDismissed = true;
      this.els.gameOverBanner.hidden = true;
      this.els.showResultChip.hidden = false;
    });

    this.els.showResultChip.addEventListener("click", () => {
      this.bannerDismissed = false;
      this.els.gameOverBanner.hidden = false;
      this.els.showResultChip.hidden = true;
    });
  }

  _bindModalEvents() {
    this.els.modalCloseBtn.addEventListener("click", () => this.closeModal());
    this.els.modal.addEventListener("click", (ev) => {
      if (ev.target === this.els.modal) this.closeModal();
    });

    // Keep Tab focus trapped inside the open inspector dialog
    this.els.modal.addEventListener("keydown", (ev) => {
      if (ev.key !== "Tab" || !this.isModalOpen()) return;
      const focusables = this._getModalFocusableElements();
      if (!focusables.length) {
        ev.preventDefault();
        return;
      }
      const first = focusables[0];
      const last = focusables[focusables.length - 1];
      const active = document.activeElement;
      if (ev.shiftKey) {
        if (active === first || !this.els.modal.contains(active)) {
          ev.preventDefault();
          last.focus();
        }
      } else if (active === last || !this.els.modal.contains(active)) {
        ev.preventDefault();
        first.focus();
      }
    });

    for (const seat of [0, 1]) {
      this.seatEls[seat].gyBtn.addEventListener("click", () => {
        if (!this.lastFrame) return;
        this.openPileModal(
          `${SEAT_LABELS[seat]} Graveyard`,
          this.lastFrame.state.players[seat].graveyard,
          this.seatEls[seat].gyBtn
        );
      });
      this.seatEls[seat].exileBtn.addEventListener("click", () => {
        if (!this.lastFrame) return;
        this.openPileModal(
          `${SEAT_LABELS[seat]} Exile`,
          this.lastFrame.state.players[seat].exile,
          this.seatEls[seat].exileBtn
        );
      });
    }
  }

  _getModalFocusableElements() {
    const selector =
      'button:not([disabled]), [href], input:not([disabled]), select:not([disabled]), textarea:not([disabled]), [tabindex]:not([tabindex="-1"])';
    return Array.from(this.els.modal.querySelectorAll(selector)).filter(
      (el) => el instanceof HTMLElement && el.getClientRects().length > 0
    );
  }

  _captureModalOpener(openerEl = null) {
    if (this.isModalOpen()) return;
    const candidate =
      openerEl instanceof HTMLElement
        ? openerEl
        : document.activeElement instanceof HTMLElement
          ? document.activeElement
          : null;
    if (!candidate) return;
    const seatZone = candidate.closest("[data-seat]");
    const rail = candidate.closest(".card-rail, #stack-items");
    this._modalOpener = candidate;
    this._modalOpenerInfo = {
      id: candidate.id || null,
      cardUid: candidate.dataset?.cardUid || null,
      permId: candidate.dataset?.permId || null,
      cardName: candidate.dataset?.cardName || null,
      seat: seatZone ? Number(seatZone.dataset.seat) : null,
      zoneId: rail?.id || null,
    };
  }

  _resolveModalFocusTarget(opener, info) {
    const isVisibleFocusable = (el) =>
      el instanceof HTMLElement &&
      el.isConnected &&
      !el.disabled &&
      el.getClientRects().length > 0;

    if (isVisibleFocusable(opener)) return opener;

    if (info?.id) {
      const byId = document.getElementById(info.id);
      if (isVisibleFocusable(byId)) return byId;
    }

    if (info?.cardUid) {
      const uid = String(info.cardUid);
      const exact = this.els.tabletop.querySelector(
        `[data-card-uid="${CSS.escape(uid)}"]`
      );
      if (isVisibleFocusable(exact)) return exact;

      // Also check grouped land stacks whose data-stack-uids includes this card
      for (const stackEl of this.els.tabletop.querySelectorAll("[data-stack-uids]")) {
        const uids = (stackEl.dataset.stackUids || "").split(",");
        if (uids.includes(uid) && isVisibleFocusable(stackEl)) return stackEl;
      }
    }

    if (info?.permId) {
      const byPerm = this.els.tabletop.querySelector(
        `[data-perm-id="${CSS.escape(String(info.permId))}"]`
      );
      if (isVisibleFocusable(byPerm)) return byPerm;
    }

    if (info?.zoneId) {
      const zoneEl = document.getElementById(info.zoneId);
      const firstInZone = zoneEl?.querySelector("button:not([disabled])");
      if (isVisibleFocusable(firstInZone)) return firstInZone;
    }

    if (info?.seat === 0 || info?.seat === 1) {
      const gyBtn = this.seatEls[info.seat]?.gyBtn;
      if (isVisibleFocusable(gyBtn)) return gyBtn;
    }

    const playBtn = document.getElementById("play-pause-btn");
    if (isVisibleFocusable(playBtn)) return playBtn;

    return null;
  }

  openCardModal(item, cardDef, openerEl = null) {
    this._captureModalOpener(openerEl);
    this.els.modalTitle.textContent = item.card;
    this.els.modalBody.innerHTML = "";

    const layout = document.createElement("div");
    layout.className = "card-detail-layout";

    const imgWrap = document.createElement("div");
    imgWrap.className = "card-detail-image";
    const imgEntry = this.lookupImage(item.card, Boolean(item.token || cardDef?.token));
    if (imgEntry && imgEntry.normal) {
      const img = document.createElement("img");
      img.src = imgEntry.normal;
      img.alt = item.card;
      img.referrerPolicy = "no-referrer";
      img.onerror = () => {
        img.replaceWith(this._createTextCardFallback(item, cardDef));
      };
      imgWrap.appendChild(img);
    } else {
      imgWrap.appendChild(this._createTextCardFallback(item, cardDef));
    }

    const info = document.createElement("div");
    info.className = "card-detail-info";

    const typeStr = cardDef?.types?.length ? cardDef.types.join(" ") : item.token ? "Token" : "Card";
    const typeEl = document.createElement("div");
    typeEl.className = "detail-type";
    typeEl.textContent = cardDef?.mana_cost
      ? `${typeStr} (${prettifyEngineText(cardDef.mana_cost)})`
      : typeStr;
    info.appendChild(typeEl);

    const pwr = typeof item.power === "number" ? item.power : cardDef?.power;
    const tgh = typeof item.toughness === "number" ? item.toughness : cardDef?.toughness;
    if (typeof pwr === "number" && typeof tgh === "number") {
      const pt = document.createElement("div");
      pt.textContent = `Power / Toughness: ${pwr} / ${tgh}`;
      info.appendChild(pt);
    }

    if (item.damage > 0) {
      const dmg = document.createElement("div");
      dmg.textContent = `Marked damage: ${item.damage}`;
      info.appendChild(dmg);
    }

    if (item.counters && Object.keys(item.counters).length) {
      const cnt = document.createElement("div");
      cnt.textContent = `Counters: ${Object.entries(item.counters)
        .map(([k, v]) => formatCounterLabel(k, v))
        .join(", ")}`;
      info.appendChild(cnt);
    }

    if (cardDef?.text) {
      const text = document.createElement("p");
      text.className = "detail-text";
      text.textContent = cardDef.text;
      info.appendChild(text);
    }

    const credit = document.createElement("small");
    credit.style.color = "var(--text-dim)";
    credit.textContent = "Card images: Scryfall";
    info.appendChild(credit);

    layout.append(imgWrap, info);
    this.els.modalBody.appendChild(layout);
    this.els.modal.hidden = false;
    this.els.modalCloseBtn.focus();
  }

  openPileModal(title, items, openerEl = null) {
    this._captureModalOpener(openerEl);
    this.els.modalTitle.textContent = `${title} (${items.length})`;
    this.els.modalBody.innerHTML = "";

    if (!items.length) {
      const p = document.createElement("p");
      p.style.color = "var(--text-muted)";
      p.textContent = "No cards in this zone.";
      this.els.modalBody.appendChild(p);
    } else {
      const grid = document.createElement("div");
      grid.className = "pile-grid";
      for (const item of [...items].reverse()) {
        const el = this._createCardElement(item, this.lastTrace?.cards?.[item.card], {
          zone: "pile",
        });
        el.style.width = "100%";
        el.style.flexBasis = "auto";
        grid.appendChild(el);
      }
      this.els.modalBody.appendChild(grid);
    }

    this.els.modal.hidden = false;
    this.els.modalCloseBtn.focus();
  }

  closeModal() {
    if (this.els.modal.hidden) return;
    this.els.modal.hidden = true;
    const opener = this._modalOpener;
    const info = this._modalOpenerInfo;
    this._modalOpener = null;
    this._modalOpenerInfo = null;
    const target = this._resolveModalFocusTarget(opener, info);
    if (target) {
      target.focus();
    }
  }

  isModalOpen() {
    return !this.els.modal.hidden;
  }
}

function makePip(text, cls) {
  const span = document.createElement("span");
  span.className = `badge-pip ${cls}`;
  span.textContent = text;
  return span;
}
