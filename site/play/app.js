import { badge, button, choice, confirmAction, deckChoice, decks, el, hide, icon, sheet, show } from "./ui.js";
import { board, cardDetails } from "./board.js";
import { loadCatalog } from "./runtime.js";

const app = document.querySelector("#app");
const status = document.querySelector("#status");
const player = { decks: ["Burn", "Faeries"], startingSeat: 0 };
const outcomes = {
  win: "Victory", loss: "Defeat", draw: "Draw", conceded: "Conceded",
  halted: "Game halted", limit: "Game limit reached", interrupted: "Ended early",
};
let worker, catalog, active, frame, history = [], recent = [], durable, busy = false, pending;
let autoPass = false, autoTimer, offlineInstall;

const matchup = game => game.decks.join(" vs ");
const whoStarts = seat => seat ? "On the draw" : "On the play";
const link = (href, title) => Object.assign(el("a", "", title), { href });

function about() {
  show("How to play",
    el("p", "intro", "Choose your deck and Basilisk’s deck, then play one unrated game of Pauper. On the play you go first. On the draw you go second."),
    el("h3", "", "Your turn"),
    el("p", "", "Tap a card for its rules and available moves. Highlighted cards have a choice. Actions lists every legal option, including mana abilities, targets and passing priority."),
    el("p", "", "The game takes forced moves automatically. In the game menu you can also pass when your only other choices are mana abilities. Switch this off to float mana."),
    el("h3", "", "On this device"),
    el("p", "", "Basilisk 4 runs in your browser. The first visit downloads the engine and model. Your current game and up to 100 results stay in this browser. Clearing site data removes them. An engine update can make an older game unplayable."),
    el("p", "", "Use your browser’s Add to Home Screen or Install option for quick access."),
    el("p", "credits", "Built with ", link("../", "MTG Kernel"), ". Card text via Scryfall. MTG Kernel is unofficial Fan Content permitted under the Fan Content Policy. Not approved/endorsed by Wizards. Portions of the materials used are property of Wizards of the Coast. ©Wizards of the Coast LLC."));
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

function setup() {
  const [mine, theirs] = player.decks;
  const group = el("div", "deck-grid", ...Object.keys(decks).map(name => deckChoice(name, mine === name, pick => {
    player.decks[0] = pick;
    home(".deck[aria-pressed=true]");
  })));
  const seating = el("div", "seating", ...["Play", "Draw"].map((label, seat) =>
    choice("", label, player.startingSeat === seat, () => {
      player.startingSeat = seat;
      home(".seating [aria-pressed=true]");
    }, seat ? "Draw first" : "Play first")));
  return el("section", "setup",
    el("div", "section-title", el("h2", "", "Your deck"),
      button("plain", [icon("list"), "Deck list"], () => showDeck(mine))),
    group,
    el("div", "option", el("span", "", "Basilisk’s deck"),
      button("opponent", [badge(theirs), theirs, icon("down")], opponent, "Basilisk’s deck, " + theirs)),
    el("div", "option", el("span", "", "Your position"), seating),
    button("primary wide start", ["Start game", icon("right")], () => send({ type: "start", ...player })),
    el("p", "fine", "Basilisk 4 · Single game · Played on this device"));
}

function closeGame(concede) {
  const { id, moves } = active;
  confirmAction(concede ? "Concede game?" : "End saved game?",
    concede ? "This game will be recorded as conceded." : "This game will be marked as ended early. You won’t be able to resume it.",
    concede ? "Concede" : "End game", () => send({ type: "close", id, moves, concede }));
}

function savedGame() {
  return el("section", "setup resume",
    el("p", "eyebrow", durable ? "Saved game" : "Game in this tab"),
    el("h2", "", matchup(active)),
    el("p", "intro", "Turn " + active.turn + " · " + whoStarts(active.startingSeat)),
    button("primary wide", ["Resume game", icon("right")], () => send({ type: "resume", id: active.id })),
    button("plain wide", "End saved game", () => closeGame(false)));
}

function games() {
  show("Game history",
    el("p", "intro", history.length ? "Your latest results in this browser." : "Your finished games will appear here."),
    ...history.map(game => el("div", "history-item",
      el("div", "", el("strong", "", matchup(game)),
        el("small", "", new Date(game.finished).toLocaleDateString() + " · Turn " + game.turn + " · " + whoStarts(game.startingSeat))),
      el("span", "result " + game.result, outcomes[game.result]))),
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
  show(outcomes[game.result],
    el("p", "eyebrow", "Turn " + game.turn + " · " + whoStarts(game.startingSeat)),
    el("h3", "", matchup(game)),
    game.life ? el("p", "intro", "You " + game.life[0] + " · Basilisk " + game.life[1]) : null,
    ["halted", "limit"].includes(game.result) ? el("p", "", "The engine stopped before the game had a winner.") : null,
    recent.length ? button("plain", [icon("history"), "Recent changes"], () => changes(() => gameOver(game))) : null,
    button("primary wide", "Rematch", () => send({ type: "start", decks: game.decks, startingSeat: game.startingSeat })),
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
  if (focus) app.querySelector(focus)?.focus({ preventScroll: true });
}

function gameMenu() {
  show("Game menu",
    el("p", "intro", durable ? "Every decision is saved on this device." : "Keep this tab open to keep your game."),
    button("secondary wide", durable ? "Save and exit" : "Return to setup", () => send({ type: "home" })),
    button("secondary wide", "Auto-pass mana only · " + (autoPass ? "On" : "Off"), () => {
      autoPass = !autoPass;
      hide();
      renderBoard();
    }),
    el("small", "", "When enabled, automatically pass priority if every other choice is a mana ability. Tap Stop on the board to cancel."),
    button("plain wide", "View your deck", () => showDeck(active.decks[0], gameMenu)),
    button("plain wide", "How to play", about),
    button("danger wide", "Concede game", () => closeGame(true)));
}

function answer(action, seq) {
  if (!frame || frame.prompt.prompt_seq !== seq || busy) return;
  send({ type: "answer", id: active.id, seq, index: action.action_index });
}

function schedulePass() {
  clearTimeout(autoTimer);
  if (!frame || busy || !autoPass || !frame.canAutoPass || sheet.open || document.hidden) return;
  const pass = frame.prompt.actions.find(a => a.label === "Pass priority");
  const seq = frame.prompt.prompt_seq;
  if (pass) autoTimer = setTimeout(() => {
    if (!sheet.open && !document.hidden && autoPass) answer(pass, seq);
  }, 900);
}

function renderBoard() {
  const seq = frame.prompt.prompt_seq;
  const scroll = new Map([...app.querySelectorAll("[data-zone]")].map(row => [row.dataset.zone, row.scrollLeft]));
  app.className = "table";
  app.replaceChildren(...board({
    frame, active, catalog, gameMenu, autoPass, changes: () => changes(), play: a => answer(a, seq),
    stop: () => { autoPass = false; renderBoard(); },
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
  hide();
  clearTimeout(autoTimer);
  app.inert = true;
  app.setAttribute("aria-busy", "true");
  pending = setTimeout(() => {
    status.textContent = offlineInstall && ["start", "resume"].includes(message.type) ? "Downloading game files…" :
      message.type === "start" ? "Dealing your hand…" :
      message.type === "resume" ? "Restoring game…" : "Playing…";
  }, 180);
  if (offlineInstall && ["start", "resume"].includes(message.type)) await offlineInstall;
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
    frame = null;
    home();
    show("Couldn’t continue", el("p", "intro", data.problem),
      button("primary wide", "Check saved game", () => send({ type: "home" })));
    return;
  }
  durable = data.durable;
  active = data.active;
  recent = data.recent || [];
  if (data.history) history = data.history;
  if (active) Object.assign(player, { decks: active.decks, startingSeat: active.startingSeat });
  const changedScreen = Boolean(frame) !== Boolean(data.frame) || Boolean(frame?.opening) !== Boolean(data.frame?.opening);
  frame = data.frame;
  if (frame) {
    renderBoard();
  } else {
    autoPass = false;
    home();
    if (data.finished && data.finished.result !== "interrupted") gameOver(data.finished);
  }
  if (changedScreen) window.scrollTo(0, 0);
}

sheet.addEventListener("close", schedulePass);
document.addEventListener("visibilitychange", schedulePass);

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
