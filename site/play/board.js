import { badge, button, el, icon, show } from "./ui.js";
import { passAction, passOptions, stage, stops } from "./priority.js";
import { score } from "./match.js";

const seat = id => id === "p0" ? "You" : "Basilisk";
const describe = id => id.replaceAll("_", " ").replace(/^\w/, c => c.toUpperCase());
const phaseName = phase => ({ main1: "First main", main2: "Second main", end: "End step" })[phase] || describe(phase);
const ref = card => card.name + " [" + card.handle + "]";
const counterNames = { plus1_plus1: "+1/+1", minus1_minus1: "-1/-1", minus0_minus1: "-0/-1" };

function mana(text) {
  const row = el("span", "mana");
  for (const part of (text || "").matchAll(/\{([^}]+)\}/g)) {
    const pip = el("span", "pip", part[1]);
    pip.dataset.color = part[1];
    row.append(pip);
  }
  return row;
}

function stats(card, rules) {
  const p = card.characteristics?.effective_power ?? rules?.power;
  const t = card.characteristics?.effective_toughness ?? rules?.toughness;
  return p != null && t != null ? p + "/" + t : "";
}

function conditions(card) {
  const notes = [];
  if (card.is_token) notes.push("Token");
  if (card.tapped) notes.push("Tapped");
  if (card.damage) notes.push(card.damage + " damage");
  if (card.summoning_sick && card.characteristics?.effective_power != null) notes.push("Summoning sickness");
  if (card.chosen_color) notes.push("Chosen color " + card.chosen_color);
  if (card.skip_next_untap) notes.push("Skips next untap");
  for (const [name, count] of Object.entries(card.counters || {})) {
    if (count) notes.push(count + " " + (counterNames[name] || name));
  }
  for (const attachment of card.attachments || []) notes.push("Attached " + ref(attachment));
  if (card.stable.zone === "Battlefield") {
    const current = card.characteristics?.effective_keywords || {};
    const abilities = Object.keys(current).filter(name => current[name] === true).map(describe);
    if (current.ward_generic) abilities.push("Ward " + current.ward_generic);
    if (abilities.length) notes.push(abilities.join(", "));
  }
  return notes;
}

// The public card reference retains its registered name across a transform.
function faceName(card) {
  return card.stable.name === "The Modern Age" && card.face_index === 1 ?
    "Vector Glider" : card.stable.name;
}

export function cardDetails(card, catalog) {
  const name = faceName(card);
  const rules = catalog.cards[name];
  const otherName = {
    "The Modern Age": "Vector Glider", "Vector Glider": "The Modern Age",
    "Sagu Wildling": "Roost Seek", "Roost Seek": "Sagu Wildling",
  }[name];
  const other = catalog.cards[otherName];
  const detail = el("div", "rules",
    el("div", "rule-line", el("strong", "", rules?.type_line || (card.is_token ? "Token" : "Card")),
      mana(rules?.mana_cost)),
    rules?.text ? el("p", "", rules.text) : null,
    el("strong", "stats", stats(card, rules)),
    el("small", "", conditions(card).join(" · ")));
  if (other) {
    const alternate = el("details", "other-face",
      el("summary", "", otherName), el("div", "rule-line", other.type_line, mana(other.mana_cost)),
      el("p", "", other.text), el("strong", "stats", stats({}, other)));
    detail.append(alternate);
  }
  return detail;
}

function targetName(target) {
  if (target.player) return seat(target.player);
  if (target.object) return ref(target.object);
  return target.source ? ref(target.source) : "Stack item";
}

function stackText(item) {
  const targets = item.targets.map(targetName);
  return seat(item.controller) + " · " + describe(item.stack_item_kind) + " · " + ref(item.source) +
    (targets.length ? " → " + targets.join(", ") : "");
}

function decisionInfo(field, selecting, actions) {
  if (selecting) {
    const attacker = selecting.attacker;
    return [
      (attacker ? "Block " + ref(attacker) + " with " : "Attack with ") + ref(selecting.current_candidate) + "?",
      selecting.selected.length ? "Selected · " + selecting.selected.map(ref).join(", ") : "",
    ];
  }
  const discard = field.surface_context?.private_discard;
  if (discard) return [
    "Choose " + discard.remaining_needed + " to discard",
    discard.chosen.length ? "Selected · " + discard.chosen.map(ref).join(", ") : "",
  ];
  const ctx = field.engine_context;
  const stage = ctx?.current_stage;
  const pending = ctx?.[stage];
  const title = {
    pending_cast: "Casting", pending_activation: "Activating", pending_effect: "Resolving",
    pending_triggers: actions.every(a => a.label.startsWith("Put triggers on the stack")) ?
      "Order triggers" : "Choose for a trigger", pending_optional_cost: "Optional cost",
    pending_optional_cost_sacrifice: "Choose a sacrifice", pending_discard: "Choose a discard",
    pending_spell_copy: "Copy spell",
  }[stage];
  if (!title) return ["Choose an action", ""];
  const targets = pending?.chosen_targets || pending?.choice?.selected_targets;
  const summary = actions.every(a => a.label.startsWith("Target ")) ? "Choose a target" : title;
  return [
    summary + (pending?.source ? " · " + ref(pending.source) : ""),
    targets?.length ? "Selected · " + targets.map(targetName).join(", ") : "",
  ];
}

function combatNotes(combat) {
  const notes = new Map();
  for (const attacker of combat.ordered_attackers) notes.set(attacker.handle, "Attacking");
  for (const [attacker, blockers] of combat.attacker_to_ordered_blockers) {
    if (blockers.length) notes.set(attacker.handle, "Blocked by " + blockers.map(c => c.handle).join(", "));
    for (const blocker of blockers) notes.set(blocker.handle, "Blocks " + attacker.handle);
  }
  return notes;
}

function hue(rules) {
  const colored = rules?.mana_cost.match(/[WUBRG]/g);
  if (colored) return new Set(colored).size === 1 ? colored[0] : "multi";
  return rules?.type_line.includes("Land") ? "land" : "artifact";
}

// All choices are the bound public indices from this prompt. Card shortcuts
// are secondary views over the same list, including targets and duplicates.
export function board({ frame, active, catalog, gameMenu, changes, play, manual, passing, stop, passTo }) {
  const { prompt, opening } = frame;
  const { state, actions } = prompt;
  const field = state.public;
  const combat = combatNotes(field.combat);
  const selecting = state.policy_context?.private_combat_selection;
  for (const chosen of selecting?.selected || []) combat.set(chosen.handle, "Selected");
  if (selecting) combat.set(selecting.current_candidate.handle, "Deciding now");
  const action = (a, cls = "action") => button(cls, a.label, () => play(a));
  const choices = rows => el("div", "choices", ...rows.map(a => action(a)));
  const related = card => actions.filter(a => a.label.includes("[" + card.stable.handle + "]"));
  const inspect = (card, back) => {
    const rows = related(card);
    const links = [];
    for (const edge of field.object_relations) {
      if (edge.object.handle === card.stable.handle) {
        if (edge.attached_to) links.push("Attached to " + ref(edge.attached_to));
        if (edge.exiled_by) links.push("Exiled by " + ref(edge.exiled_by));
      }
      if (edge.exiled_by?.handle === card.stable.handle) links.push("Exiled " + ref(edge.object));
    }
    // Keep a single legal shortcut above long rules text on small screens.
    show(faceName(card) + " [" + card.stable.handle + "]",
      rows.length === 1 ? choices(rows) : null, cardDetails(card, catalog),
      ...links.map(text => el("p", "relation", text)),
      combat.has(card.stable.handle) ? el("p", "combat", combat.get(card.stable.handle)) : null,
      rows.length > 1 ? choices(rows) : null,
      back ? button("plain wide", [icon("back"), "Back"], back) : null);
  };
  function tile(card, back) {
    const { handle } = card.stable;
    const name = faceName(card);
    const rules = catalog.cards[name];
    const available = related(card).length > 0;
    const fight = combat.get(handle);
    const notes = conditions(card);
    const type = rules?.type_line.match(/Land|Creature|Artifact|Instant|Sorcery|Enchantment/)?.[0];
    const node = button("card" + (available ? " playable" : "") + (card.tapped ? " tapped" : ""), [
      type ? icon(type) : null,
      el("span", "card-top", el("small", "", handle), mana(rules?.mana_cost)),
      el("strong", "", name),
      el("span", "card-bottom", el("span", fight ? "combat" : "",
        fight || notes[0] || rules?.type_line.split(" - ")[0] || "Card"), el("b", "", stats(card, rules))),
    ], () => inspect(card, back), [name + " [" + handle + "]", ...notes, fight, available ? "choices available" : null].filter(Boolean).join(", "));
    node.dataset.color = hue(rules);
    if (selecting && [selecting.current_candidate.handle, selecting.attacker?.handle].includes(handle)) {
      node.dataset.focus = "combat";
    }
    return node;
  }

  function strip(cards, key, emptyText) {
    const row = el("div", "strip", ...cards.map(card => tile(card)));
    row.dataset.zone = key;
    if (!cards.length) row.append(el("small", "empty", emptyText));
    return row;
  }

  function side(i) {
    const name = i ? "Basilisk" : "You";
    const pool = field.mana_pools[i].map((count, color) => count ?
      (count === 1 ? "" : count) + "WUBRGC"[color] : "").filter(Boolean);
    return button("side", [
      badge(active.decks[i]),
      el("span", "who", el("strong", "", name), el("small", "", active.decks[i])),
      el("span", "zone-count", el("strong", "", field.hand_counts[i]), el("small", "", "Hand")),
      el("span", "zone-count", el("strong", "", field.library_counts[i]), el("small", "", "Deck")),
      el("span", "zone-count", el("strong", "", field.graveyards[i].length), el("small", "", "Grave")),
      el("span", "life", icon("heart"), String(field.life_totals[i])),
      pool.length ? el("span", "pool", "Mana · " + pool.join(" ")) : null,
    ], zones, name + ", " + field.life_totals[i] + " life. View zones");
  }

  function zones() {
    const list = el("div", "zones");
    function zone(title, cards) {
      list.append(el("h3", "", title + " · " + cards.length));
      for (const card of cards) {
        list.append(button("row", ref(card.stable), () => inspect(card, zones)));
      }
    }
    if (field.stack.length) list.append(el("h3", "", "Stack · top first"));
    for (const item of [...field.stack].reverse()) {
      list.append(button("row", stackText(item), () => inspect({ stable: item.source, face_index: item.face_index }, zones)));
    }
    for (const i of [0, 1]) {
      const prefix = i ? "Basilisk’s " : "Your ";
      zone(prefix + "graveyard", field.graveyards[i]);
      if (i && state.known_hand_cards[i].length) zone("Known in Basilisk’s hand", state.known_hand_cards[i]);
      if (state.known_library_cards[i].length) list.append(el("h3", "", prefix + "known library cards"));
      for (const { position, card } of state.known_library_cards[i]) {
        list.append(button("row", prefix + "library · #" + (position + 1) + " · " + ref(card.stable), () => inspect(card, zones)));
      }
    }
    zone("Exile", field.exile);
    show("Zones & stack", list);
  }

  const series = active.bestOfThree ? el("small", "match-score", "Game " + (active.games.length + 1) +
    " · You " + score(active.games).join("–") + " Basilisk") : null;
  const top = el("header", "turn",
    el("div", "turn-title", el("strong", "", opening ? "Opening hand" :
      "Turn " + field.turn + " · " + (field.active_player === "p0" ? "Your turn" : "Basilisk’s turn")),
    el("small", "", opening ? (active.startingSeat ? "You draw first" : "You play first") : phaseName(field.phase))),
    opening ? null : button("round", icon("history"), changes, "Recent changes"),
    button("round", icon("stack"), zones, "Zones and stack"),
    button("round", icon("menu"), gameMenu, "Game menu"),
    series ? el("div", "matchline", series, active.timed ? el("small", "clock") : null) : null);

  const pass = passAction(frame);
  const options = passOptions(frame, manual);
  const to = option => passTo(pass, option);
  const more = () => show("Pass options",
    el("p", "intro", "Stop at the next chance to act if Basilisk responds, the board changes or a choice is required."),
    ...options.map(option => button("row", option.label, () => to(option))));

  const track = el("div", "phases");
  track.setAttribute("aria-label", "Turn phases");
  for (const [i, [target, label]] of stops.entries()) {
    const option = options.find(o => o.target === target);
    const cell = option && !passing ? button("", label, () => to(option), "Pass to " + label) : el("span", "", label);
    if (i === stage(field.phase)) cell.setAttribute("aria-current", "step");
    track.append(cell);
  }
  const keep = opening && actions.find(a => a.label.startsWith("Keep "));
  const mulligan = opening && actions.find(a => a.label.startsWith("Mulligan "));
  const [task, selected] = decisionInfo(field, selecting, actions);
  const all = () => show("Actions", pass || opening ? null : el("h3", "", task),
    selected ? el("small", "", selected) : null, choices(actions));
  const picker = button("secondary", [icon("list"), "Actions (" + actions.length + ")"], all);
  const bar = el("footer", "controls");
  if (keep && mulligan) {
    bar.append(action(mulligan, "secondary"), action(keep, "primary"));
  } else if (pass) {
    if (passing) {
      bar.append(el("span", "passing", passing), button("secondary", "Stop", stop));
    } else {
      const next = options[0];
      const group = el("div", "advance",
        button("primary", next.label, () => to(next)));
      if (options.length > 1) group.append(button("primary more", icon("down"), more, "Pass options"));
      bar.append(picker, group);
    }
  } else {
    if (!opening) {
      bar.classList.add("deciding");
      bar.append(el("div", "prompt", el("h3", "", task),
        selected ? el("small", "", selected) : null));
    }
    const attack = !selecting?.attacker;
    const yes = actions.find(a => a.label.startsWith(attack ? "Attack with " : "Assign "));
    const no = actions.find(a => a.label.startsWith(attack ? "Do not attack with " : "Do not assign "));
    if (selecting && actions.length === 2 && yes && no) {
      bar.append(button("secondary", attack ? "Don’t attack" : "Don’t block", () => play(no), no.label),
        button("primary", attack ? "Attack" : "Block", () => play(yes), yes.label));
    } else {
      bar.append(button("primary wide", ["Choose action (" + actions.length + ")", icon("right")], all));
    }
  }

  if (opening) {
    const help = keep ? "Tap any card to read it before you decide." : "Choose a card to put on the bottom of your library.";
    return [top, el("section", "opening", side(1),
      el("h2", "", keep ? "Keep this hand?" : "Choose a card"),
      el("p", "intro", help),
      el("div", "hand-grid", ...state.own_hand.map(card => tile(card)))), bar];
  }

  const stack = field.stack.length ? button("stack", [icon("stack"),
    el("span", "", "Stack (" + field.stack.length + ") · " + stackText(field.stack.at(-1)))], zones) : null;
  const search = state.extensions.decision_local_library;
  const overview = () => show("Your hand", state.own_hand.length ?
    el("div", "hand-grid", ...state.own_hand.map(card => tile(card, overview))) : el("p", "", "Your hand is empty."));
  const hand = el("section", "hand", button("hand-label", [icon("cards"), "Your hand · " + state.own_hand.length], overview),
    strip(state.own_hand, "hand", "Your hand is empty"));
  return [top, el("section", "battle", side(1),
    strip(field.battlefield[1], "opponent", "Basilisk’s battlefield"), stack,
    track,
    strip(field.battlefield[0], "you", "Your battlefield"), side(0)),
    el("div", "decisions", hand,
      search ? el("div", "search", el("h3", "", "Library"), strip(search.cards, "library", "No cards to choose")) : null), bar];
}
