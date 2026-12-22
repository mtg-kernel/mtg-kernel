// UI primitives. Keep all engine labels and card text as text nodes.
export function el(tag, cls, ...children) {
  const node = document.createElement(tag);
  if (cls) node.className = cls;
  node.append(...children.filter(value => value !== null && value !== undefined));
  return node;
}

export function button(cls, content, click, label) {
  const node = el("button", cls, ...[content].flat());
  node.type = "button";
  if (label) node.setAttribute("aria-label", label);
  node.addEventListener("click", click);
  return node;
}

export function choice(cls, content, selected, click, label) {
  const node = button(cls, content, click, label);
  node.setAttribute("aria-pressed", String(selected));
  return node;
}

export const decks = {
  Burn: ["Direct damage", "#ff956c"],
  Faeries: ["Tempo", "#84bcf2"],
  Affinity: ["Artifacts", "#b5a0fc"],
  CawGates: ["Control", "#f1ce85"],
  Rally: ["Aggro", "#fb858a"],
  Spy: ["Combo", "#87cea1"],
};

const paths = {
  Burn: "M13 2c1 6-5 6-2 11 2-1 3-3 4-5 4 3 5 6 4 9-2 7-13 6-14-1-1-4 1-6 3-8-1 3 0 4 1 4-1-5 3-6 4-10ZM12 22c-4-2-2-5 0-7 0 2 4 4 0 7Z",
  Faeries: "M12 13C10 7 5 6 2 3c0 9 3 12 10 10ZM12 13c2-6 7-7 10-10 0 9-3 12-10 10ZM12 13C7 12 4 16 5 20c5 0 6-4 7-7Zm0 0c5-1 8 3 7 7-5 0-6-4-7-7Zm0-7V2M10 4h4M12 18v3",
  Affinity: "m12 2 8 5v10l-8 5-8-5V7ZM4 7l8 5 8-5m-8 5v10M8 5l8 5v5l-4 2-4-2v-5l8-5",
  CawGates: "M3 21h18M5 21V9l7-6 7 6v12m-10 0v-8q0-3 3-4 3 1 3 4v8M3 9h4m10 0h4M3 3v3m18-3v3",
  Rally: "M6 22V3m0 1c5-5 8 4 15 0l-3 5 3 4c-6 4-10-5-15 0M3 22h6m3-7v5l3-3 3 3v-4",
  Spy: "M2 12Q12-2 22 12 12 26 2 12ZM12 8a4 4 0 1 1-.01 0ZM12 2v2m0 16v2M3 5l2 2m14 10 2 2M3 19l2-2M19 7l2-2",
  history: "M3 5v5h5M3 10a9 9 0 1 1 1 7m8-10v6l4 2",
  help: "M12 3a9 9 0 1 1-.01 0M9 9a3 3 0 1 1 5 2c-1 1-2 1-2 3m0 3v.1",
  check: "m5 12 4 4L19 6",
  list: "M4 5h2m3 0h11M4 12h2m3 0h11M4 19h2m3 0h11",
  down: "m6 9 6 6 6-6",
  right: "M4 12h16m-6-6 6 6-6 6",
  close: "M5 5l14 14M5 19 19 5",
  menu: "M3 6h18M3 12h18M3 18h18",
  cards: "m4 16-2-9 6-2m2-2h11v17H10ZM13 7h5m-5 4h3",
  Land: "M2 19 9 6l2 4 3-7 8 16H2Zm3-6 4-1 3 4 2-5 5 2M1 22h22",
  Creature: "M3 3q1 5 6 4l3-3 3 3q5 1 6-4l-1 8-3 7-5 4-5-4-3-7ZM6 11l4 3m8-3-4 3m-4 3h4",
  Artifact: "M12 2 3 8l9 14 9-14-9-6Zm0 0L8 8l4 14 4-14ZM3 8h18",
  Enchantment: "M12 1Q13 11 22 12 13 13 12 23 11 13 2 12 11 11 12 1ZM5 5l2 2m12 12-2-2M5 19l2-2M19 5l-2 2",
  Instant: "M15 2 4 14l8-1-3 9L20 9l-8 1 3-8Z",
  Sorcery: "M4 12a8 8 0 1 0 16 0 8 8 0 1 0-16 0ZM3 3l9 17 9-17H3Zm0 18 9-17 9 17H3Z",
  heart: "M12 21 4 13C-3 5 7-1 12 7c5-8 15-2 8 6Z",
  stack: "m2 7 10-5 10 5-10 5Zm0 5 10 5 10-5M2 17l10 5 10-5",
  back: "M20 12H4l6-6m-6 6 6 6",
  swords: "m4 3 4 1 12 14-2 2L4 7Zm16 0-4 1-3 4m7-5-1 5-3 3M4 20l5-5m4 3 6-6m-8 6-6-6",
};

export function icon(name) {
  const svg = document.createElementNS("http://www.w3.org/2000/svg", "svg");
  const path = document.createElementNS(svg.namespaceURI, "path");
  svg.setAttribute("viewBox", "0 0 24 24");
  svg.setAttribute("aria-hidden", "true");
  path.setAttribute("d", paths[name]);
  svg.append(path);
  return svg;
}

export function badge(name) {
  const node = el("span", "badge", icon(name));
  node.style.setProperty("--accent", decks[name][1]);
  return node;
}

export function deckChoice(name, selected, onSelect) {
  const [style, color] = decks[name];
  const copy = el("span", "deck-copy", el("strong", "", name), el("small", "", style));
  const node = choice("deck", [badge(name), copy, el("span", "tick", icon("check"))],
    selected, () => onSelect(name), name);
  node.style.setProperty("--accent", color);
  return node;
}

export const sheet = document.querySelector("#sheet");
export const hide = () => sheet.close();

export function show(title, ...items) {
  const heading = el("h2", "", title);
  heading.id = "sheet-title";
  const dismiss = button("round", icon("close"), hide, "Close");
  sheet.replaceChildren(el("div", "sheet-head", heading, dismiss), el("div", "sheet-body", ...items));
  if (!sheet.open) sheet.showModal();
  dismiss.focus({ preventScroll: true });
  sheet.scrollTop = 0;
}

sheet.addEventListener("click", event => {
  if (event.target !== sheet) return;
  const rect = sheet.getBoundingClientRect();
  if (event.clientX < rect.left || event.clientX >= rect.right ||
      event.clientY < rect.top || event.clientY >= rect.bottom) hide();
});

export function confirmAction(title, description, label, action) {
  show(title, el("p", "intro", description),
    button("danger wide", label, () => { hide(); action(); }),
    button("plain wide", "Cancel", hide));
}
