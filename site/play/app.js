import { badge, button, choice, confirmAction, deckChoice, decks, el, hide, icon, sheet, show } from "./ui.js";
import { board, cardDetails } from "./board.js";
import { loadCatalog } from "./runtime.js";
import { remaining, score } from "./match.js";
import { keepPassing, passAction, passDelay } from "./priority.js";

const app = document.querySelector("#app");
const status = document.querySelector("#status");
const player = { decks: ["Burn", "Faeries"], startingSeat: 0, bestOfThree: false, timed: false, search: "off" };
const outcomes = {
  win: "Victory", loss: "Defeat", draw: "Draw", conceded: "Conceded",
  halted: "Game halted", limit: "Game limit reached", interrupted: "Ended early",
};
let worker, catalog, active, frame, history = [], recent = [], durable, busy = false, pending;
let manual = false, autoPass = false, passPlan, autoTimer, offlineInstall, clockTimer;
const searchNames = { off: "Search off", fast: "Fast search", deep: "Deep search" };
const scoreText = game => "You " + score(game.games).join("–") + " Basilisk";
const gameNumber = game => "Game " + (game.games.length + 1);
const settings = game => ({
  decks: [...game.decks], startingSeat: game.startingSeat, bestOfThree: !!game.bestOfThree,
  timed: !!game.timed, search: game.search || "off",
});
const move = type => ({ type, id: active.id, moves: active.moves });

const matchup = game => game.decks.join(" vs ");
const whoStarts = seat => seat ? "On the draw" : "On the play";
const link = (href, title) => Object.assign(el("a", "", title), { href });

function about() {
  show("How to play",
    el("p", "intro", "Choose two Pauper decks. Play first or draw first. Games are unrated."),
    el("h3", "", "Your turn"),
    el("p", "", "Tap a card for its rules and available moves. Highlighted cards have a choice. Actions lists every legal option, including mana abilities, targets and passing priority."),
    el("p", "", "Tap a later phase to pass until then. End stops at the end step if you have a choice. With no legal play there, you’ll get the next available decision. End turn passes to Basilisk. Use the arrow beside the main button for all stops, including Pass once."),
    el("p", "", "A spell, a change on the board or a required choice gives you control again. The game skips forced moves. Full control makes Pass once the default at every choice."),
    el("h3", "", "Best of three"),
    el("p", "", "The decks stay fixed and the starting player alternates. First to two wins, or most wins after three games. A tie is a draw. Conceding gives Basilisk one game."),
    el("p", "", "The optional clock gives each player 45 minutes for the match. Your clock runs during your decisions, even away from the app. Basilisk uses its own time to think. Both pause between games. Running out of time loses the match."),
    button("plain", "How search works", searchHelp),
    el("h3", "", "On this device"),
    el("p", "", "Basilisk 4 runs in your browser. The first visit downloads the engine and model. Your current game and up to 100 results stay in this browser. Clearing site data removes them. An engine update can make an older game unplayable."),
    el("p", "", "Use your browser’s Add to Home Screen or Install option for quick access."),
    el("p", "credits", "Built with ", link("../", "MTG Kernel"), ". Search adapted from ", link("./spellbench-license.txt", "Spellbench"), ". Card text via Scryfall. MTG Kernel is unofficial Fan Content permitted under the Fan Content Policy. Not approved/endorsed by Wizards. Portions of the materials used are property of Wizards of the Coast. ©Wizards of the Coast LLC."));
}

function showDeck(name, back) {
  const cards = catalog.decks[name];
  show(name + " · 60 cards",
    ...(back ? [button("plain", [icon("back"), "Back"], back)] : []),
    el("div", "rows", ...cards.map(card => button("row",
      [el("span", "count", card.count + "×"), card.name],
      () => show(card.name, cardDetails({ stable: card }, catalog),
        button("secondary wide", [icon("back"), "Back to " + name], () => showDeck(name, back)))))));
}

function opponent() {
  const name = player.decks[1];
  show("Basilisk’s deck",
    el("div", "deck-grid", ...Object.keys(decks).map(deck => deckChoice(deck, name === deck, pick => {
      player.decks[1] = pick;
      hide();
      home(".opponent");
    }))),
    button("plain wide", [icon("list"), "View " + name + " list"], () => showDeck(name, opponent)));
}

function searchHelp() {
  show("Basilisk search",
    el("p", "intro", "All three modes use Basilisk 4 on your device."),
    el("h3", "", "Off"), el("p", "", "Basilisk picks directly from its trained policy. Quickest on a phone."),
    el("h3", "", "Fast"), el("p", "", "Looks ahead to compare tactical moves using possible hidden cards."),
    el("h3", "", "Deep"), el("p", "", "Looks further ahead with twice the simulation budget. Moves and resuming a game can take longer."));
}

function setting(title, key, options) {
  const group = el("div", "seating opt-" + key, ...options.map(([value, label, name]) =>
    choice("", label, player[key] === value, () => {
      player[key] = value;
      home(".opt-" + key + " [aria-pressed=true]");
      if (key === "bestOfThree" || key === "timed") app.querySelector(".start").scrollIntoView({ block: "nearest" });
    }, name)));
  return el("div", "setting", el("div", "setting-title", title), group);
}

function setup() {
  const [mine, theirs] = player.decks;
  const group = el("div", "deck-grid", ...Object.keys(decks).map(name => deckChoice(name, mine === name, pick => {
    player.decks[0] = pick;
    home(".deck[aria-pressed=true]");
  })));
  const search = el("span", "", "Search", button("plain hint", icon("help"), searchHelp, "About search"));
  return el("section", "setup",
    el("div", "section-title", el("h2", "", "Your deck"),
      button("plain", [icon("list"), "Deck list"], () => showDeck(mine))),
    group,
    el("div", "settings",
      el("div", "setting", el("div", "setting-title", "Basilisk’s deck"),
        button("opponent", [badge(theirs), theirs, icon("down")], opponent, "Basilisk’s deck, " + theirs)),
      setting("Your position", "startingSeat", [[0, "Play", "Play first"], [1, "Draw", "Draw first"]]),
      setting("Format", "bestOfThree", [[false, "Single"], [true, "Best of 3"]]),
      setting(search, "search", [["off", "Off"], ["fast", "Fast"], ["deep", "Deep"]])),
    player.bestOfThree ? el("div", "match-options",
      setting("Match clock", "timed", [[false, "Untimed"], [true, "45 min each"]]),
      el("small", "", player.timed ? "Your clock runs during your decisions, even if you leave. Both clocks pause between games." :
        "Same decks each game. Starting player alternates.")) : null,
    button("primary wide start", [player.bestOfThree ? "Start match" : "Start game", icon("right")],
      () => send({ type: "start", ...player })),
    el("p", "fine", "Basilisk 4 · " + searchNames[player.search] + " · On this device"));
}

function closeGame(concede) {
  const match = active.bestOfThree;
  confirmAction(concede ? "Concede game?" : match ? "End match?" : "End saved game?",
    concede ? (match ? "Basilisk wins this game. The match continues if neither player has won and fewer than three games have finished." :
      "This game will be recorded as conceded.") : "This will be marked as ended early. You won’t be able to resume it.",
    concede ? "Concede" : match ? "End match" : "End game", () => send({ ...move("close"), concede }));
}

function matchResults(game) {
  return el("div", "results",
    ...game.games.map((row, i) => el("div", "history-item",
      el("span", "", "Game " + (i + 1), el("small", "", whoStarts(row.startingSeat) + " · Turn " + row.turn)),
      el("span", "result " + row.result, outcomes[row.result]))));
}

function savedGame() {
  const match = active.bestOfThree;
  const between = active.between;
  return el("section", "setup resume",
    el("p", "eyebrow", between ? "Between games" : durable ? (match ? "Saved match" : "Saved game") : "In this tab"),
    el("h2", "", matchup(active)),
    match ? el("h3", "", scoreText(active)) : null,
    between ? matchResults(active) : null,
    el("p", "intro", (match ? gameNumber(active) + " · " : "") + (between ? "" : "Turn " + active.turn + " · ") +
      whoStarts(active.startingSeat) + " · " + searchNames[active.search]),
    active.timed ? el("small", "clock") : null,
    active.timed ? el("small", "", active.clock.since === null ? "Clocks paused" : "Your clock is running.") : null,
    button("primary wide", [between ? "Play next game" : "Resume game", icon("right")],
      () => send(move(between ? "next" : "resume"))),
    between && recent.length ? button("plain wide", "Recent changes", () => changes()) : null,
    button("plain wide", match ? "End match" : "End saved game", () => closeGame(false)));
}

function games() {
  show("Game history",
    el("p", "intro", history.length ? "Your latest results in this browser." : "Your finished games will appear here."),
    ...history.map(game => {
      const title = new Date(game.finished).toLocaleDateString() + " · " + (game.games ?
        "Best of 3 · " + scoreText(game) : "Turn " + game.turn + " · " + whoStarts(game.startingSeat));
      const row = el(game.games ? "summary" : "div", "history-item",
        el("div", "", el("strong", "", matchup(game)), el("small", "", title),
          el("small", "", searchNames[game.search || "off"] + (game.timeout !== undefined ? " · Time expired" : ""))),
        el("span", "result " + game.result, outcomes[game.result]));
      return game.games ? el("details", "match-history", row, matchResults(game)) : row;
    }),
    history.length ? button("plain wide", "Clear history", () => confirmAction("Clear history?",
      "Remove all finished games from this browser. Your current game will be kept.", "Clear history", () => send({ type: "clear" }))) : null);
}

function changes(back) {
  show("Recent changes", el("p", "intro", recent.length ?
    "Changes visible between your decisions, newest first." : "Life and public card changes will appear here."),
    ...recent.map(row => el("div", "change",
      el("small", "eyebrow", "By turn " + row.turn), ...row.notes.map(note => el("div", "", note)))),
    back ? button("plain wide", [icon("back"), "Back to result"], back) : null);
}

function gameOver(game) {
  show((game.games ? "Match · " : "") + outcomes[game.result],
    el("p", "eyebrow", game.games ? scoreText(game) : "Turn " + game.turn + " · " + whoStarts(game.startingSeat)),
    el("h3", "", matchup(game)),
    game.games ? matchResults(game) : game.life ? el("p", "intro", "You " + game.life[0] + " · Basilisk " + game.life[1]) : null,
    game.timeout !== undefined ? el("p", "", (game.timeout ? "Basilisk" : "You") + " ran out of time.") : null,
    ["halted", "limit"].includes(game.result) ? el("p", "", "The engine stopped before the game had a winner.") : null,
    recent.length ? button("plain", [icon("history"), "Recent changes"], () => changes(() => gameOver(game))) : null,
    button("primary wide", "Rematch", () => send({ type: "start", ...settings(game) })),
    button("plain wide", "Choose decks", hide));
}

function home(focus) {
  const mark = el("img");
  mark.src = "./eye.svg";
  mark.alt = "";
  const nav = el("nav", "", el("div", "wordmark", mark, "MTG Kernel"),
    button("plain history", [icon("history"), "History"], games),
    button("round", icon("help"), about, "How to play"));
  const hero = el("header", "hero", nav,
    el("div", "title", el("div", "eyebrow", "Pauper"),
      el("h1", "", "Play vs ", el("em", "", "Basilisk"))));
  app.className = "home";
  app.replaceChildren(hero, active ? savedGame() : setup());
  if (!durable) app.append(el("p", "warning", "Storage unavailable. Closing this tab will lose this game and its history."));
  updateClock();
  if (focus) app.querySelector(focus)?.focus({ preventScroll: true });
}

function updateClock() {
  clearTimeout(clockTimer);
  if (!active?.clock || busy) return;
  const [you, bot] = remaining(active.clock);
  if (!you && !active.between) return send(move("expire"));
  const format = ms => {
    const s = Math.ceil(ms / 1000);
    return Math.floor(s / 60) + ":" + String(s % 60).padStart(2, "0");
  };
  for (const line of document.querySelectorAll(".clock")) {
    line.textContent = "You " + format(you) + " · Basilisk " + format(bot);
    line.classList.toggle("low", you <= 60000);
  }
  if (active.clock.since !== null) clockTimer = setTimeout(updateClock, (you % 1000 || 1000) + 1);
}

function gameMenu() {
  show("Game menu",
    el("h3", "", (active.games ? gameNumber(active) + " · " + scoreText(active) + " · " : "") + searchNames[active.search]),
    active.timed ? el("small", "clock") : null,
    el("p", "intro", active.timed ? "Your clock keeps running if you leave." :
      durable ? "Every decision is saved on this device." : "Keep this tab open to keep your game."),
    button("secondary wide", durable ? "Save and exit" : "Return to setup", () => send({ type: "home" })),
    button("secondary wide", "Full control · " + (manual ? "On" : "Off"), () => {
      manual = !manual;
      autoPass = false;
      hide();
      renderBoard();
    }),
    el("small", "", "Make Pass once the main button for every priority decision."),
    button("secondary wide", "Auto-pass mana only · " + (autoPass ? "On" : "Off"), () => {
      autoPass = !autoPass;
      manual = false;
      hide();
      renderBoard();
    }),
    el("small", "", "Skip quiet steps when only mana abilities are available. Tap Stop to float mana."),
    button("plain wide", "View your deck", () => showDeck(active.decks[0], gameMenu)),
    button("plain wide", "How to play", about),
    button("danger wide", "Concede game", () => closeGame(true)));
  updateClock();
}

function answer(action, seq, automatic, delay) {
  if (!frame || frame.prompt.prompt_seq !== seq || busy) return;
  send({ type: "answer", id: active.id, seq, index: action.action_index, automatic, delay });
}

function stopping() {
  autoPass = false;
  passPlan = null;
  clearTimeout(autoTimer);
}

function passing() {
  if (passPlan) return passPlan.label + "…";
  if (autoPass && frame.canAutoPass && !frame.prompt.state.public.stack.length) return "Auto-passing…";
  return null;
}

function schedulePass() {
  clearTimeout(autoTimer);
  if (!frame || busy || !passing() || sheet.open || document.hidden) return;
  const pass = passAction(frame);
  const seq = frame.prompt.prompt_seq;
  const automatic = passPlan ? "destination" : "mana";
  const delay = passDelay(automatic, frame.canAutoPass);
  const wait = active.clock ? Math.min(delay, Math.max(0, remaining(active.clock)[0] - 100)) : delay;
  if (pass) autoTimer = setTimeout(() => {
    if (!sheet.open && !document.hidden && passing()) answer(pass, seq, automatic, wait);
  }, wait);
}

function renderBoard() {
  const seq = frame.prompt.prompt_seq;
  const scroll = new Map([...app.querySelectorAll("[data-zone]")].map(row => [row.dataset.zone, row.scrollLeft]));
  app.className = "table";
  app.replaceChildren(...board({
    frame, active, catalog, gameMenu, manual, passing: passing(), changes: () => changes(),
    play: a => { passPlan = null; answer(a, seq); },
    stop: () => { stopping(); renderBoard(); },
    passTo: (pass, option) => {
      stopping();
      if (option.target !== "once") passPlan = option;
      answer(pass, seq);
    },
  }));
  for (const row of app.querySelectorAll("[data-zone]")) {
    row.scrollLeft = scroll.get(row.dataset.zone) || 0;
    const card = row.querySelector('[data-focus="combat"]');
    if (card && row.scrollWidth > row.clientWidth) {
      const item = card.getBoundingClientRect();
      const area = row.getBoundingClientRect();
      if (item.left < area.left || item.right > area.right) {
        row.scrollLeft += item.left - area.left - (area.width - item.width) / 2;
      }
    }
  }
  updateClock();
  schedulePass();
}

function unavailable(message) {
  const retry = button("primary", "Reload", () => location.reload());
  app.className = "home";
  app.replaceChildren(el("section", "setup resume", el("h1", "", "Play vs Basilisk"), el("p", "", message), retry));
}

async function send(message) {
  if (busy) return;
  busy = true;
  clearTimeout(clockTimer);
  if (message.type !== "answer") stopping();
  hide();
  clearTimeout(autoTimer);
  app.inert = true;
  app.setAttribute("aria-busy", "true");
  pending = setTimeout(() => {
    status.textContent = offlineInstall && ["start", "resume", "next"].includes(message.type) ? "Downloading game files…" :
      ["start", "next"].includes(message.type) ? "Dealing your hand…" :
      message.type === "resume" ? "Restoring game…" : "Basilisk is thinking…";
  }, 180);
  if (offlineInstall && ["start", "resume", "next"].includes(message.type)) await offlineInstall;
  worker.postMessage(message);
}

function receive({ data }) {
  clearTimeout(pending);
  busy = false;
  status.textContent = "";
  app.inert = false;
  app.removeAttribute("aria-busy");
  if (data.problem) {
    if (durable === undefined) return unavailable(data.problem);
    frame = active = null;
    stopping();
    home();
    show("Couldn’t continue", el("p", "intro", data.problem),
      button("primary wide", "Check saved game", () => send({ type: "home" })));
    return;
  }
  durable = data.durable;
  active = data.active;
  recent = data.recent || [];
  if (data.history) history = data.history;
  if (active) {
    Object.assign(player, settings(active));
    if (active.games) player.startingSeat ^= active.games.length % 2;
  }
  if (data.finished) Object.assign(player, settings(data.finished));
  if (passPlan && !keepPassing(frame, data.frame, passPlan.target)) stopping();
  if (autoPass && frame && !keepPassing(frame, data.frame, "turn")) stopping();
  const changedScreen = Boolean(frame) !== Boolean(data.frame) || Boolean(frame?.opening) !== Boolean(data.frame?.opening);
  frame = data.frame;
  if (frame) {
    renderBoard();
  } else {
    stopping();
    home();
    if (data.finished && data.finished.result !== "interrupted") gameOver(data.finished);
  }
  if (changedScreen) window.scrollTo(0, 0);
}

// A tap to inspect a card or open a sheet cancels a pending destination.
// Neither a background tab nor a restored game may keep passing.
app.addEventListener("click", () => {
  if (passPlan) stopping();
}, true);
sheet.addEventListener("close", () => {
  if (frame && !busy) renderBoard();
});
document.addEventListener("visibilitychange", () => {
  if (document.hidden) stopping();
  else if (frame && !busy) renderBoard();
  else updateClock();
});
window.addEventListener("pagehide", stopping);

// The first install downloads the engine for offline use. Let it finish
// before asking the worker for those same bytes. Blocked storage and
// failed installs still allow a normal network game.
async function install() {
  if (!("serviceWorker" in navigator)) return;
  const registration = await navigator.serviceWorker.register("./sw.js");
  if (navigator.serviceWorker.controller || registration.active) return;
  const first = registration.installing || registration.waiting;
  if (!first) return;
  await new Promise(resolve => {
    const done = () => {
      first.removeEventListener("statechange", check);
      clearTimeout(timer);
      resolve();
    };
    const check = () => {
      if (first.state === "activated" || first.state === "redundant") done();
    };
    const timer = setTimeout(done, 60_000);
    first.addEventListener("statechange", check);
    check();
  });
}

async function boot() {
  if (!self.isSecureContext || !self.WebAssembly || !self.DecompressionStream || !sheet.showModal || !crypto.randomUUID) {
    return unavailable("Open Play over HTTPS in a current browser with WebAssembly and gzip support.");
  }
  catalog = await loadCatalog();
  worker = new Worker("./worker.js", { type: "module" });
  worker.onmessage = receive;
  worker.onerror = () => {
    clearTimeout(pending);
    status.textContent = "";
    app.inert = false;
    unavailable("Couldn’t start the game engine. Check your connection and reload.");
  };
  send({ type: "home" });
  offlineInstall = install().catch(() => {}).finally(() => { offlineInstall = null; });
}

boot().catch(() => unavailable("Couldn’t load game files. Check your connection and try again."));
