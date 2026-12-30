/**
 * Deterministic seeded Pauper skirmish simulator conforming to mtgk-live-trace/1.
 *
 * Used automatically while the WebAssembly engine files in ./engine/ are not yet
 * deployed, and preserves exact contract parity:
 *   - ready info: { engine, decks: [{ id, name, mainboard: [{ card, count }] }] }
 *   - trace envelope: { trace, compute_ms, wasm_memory_bytes }
 *   - trace.result.compute_ms is always 0 for deterministic trace bytes
 */

const CARD_DB = {
  // Lands
  "Drossforge Bridge": { types: ["Artifact", "Land"], text: "Indestructible. Enters tapped. {T}: Add {B} or {R}." },
  "Slagwoods Bridge": { types: ["Artifact", "Land"], text: "Indestructible. Enters tapped. {T}: Add {R} or {G}." },
  "Mistvault Bridge": { types: ["Artifact", "Land"], text: "Indestructible. Enters tapped. {T}: Add {U} or {B}." },
  "Silverbluff Bridge": { types: ["Artifact", "Land"], text: "Indestructible. Enters tapped. {T}: Add {U} or {R}." },
  "Great Furnace": { types: ["Artifact", "Land"], text: "{T}: Add {R}." },
  "Seat of the Synod": { types: ["Artifact", "Land"], text: "{T}: Add {U}." },
  "Vault of Whispers": { types: ["Artifact", "Land"], text: "{T}: Add {B}." },
  "Twisted Landscape": { types: ["Land"], text: "{T}: Add {C}. {T}, Sacrifice: Search for a basic Swamp, Mountain, or Forest." },
  "Basilisk Gate": { types: ["Land", "Gate"], text: "{T}: Add {C}. {2}, {T}: Target creature gets +X/+X until end of turn, where X is the number of Gates you control." },
  "Azorius Guildgate": { types: ["Land", "Gate"], text: "Enters tapped. {T}: Add {W} or {U}." },
  "Sea Gate": { types: ["Land", "Gate"], text: "Enters tapped. {T}: Add {U} or a chosen color." },
  "Citadel Gate": { types: ["Land", "Gate"], text: "Enters tapped. {T}: Add {W} or a chosen color." },
  "Heap Gate": { types: ["Land", "Gate"], text: "{T}: Add {C}. {1}, {T}: Add one mana of any color. {1}, {T}, Tap an untapped Gate: Create a Treasure token." },
  "Gingerbread Cabin": { types: ["Land", "Forest"], text: "When it enters untapped, create a Food token." },
  "Forest": { types: ["Basic", "Land", "Forest"], text: "{T}: Add {G}." },
  "Snow-Covered Forest": { types: ["Basic", "Snow", "Land", "Forest"], text: "{T}: Add {G}." },
  "Mountain": { types: ["Basic", "Land", "Mountain"], text: "{T}: Add {R}." },
  "Island": { types: ["Basic", "Land", "Island"], text: "{T}: Add {U}." },
  "Swamp": { types: ["Basic", "Land", "Swamp"], text: "{T}: Add {B}." },

  // Creatures
  "Writhing Chrysalis": { types: ["Creature", "Eldrazi", "Drone"], mana_cost: "{2}{R}{G}", power: 2, toughness: 3, text: "Reach. When you cast this spell, create two 0/1 Eldrazi Spawn tokens. Whenever you sacrifice an Eldrazi, put a +1/+1 counter on this." },
  "Refurbished Familiar": { types: ["Artifact", "Creature", "Rat"], mana_cost: "{3}{B}", power: 2, toughness: 1, text: "Affinity for artifacts. Flying. When it enters, each opponent discards a card; if they can't, you draw a card." },
  "Krark-Clan Shaman": { types: ["Creature", "Goblin", "Shaman"], mana_cost: "{R}", power: 1, toughness: 1, text: "Sacrifice an artifact: Deals 1 damage to each creature without flying." },
  "Nyxborn Hydra": { types: ["Enchantment", "Creature", "Hydra"], mana_cost: "{X}{G}", power: 2, toughness: 3, text: "Reach, trample. Enters with X +1/+1 counters." },
  "Burning-Tree Emissary": { types: ["Creature", "Human", "Shaman"], mana_cost: "{R/G}{R/G}", power: 2, toughness: 2, text: "When it enters, add {R}{G}." },
  "Goblin Bushwhacker": { types: ["Creature", "Goblin", "Warrior"], mana_cost: "{R}", power: 1, toughness: 1, text: "Kicker {R}. When it enters, if kicked, creatures you control get +1/+0 and gain haste until end of turn." },
  "Goblin Tomb Raider": { types: ["Creature", "Goblin", "Pirate"], mana_cost: "{R}", power: 1, toughness: 2, text: "As long as you control an artifact, gets +1/+0 and has haste." },
  "Voldaren Epicure": { types: ["Creature", "Vampire"], mana_cost: "{R}", power: 1, toughness: 1, text: "When it enters, deals 1 damage to each opponent and create a Blood token." },
  "Clockwork Percussionist": { types: ["Artifact", "Creature", "Monkey", "Toy"], mana_cost: "{R}", power: 1, toughness: 1, text: "Haste. When it dies, exile the top card of your library; you may play it until end of next turn." },
  "Myr Enforcer": { types: ["Artifact", "Creature", "Myr"], mana_cost: "{7}", power: 4, toughness: 4, text: "Affinity for artifacts." },
  "Llanowar Elves": { types: ["Creature", "Elf", "Druid"], mana_cost: "{G}", power: 1, toughness: 1, text: "{T}: Add {G}." },
  "Priest of Titania": { types: ["Creature", "Elf", "Druid"], mana_cost: "{1}{G}", power: 1, toughness: 1, text: "{T}: Add {G} for each Elf on the battlefield." },
  "Quirion Ranger": { types: ["Creature", "Elf", "Ranger"], mana_cost: "{G}", power: 1, toughness: 1, text: "Return a Forest you control to its owner's hand: Untap target creature." },
  "Timberwatch Elf": { types: ["Creature", "Elf"], mana_cost: "{2}{G}", power: 1, toughness: 2, text: "{T}: Target creature gets +X/+X until end of turn, where X is the number of Elves on the battlefield." },
  "Wellwisher": { types: ["Creature", "Elf"], mana_cost: "{1}{G}", power: 1, toughness: 1, text: "{T}: You gain 1 life for each Elf on the battlefield." },
  "Avenging Hunter": { types: ["Creature", "Dragon", "Ranger"], mana_cost: "{4}{G}", power: 5, toughness: 4, text: "Trample. When it enters, you take the initiative." },
  "Balustrade Spy": { types: ["Creature", "Vampire", "Rogue"], mana_cost: "{3}{B}", power: 2, toughness: 3, text: "Flying. When it enters, target player reveals cards from the top of their library until they reveal a land card, then puts those cards into their graveyard." },
  "Lotleth Giant": { types: ["Creature", "Zombie", "Giant"], mana_cost: "{6}{B}", power: 6, toughness: 5, text: "Undergrowth: When it enters, it deals 1 damage to target opponent for each creature card in your graveyard." },
  "Generous Ent": { types: ["Creature", "Treefolk"], mana_cost: "{5}{G}", power: 5, toughness: 7, text: "Reach. When it enters, create a Food token. Forestcycling {1}." },
  "Troll of Khazad-dum": { types: ["Creature", "Troll"], mana_cost: "{5}{B}", power: 6, toughness: 5, text: "Super-menace. Swampcycling {1}." },
  "Tinder Wall": { types: ["Creature", "Plant", "Wall"], mana_cost: "{G}", power: 0, toughness: 3, text: "Defender. Sacrifice: Add {R}{R}." },
  "Guttersnipe": { types: ["Creature", "Goblin", "Shaman"], mana_cost: "{2}{R}", power: 2, toughness: 2, text: "Whenever you cast an instant or sorcery spell, Guttersnipe deals 2 damage to each opponent." },
  "Sneaky Snacker": { types: ["Creature", "Faerie", "Rogue"], mana_cost: "{U}{B}", power: 2, toughness: 1, text: "Flying. When you draw your third card in a turn, return this from your graveyard to the battlefield tapped." },
  "Squadron Hawk": { types: ["Creature", "Bird"], mana_cost: "{1}{W}", power: 1, toughness: 1, text: "Flying. When it enters, you may search your library for up to three cards named Squadron Hawk and put them into your hand." },
  "Sacred Cat": { types: ["Creature", "Cat"], mana_cost: "{W}", power: 1, toughness: 1, text: "Lifelink. Embalm {W}." },
  "Guardian of the Guildpact": { types: ["Creature", "Spirit"], mana_cost: "{3}{W}", power: 2, toughness: 3, text: "Protection from monocolored." },
  "Outlaw Medic": { types: ["Creature", "Human", "Rogue"], mana_cost: "{1}{W}", power: 1, toughness: 3, text: "Lifelink. When it dies, draw a card." },
  "Faerie Seer": { types: ["Creature", "Faerie", "Wizard"], mana_cost: "{U}", power: 1, toughness: 1, text: "Flying. When it enters, scry 2." },
  "Faerie Miscreant": { types: ["Creature", "Faerie", "Rogue"], mana_cost: "{U}", power: 1, toughness: 1, text: "Flying. When it enters, if you control another Faerie Miscreant, draw a card." },
  "Spellstutter Sprite": { types: ["Creature", "Faerie", "Wizard"], mana_cost: "{1}{U}", power: 1, toughness: 1, text: "Flash, flying. When it enters, counter target spell with mana value X or less, where X is the number of Faeries you control." },
  "Ninja of the Deep Hours": { types: ["Creature", "Human", "Ninja"], mana_cost: "{3}{U}", power: 2, toughness: 2, text: "Ninjutsu {1}{U}. Whenever it deals combat damage to a player, you may draw a card." },
  "Moon-Circuit Hacker": { types: ["Enchantment", "Creature", "Human", "Ninja"], mana_cost: "{1}{U}", power: 2, toughness: 1, text: "Ninjutsu {U}. Whenever it deals combat damage to a player, you may draw a card." },

  // Other permanents (artifacts & enchantments)
  "Ichor Wellspring": { types: ["Artifact"], mana_cost: "{2}", text: "When it enters or is put into a graveyard from the battlefield, draw a card." },
  "Lembas": { types: ["Artifact", "Food"], mana_cost: "{2}", text: "When it enters, scry 1, then draw a card. {2}, {T}, Sacrifice: You gain 3 life." },
  "Blood Fountain": { types: ["Artifact"], mana_cost: "{B}", text: "When it enters, create a Blood token. {3}{B}, {T}, Sacrifice: Return up to two target creature cards from your graveyard to your hand." },
  "Nihil Spellbomb": { types: ["Artifact"], mana_cost: "{1}", text: "{T}, Sacrifice: Exile target player's graveyard. When it goes to a graveyard, you may pay {B} to draw a card." },
  "Makeshift Munitions": { types: ["Enchantment"], mana_cost: "{1}{R}", text: "{1}, Sacrifice an artifact or creature: Deals 1 damage to any target." },
  "Experimental Synthesizer": { types: ["Artifact"], mana_cost: "{R}", text: "When it enters or leaves, exile the top card of your library; you may play it this turn. {2}{R}, Sacrifice: Create a 2/2 Samurai token." },
  "Cryogen Relic": { types: ["Artifact"], mana_cost: "{1}{U}", text: "When it enters or leaves, draw a card." },
  "Black Mage's Rod": { types: ["Artifact", "Equipment"], mana_cost: "{1}{B}", text: "When it enters, create a 1/1 Hero token and attach this to it." },
  "Lotus Petal": { types: ["Artifact"], mana_cost: "{0}", text: "{T}, Sacrifice: Add one mana of any color." },
  "The Modern Age": { types: ["Enchantment", "Saga"], mana_cost: "{1}{U}", text: "I, II: Draw a card, then discard a card. III: Exile and return transformed as Vector Glider." },
  "Journey to Nowhere": { types: ["Enchantment"], mana_cost: "{1}{W}", text: "When it enters, exile target creature." },
  "Bind the Monster": { types: ["Enchantment", "Aura"], mana_cost: "{U}", text: "Tap enchanted creature; it doesn't untap during its controller's untap step." },

  // Instants & Sorceries
  "Cleansing Wildfire": { types: ["Sorcery"], mana_cost: "{1}{R}", text: "Destroy target land. Its controller may search for a basic land. Draw a card." },
  "Cast Down": { types: ["Instant"], mana_cost: "{1}{B}", text: "Destroy target nonlegendary creature." },
  "Fanatical Offering": { types: ["Instant"], mana_cost: "{1}{B}", text: "Sacrifice an artifact or creature. Draw two cards and create a Map token." },
  "Pulse of Murasa": { types: ["Instant"], mana_cost: "{2}{G}", text: "Return target creature or land card from a graveyard to its owner's hand. You gain 6 life." },
  "Galvanic Blast": { types: ["Instant"], mana_cost: "{R}", text: "Deals 2 damage to any target. Metalcraft: Deals 4 damage instead if you control three or more artifacts." },
  "Lightning Bolt": { types: ["Instant"], mana_cost: "{R}", text: "Lightning Bolt deals 3 damage to any target." },
  "Chain Lightning": { types: ["Sorcery"], mana_cost: "{R}", text: "Deals 3 damage to any target." },
  "Rally at the Hornburg": { types: ["Sorcery"], mana_cost: "{1}{R}", text: "Create two 1/1 Human Soldier tokens. Humans you control gain haste until end of turn." },
  "Reckless Impulse": { types: ["Sorcery"], mana_cost: "{1}{R}", text: "Exile the top two cards of your library. Until the end of your next turn, you may play them." },
  "Thoughtcast": { types: ["Sorcery"], mana_cost: "{4}{U}", text: "Affinity for artifacts. Draw two cards." },
  "Reckoner's Bargain": { types: ["Instant"], mana_cost: "{1}{B}", text: "Sacrifice an artifact or creature. You gain life equal to its mana value. Draw two cards." },
  "Lead the Stampede": { types: ["Sorcery"], mana_cost: "{2}{G}", text: "Look at the top five cards of your library. Reveal any number of creature cards and put them into your hand." },
  "Winding Way": { types: ["Sorcery"], mana_cost: "{1}{G}", text: "Choose creature or land. Reveal the top four cards and put all chosen type into your hand." },
  "Dread Return": { types: ["Sorcery"], mana_cost: "{2}{B}{B}", text: "Return target creature card from your graveyard to the battlefield. Flashback: Sacrifice three creatures." },
  "Land Grant": { types: ["Sorcery"], mana_cost: "{1}{G}", text: "Reveal your hand with no lands to cast for free. Search your library for a Forest." },
  "Fireblast": { types: ["Instant"], mana_cost: "{4}{R}{R}", text: "You may sacrifice two Mountains rather than pay this spell's mana cost. Deals 4 damage to any target." },
  "Lava Dart": { types: ["Instant"], mana_cost: "{R}", text: "Deals 1 damage to any target. Flashback: Sacrifice a Mountain." },
  "Faithless Looting": { types: ["Sorcery"], mana_cost: "{R}", text: "Draw two cards, then discard two cards. Flashback {2}{R}." },
  "Fiery Temper": { types: ["Instant"], mana_cost: "{1}{R}{R}", text: "Deals 3 damage to any target. Madness {R}." },
  "Brainstorm": { types: ["Instant"], mana_cost: "{U}", text: "Draw three cards, then put two cards from your hand on top of your library." },
  "Prismatic Strands": { types: ["Instant"], mana_cost: "{2}{W}", text: "Prevent all damage that sources of the chosen color would deal this turn." },
  "Counterspell": { types: ["Instant"], mana_cost: "{U}{U}", text: "Counter target spell." },
  "Preordain": { types: ["Sorcery"], mana_cost: "{U}", text: "Scry 2, then draw a card." },
  "Snap": { types: ["Instant"], mana_cost: "{1}{U}", text: "Return target creature to its owner's hand. Untap up to two lands." },
  "Of One Mind": { types: ["Sorcery"], mana_cost: "{2}{U}", text: "Costs {2} less if you control a Human and a non-Human creature. Draw two cards." },
  "Force Spike": { types: ["Instant"], mana_cost: "{U}", text: "Counter target spell unless its controller pays {1}." },

  // Tokens (bare names matching web/TRACE.md, which strips the kernel's " Token" suffix)
  "Blood": { types: ["Artifact", "Blood"], token: true, text: "{1}, {T}, Discard a card, Sacrifice: Draw a card." },
  "Human Soldier": { types: ["Creature", "Human", "Soldier"], power: 1, toughness: 1, token: true, text: "Token creature." },
  "Eldrazi Spawn": { types: ["Creature", "Eldrazi", "Spawn"], power: 0, toughness: 1, token: true, text: "Sacrifice this creature: Add {C}." },
  "Map": { types: ["Artifact", "Map"], token: true, text: "{1}, {T}, Sacrifice: Target creature explores." },
  "Food": { types: ["Artifact", "Food"], token: true, text: "{2}, {T}, Sacrifice: You gain 3 life." },
  "Samurai": { types: ["Creature", "Samurai"], power: 2, toughness: 2, token: true, text: "Vigilance." },
  "Treasure": { types: ["Artifact", "Treasure"], token: true, text: "{T}, Sacrifice: Add one mana of any color." },
  "Hero": { types: ["Creature", "Hero"], power: 1, toughness: 1, token: true, text: "Token creature." },
};

const DECK_TEMPLATES = {
  Wildfire: {
    id: "Wildfire",
    name: "Jund Wildfire",
    lands: ["Drossforge Bridge", "Slagwoods Bridge", "Twisted Landscape", "Swamp", "Mountain", "Forest"],
    creatures: ["Writhing Chrysalis", "Refurbished Familiar", "Krark-Clan Shaman", "Nyxborn Hydra"],
    artifacts: ["Ichor Wellspring", "Lembas", "Blood Fountain", "Nihil Spellbomb", "Makeshift Munitions"],
    spells: ["Cleansing Wildfire", "Cast Down", "Fanatical Offering", "Pulse of Murasa"],
    burn: ["Galvanic Blast"],
    counters: [],
  },
  Rally: {
    id: "Rally",
    name: "Mono-Red Rally",
    lands: ["Great Furnace", "Mountain"],
    creatures: ["Goblin Tomb Raider", "Voldaren Epicure", "Burning-Tree Emissary", "Goblin Bushwhacker", "Clockwork Percussionist"],
    artifacts: ["Experimental Synthesizer"],
    spells: ["Rally at the Hornburg", "Reckless Impulse"],
    burn: ["Galvanic Blast", "Lightning Bolt", "Chain Lightning"],
    counters: [],
  },
  Affinity: {
    id: "Affinity",
    name: "Grixis Affinity",
    lands: ["Drossforge Bridge", "Mistvault Bridge", "Silverbluff Bridge", "Seat of the Synod", "Vault of Whispers", "Great Furnace"],
    creatures: ["Myr Enforcer", "Refurbished Familiar", "Krark-Clan Shaman"],
    artifacts: ["Ichor Wellspring", "Blood Fountain", "Cryogen Relic", "Black Mage's Rod", "Nihil Spellbomb"],
    spells: ["Thoughtcast", "Fanatical Offering", "Reckoner's Bargain", "Cast Down"],
    burn: ["Galvanic Blast"],
    counters: [],
  },
  Elves: {
    id: "Elves",
    name: "Elves",
    lands: ["Forest", "Snow-Covered Forest", "Gingerbread Cabin"],
    creatures: ["Llanowar Elves", "Priest of Titania", "Quirion Ranger", "Timberwatch Elf", "Wellwisher", "Avenging Hunter"],
    artifacts: [],
    spells: ["Lead the Stampede", "Winding Way"],
    burn: [],
    counters: [],
  },
  Spy: {
    id: "Spy",
    name: "Spy Combo",
    lands: ["Forest"],
    creatures: ["Balustrade Spy", "Lotleth Giant", "Generous Ent", "Troll of Khazad-dum", "Tinder Wall", "Quirion Ranger"],
    artifacts: ["Lotus Petal"],
    spells: ["Dread Return", "Land Grant", "Lead the Stampede"],
    burn: [],
    counters: [],
  },
  Burn: {
    id: "Burn",
    name: "Mono-Red Burn",
    lands: ["Mountain", "Great Furnace"],
    creatures: ["Voldaren Epicure", "Guttersnipe", "Sneaky Snacker"],
    artifacts: ["Experimental Synthesizer"],
    spells: ["Faithless Looting", "Reckless Impulse"],
    burn: ["Lightning Bolt", "Chain Lightning", "Fireblast", "Lava Dart", "Fiery Temper"],
    counters: [],
  },
  CawGates: {
    id: "CawGates",
    name: "Caw-Gates",
    lands: ["Basilisk Gate", "Azorius Guildgate", "Sea Gate", "Citadel Gate", "Heap Gate", "Island"],
    creatures: ["Squadron Hawk", "Sacred Cat", "Guardian of the Guildpact", "Outlaw Medic"],
    artifacts: ["The Modern Age", "Journey to Nowhere"],
    spells: ["Brainstorm", "Prismatic Strands"],
    burn: [],
    counters: ["Counterspell"],
  },
  Faeries: {
    id: "Faeries",
    name: "Mono-Blue Faeries",
    lands: ["Island"],
    creatures: ["Faerie Seer", "Faerie Miscreant", "Spellstutter Sprite", "Ninja of the Deep Hours", "Moon-Circuit Hacker"],
    artifacts: ["Bind the Monster"],
    spells: ["Preordain", "Snap", "Of One Mind"],
    burn: [],
    counters: ["Counterspell", "Force Spike"],
  },
};

export function getMockReadyInfo() {
  const decks = Object.values(DECK_TEMPLATES).map((d) => ({
    id: d.id,
    name: d.name,
    mainboard: buildMainboardSummary(d),
  }));
  return {
    engine: {
      kernel_commit: "mock-preview",
      bot: "Basilisk 3",
      bot_state_sha256: "preview-not-loaded",
    },
    decks,
  };
}

function buildMainboardSummary(tpl) {
  const counts = [];
  const all = [...tpl.lands, ...tpl.creatures, ...tpl.artifacts, ...tpl.spells, ...tpl.burn, ...tpl.counters];
  const unique = [...new Set(all)];
  let remaining = 60;
  unique.forEach((card, i) => {
    const isLast = i === unique.length - 1;
    const count = isLast ? Math.max(1, remaining) : Math.min(4, Math.max(1, Math.floor(remaining / (unique.length - i))));
    counts.push({ card, count });
    remaining -= count;
  });
  return counts;
}

/**
 * SplitMix64-inspired deterministic PRNG from BigInt seed + string salt.
 */
function createRng(seedStr, salt) {
  let state = 0x9e3779b97f4a7c15n;
  try {
    state ^= BigInt(seedStr);
  } catch {
    state ^= 123456789n;
  }
  for (let i = 0; i < salt.length; i++) {
    state = (state * 6364136223846793005n + BigInt(salt.charCodeAt(i) + 1)) & 0xffffffffffffffffn;
  }
  return function nextFloat() {
    state = (state + 0x9e3779b97f4a7c15n) & 0xffffffffffffffffn;
    let z = state;
    z = ((z ^ (z >> 30n)) * 0xbf58476d1ce4e5b9n) & 0xffffffffffffffffn;
    z = ((z ^ (z >> 27n)) * 0x94d049bb133111ebn) & 0xffffffffffffffffn;
    z = z ^ (z >> 31n);
    return Number(z & 0x1fffffffffffffn) / 0x20000000000000;
  };
}

function pick(rng, arr) {
  return arr[Math.floor(rng() * arr.length)];
}

function makeCandidates(rng, chosenLabel, altLabels, sharpness = 0.65) {
  const uniqueAlts = [];
  for (const l of altLabels) {
    if (l && l !== chosenLabel && !uniqueAlts.includes(l)) {
      uniqueAlts.push(l);
    }
    if (uniqueAlts.length >= 4) break;
  }
  if (!uniqueAlts.length) {
    return {
      chosenIndex: 0,
      candidates: [{ index: 0, label: chosenLabel, p: 1 }],
    };
  }

  // Sometimes generate a nail-biter split where chosen is 42% vs 39% runner-up.
  const isCloseCall = rng() < 0.34;
  const rawWeights = [];
  if (isCloseCall) {
    rawWeights.push(0.36 + rng() * 0.14);
    rawWeights.push(0.28 + rng() * 0.14);
  } else {
    rawWeights.push(sharpness + rng() * (0.94 - sharpness));
    rawWeights.push(0.05 + rng() * 0.2);
  }
  for (let i = 2; i < uniqueAlts.length + 1; i++) {
    rawWeights.push(0.015 + rng() * (0.09 / i));
  }

  const sum = rawWeights.reduce((a, b) => a + b, 0);
  const probs = rawWeights.map((w) => w / sum);

  // Occasionally let the bot sample the #2 candidate on a close decision (~15%).
  const swapTop = isCloseCall && rng() < 0.25 && probs.length >= 2;
  const labels = [chosenLabel, ...uniqueAlts];
  const entries = labels.map((label, idx) => ({
    index: idx,
    label,
    p: Math.round((swapTop ? (idx === 0 ? probs[1] : idx === 1 ? probs[0] : probs[idx]) : probs[idx]) * 1000) / 1000,
  }));

  return {
    chosenIndex: 0,
    candidates: entries.sort((a, b) => b.p - a.p),
  };
}

function cloneState(players, stack) {
  return {
    players: players.map((p) => ({
      life: p.life,
      library: p.library,
      poison: p.poison || 0,
      hand: p.hand.map((c) => ({ id: c.id, uid: c.uid, card: c.card, token: c.token || undefined })),
      battlefield: p.battlefield.map((b) => ({
        id: b.id,
        uid: b.uid,
        card: b.card,
        token: b.token || undefined,
        tapped: Boolean(b.tapped),
        attacking: b.attacking ? true : undefined,
        blocking: typeof b.blocking === "number" ? b.blocking : undefined,
        power: typeof b.power === "number" ? b.power : undefined,
        toughness: typeof b.toughness === "number" ? b.toughness : undefined,
        damage: b.damage > 0 ? b.damage : undefined,
        counters: b.counters && Object.keys(b.counters).length ? { ...b.counters } : undefined,
        summoning_sick: b.summoning_sick ? true : undefined,
      })),
      graveyard: p.graveyard.map((c) => ({ id: c.id, uid: c.uid, card: c.card, token: c.token || undefined })),
      exile: p.exile.map((c) => ({ id: c.id, uid: c.uid, card: c.card, token: c.token || undefined })),
    })),
    stack: stack.map((s) => ({
      id: s.id,
      label: s.label,
      controller: s.controller,
      card: s.card,
    })),
  };
}

/**
 * Play one complete deterministic Pauper game for (seed, [deckA, deckB], startingSeat).
 */
export function playMockGame({ seed, decks, startingSeat }) {
  const t0 = performance.now();
  const deckA = DECK_TEMPLATES[decks[0]] || DECK_TEMPLATES.Wildfire;
  const deckB = DECK_TEMPLATES[decks[1]] || DECK_TEMPLATES.Rally;
  const firstSeat = startingSeat === 1 ? 1 : 0;
  const rng = createRng(seed, `${deckA.id}:${deckB.id}:${firstSeat}`);

  let nextId = 100;
  const makeObj = (cardName, isToken = false) => {
    const id = nextId++;
    return { id, uid: id, card: cardName, token: isToken };
  };

  const makeCardForDeck = (tpl, forceKind = null) => {
    if (forceKind === "land") return makeObj(pick(rng, tpl.lands));
    if (forceKind === "creature" && tpl.creatures.length) return makeObj(pick(rng, tpl.creatures));
    if (forceKind === "artifact" && tpl.artifacts.length) return makeObj(pick(rng, tpl.artifacts));
    if (forceKind === "burn" && tpl.burn.length) return makeObj(pick(rng, tpl.burn));
    if (forceKind === "counter" && tpl.counters.length) return makeObj(pick(rng, tpl.counters));
    const r = rng();
    if (r < 0.30) return makeObj(pick(rng, tpl.lands));
    if (r < 0.62 && tpl.creatures.length) return makeObj(pick(rng, tpl.creatures));
    if (r < 0.78 && tpl.artifacts.length) return makeObj(pick(rng, tpl.artifacts));
    if (r < 0.90 && tpl.burn.length) return makeObj(pick(rng, tpl.burn));
    if (r < 0.96 && tpl.counters.length) return makeObj(pick(rng, tpl.counters));
    if (tpl.spells.length) return makeObj(pick(rng, tpl.spells));
    return makeObj(pick(rng, tpl.creatures));
  };

  const buildOpeningHand = (tpl) => {
    const hand = [
      makeCardForDeck(tpl, "land"),
      makeCardForDeck(tpl, "land"),
      makeCardForDeck(tpl, "creature"),
      makeCardForDeck(tpl, "creature"),
      makeCardForDeck(tpl, tpl.artifacts.length ? "artifact" : "creature"),
      makeCardForDeck(tpl, tpl.burn.length ? "burn" : tpl.counters.length ? "counter" : null),
      makeCardForDeck(tpl, null),
    ];
    return hand;
  };

  const tpls = [deckA, deckB];
  const players = [
    { life: 20, library: 53, poison: 0, hand: buildOpeningHand(deckA), battlefield: [], graveyard: [], exile: [] },
    { life: 20, library: 53, poison: 0, hand: buildOpeningHand(deckB), battlefield: [], graveyard: [], exile: [] },
  ];
  const stack = [];
  const frames = [];
  const usedCards = new Set();

  const registerUsed = () => {
    for (const p of players) {
      for (const z of [p.hand, p.battlefield, p.graveyard, p.exile]) {
        for (const o of z) usedCards.add(o.card);
      }
    }
    for (const s of stack) if (s.card) usedCards.add(s.card);
  };

  const pushFrame = ({ turn, phase, step, active, actor, forced = false, choice, alts = [], sharpness = 0.65 }) => {
    registerUsed();
    let candidates;
    let choiceObj = { index: 0, ...choice };
    if (!forced) {
      const built = makeCandidates(rng, choice.label, alts, sharpness);
      choiceObj.index = built.chosenIndex;
      candidates = built.candidates;
    }
    frames.push({
      turn,
      phase,
      step,
      active_seat: active,
      actor,
      forced,
      choice: choiceObj,
      candidates,
      state: cloneState(players, stack),
    });
  };

  const isLandCard = (name) => (CARD_DB[name]?.types || []).includes("Land");
  const isCreatureCard = (name) => (CARD_DB[name]?.types || []).includes("Creature");
  const isPermanentCard = (name) => {
    const t = CARD_DB[name]?.types || [];
    return t.includes("Land") || t.includes("Creature") || t.includes("Artifact") || t.includes("Enchantment");
  };

  const toPermanent = (obj, tapped = false, sick = false) => {
    const def = CARD_DB[obj.card] || {};
    return {
      ...obj,
      tapped,
      attacking: false,
      blocking: undefined,
      power: def.power,
      toughness: def.toughness,
      damage: 0,
      counters: obj.card === "The Modern Age" ? { lore: 1 } : undefined,
      summoning_sick: sick && isCreatureCard(obj.card),
    };
  };

  const tapLands = (player, count) => {
    let tapped = 0;
    for (const perm of player.battlefield) {
      if (isLandCard(perm.card) && !perm.tapped && tapped < count) {
        perm.tapped = true;
        tapped++;
      }
    }
    return tapped;
  };

  const drawCards = (seat, count) => {
    const p = players[seat];
    for (let i = 0; i < count && p.library > 0; i++) {
      p.library--;
      if (p.hand.length < 9) {
        p.hand.push(makeCardForDeck(tpls[seat]));
      }
    }
  };

  // Opening keep decisions for both seats
  pushFrame({
    turn: 1,
    phase: "beginning",
    step: "upkeep",
    active: firstSeat,
    actor: firstSeat,
    choice: { label: "Keep opening 7", kind: "keep" },
    alts: ["Mulligan to 6"],
    sharpness: 0.86,
  });
  pushFrame({
    turn: 1,
    phase: "beginning",
    step: "upkeep",
    active: firstSeat,
    actor: 1 - firstSeat,
    choice: { label: "Keep opening 7", kind: "keep" },
    alts: ["Mulligan to 6"],
    sharpness: 0.82,
  });

  let winner = null;
  let reason = "life_zero";
  let turnNumber = 1;
  const maxHalfTurns = 15 + Math.floor(rng() * 5);

  for (let halfTurn = 0; halfTurn < maxHalfTurns && winner === null; halfTurn++) {
    turnNumber = Math.floor(halfTurn / 2) + 1;
    const active = halfTurn % 2 === 0 ? firstSeat : 1 - firstSeat;
    const opp = 1 - active;
    const me = players[active];
    const foe = players[opp];

    // Untap & clear summoning sickness / combat state
    for (const perm of me.battlefield) {
      perm.tapped = false;
      perm.attacking = false;
      perm.blocking = undefined;
      perm.damage = 0;
      perm.summoning_sick = false;
      if (perm.card === "The Modern Age" && perm.counters?.lore) {
        perm.counters.lore = Math.min(3, perm.counters.lore + 1);
      }
    }
    for (const perm of foe.battlefield) {
      perm.attacking = false;
      perm.blocking = undefined;
      perm.damage = 0;
    }

    // Draw step (skip on very first half-turn)
    if (halfTurn > 0) {
      drawCards(active, 1);
      pushFrame({
        turn: turnNumber,
        phase: "beginning",
        step: "draw",
        active,
        actor: active,
        forced: true,
        choice: { label: "Pass", kind: "pass" },
      });
    }

    // Main 1: Land drop
    const landIdx = me.hand.findIndex((c) => isLandCard(c.card));
    if (landIdx >= 0) {
      const [land] = me.hand.splice(landIdx, 1);
      const entersTapped =
        land.card.includes("Bridge") ||
        land.card.includes("Guildgate") ||
        land.card === "Sea Gate" ||
        land.card === "Citadel Gate";
      me.battlefield.push(toPermanent(land, entersTapped, false));
      const otherHandAlts = me.hand.slice(0, 3).map((c) => (isLandCard(c.card) ? `Play ${c.card}` : `Cast ${c.card}`));
      otherHandAlts.push("Pass");
      pushFrame({
        turn: turnNumber,
        phase: "precombat_main",
        step: "main1",
        active,
        actor: active,
        choice: { label: `Play ${land.card}`, kind: "play_land", card: land.card },
        alts: otherHandAlts,
        sharpness: 0.78,
      });

      if (land.card === "Gingerbread Cabin") {
        me.battlefield.push(toPermanent(makeObj("Food", true), false, false));
      }
    }

    // Main 1: Cast 1 or 2 spells based on turn & available lands
    const untappedLands = me.battlefield.filter((p) => isLandCard(p.card) && !p.tapped).length;
    const maxCasts = turnNumber >= 3 && rng() < 0.58 ? 2 : 1;

    for (let castIdx = 0; castIdx < maxCasts && winner === null; castIdx++) {
      const nonLands = me.hand.filter((c) => !isLandCard(c.card) && !tpls[active].counters.includes(c.card));
      if (!nonLands.length) break;
      const chosen = nonLands[Math.floor(rng() * nonLands.length)];
      const handPos = me.hand.findIndex((c) => c.uid === chosen.uid);
      if (handPos < 0) break;

      const alts = me.hand
        .filter((c) => c.uid !== chosen.uid && !isLandCard(c.card))
        .slice(0, 3)
        .map((c) => `Cast ${c.card}`);
      alts.push("Pass");

      // Tap lands and move spell to stack
      tapLands(me, Math.min(untappedLands || 1, 1 + Math.floor(turnNumber / 2)));
      me.hand.splice(handPos, 1);
      const stackItem = {
        id: chosen.id,
        uid: chosen.uid,
        label: chosen.card,
        controller: active,
        card: chosen.card,
      };
      stack.push(stackItem);

      pushFrame({
        turn: turnNumber,
        phase: "precombat_main",
        step: "main1",
        active,
        actor: active,
        choice: { label: `Cast ${chosen.card}`, kind: "cast_spell", card: chosen.card },
        alts,
        sharpness: 0.56,
      });

      // Opponent may counterspell if holding one and has an untapped land
      const counterIdx = foe.hand.findIndex((c) => tpls[opp].counters.includes(c.card));
      const foeUntappedLands = foe.battlefield.filter((p) => isLandCard(p.card) && !p.tapped).length;
      if (counterIdx >= 0 && foeUntappedLands >= 1 && rng() < 0.45) {
        const [counterCard] = foe.hand.splice(counterIdx, 1);
        tapLands(foe, 1);
        stack.push({
          id: counterCard.id,
          uid: counterCard.uid,
          label: `${counterCard.card} -> ${chosen.card}`,
          controller: opp,
          card: counterCard.card,
        });
        pushFrame({
          turn: turnNumber,
          phase: "precombat_main",
          step: "main1",
          active,
          actor: opp,
          choice: { label: `Cast ${counterCard.card}`, kind: "cast_spell", card: counterCard.card, targets: [chosen.card] },
          alts: ["Pass", ...foe.hand.slice(0, 2).map((c) => `Cast ${c.card}`)],
          sharpness: 0.62,
        });

        // Resolve counterspell: both leave stack
        stack.pop();
        stack.pop();
        if (counterCard.card === "Spellstutter Sprite") {
          foe.battlefield.push(toPermanent(counterCard, false, true));
        } else {
          foe.graveyard.push(counterCard);
        }
        me.graveyard.push(chosen);
        pushFrame({
          turn: turnNumber,
          phase: "precombat_main",
          step: "main1",
          active,
          actor: active,
          forced: true,
          choice: { label: "Pass", kind: "pass" },
        });
        continue;
      } else {
        // Opponent passes priority (trivial frame skippable in playback)
        pushFrame({
          turn: turnNumber,
          phase: "precombat_main",
          step: "main1",
          active,
          actor: opp,
          forced: true,
          choice: { label: "Pass", kind: "pass" },
        });
      }

      // Resolve spell from stack
      stack.pop();
      if (isPermanentCard(chosen.card)) {
        const hasHaste =
          chosen.card === "Clockwork Percussionist" ||
          chosen.card === "Goblin Tomb Raider" ||
          chosen.card === "Goblin Bushwhacker";
        const perm = toPermanent(chosen, false, !hasHaste);
        if (chosen.card === "Nyxborn Hydra") {
          const x = Math.min(4, Math.max(1, turnNumber - 1));
          perm.counters = { plus_one_plus_one: x };
          perm.power = x;
          perm.toughness = x + 1;
        }
        me.battlefield.push(perm);

        // ETB effects
        if (chosen.card === "Writhing Chrysalis") {
          me.battlefield.push(toPermanent(makeObj("Eldrazi Spawn", true), false, true));
          me.battlefield.push(toPermanent(makeObj("Eldrazi Spawn", true), false, true));
          perm.counters = { plus_one_plus_one: 1 };
          perm.power = 3;
          perm.toughness = 4;
        } else if (chosen.card === "Voldaren Epicure") {
          foe.life -= 1;
          me.battlefield.push(toPermanent(makeObj("Blood", true), false, false));
        } else if (chosen.card === "Blood Fountain") {
          me.battlefield.push(toPermanent(makeObj("Blood", true), false, false));
        } else if (chosen.card === "Black Mage's Rod") {
          me.battlefield.push(toPermanent(makeObj("Hero", true), false, true));
        } else if (chosen.card === "Experimental Synthesizer" || chosen.card === "Ichor Wellspring" || chosen.card === "Lembas" || chosen.card === "Cryogen Relic") {
          drawCards(active, 1);
          if (chosen.card === "Lembas" && me.life < 16) me.life += 3;
        } else if (chosen.card === "Squadron Hawk") {
          if (me.library >= 2 && me.hand.length < 8) {
            me.library -= 2;
            me.hand.push(makeObj("Squadron Hawk"));
            me.hand.push(makeObj("Squadron Hawk"));
          }
        } else if (chosen.card === "Goblin Bushwhacker") {
          for (const c of me.battlefield) {
            if (isCreatureCard(c.card)) {
              c.summoning_sick = false;
              c.power = (c.power || 1) + 1;
            }
          }
        } else if (chosen.card === "Journey to Nowhere") {
          const targetIdx = foe.battlefield.findIndex((p) => isCreatureCard(p.card));
          if (targetIdx >= 0) {
            const [exiled] = foe.battlefield.splice(targetIdx, 1);
            foe.exile.push({ id: exiled.id, uid: exiled.uid, card: exiled.card, token: exiled.token });
          }
        } else if (chosen.card === "Balustrade Spy") {
          const millCount = Math.min(me.library, 6);
          me.library -= millCount;
          for (let m = 0; m < 3; m++) {
            me.graveyard.push(makeCardForDeck(tpls[active], "creature"));
          }
        } else if (chosen.card === "Lotleth Giant") {
          const dmg = Math.max(4, Math.min(8, me.graveyard.length + 3));
          foe.life -= dmg;
        } else if (chosen.card === "Generous Ent") {
          me.battlefield.push(toPermanent(makeObj("Food", true), false, false));
        }
      } else {
        // Non-permanent spell resolves to graveyard
        me.graveyard.push(chosen);
        if (chosen.card === "Lightning Bolt" || chosen.card === "Chain Lightning" || chosen.card === "Fiery Temper") {
          const foeCreatureIdx = foe.battlefield.findIndex((p) => isCreatureCard(p.card) && (p.toughness || 1) <= 3);
          if (foeCreatureIdx >= 0 && foe.life > 6 && rng() < 0.45) {
            const [killed] = foe.battlefield.splice(foeCreatureIdx, 1);
            foe.graveyard.push({ id: killed.id, uid: killed.uid, card: killed.card, token: killed.token });
          } else {
            foe.life -= 3;
          }
        } else if (chosen.card === "Galvanic Blast") {
          const artifactCount = me.battlefield.filter((p) => (CARD_DB[p.card]?.types || []).includes("Artifact")).length;
          foe.life -= artifactCount >= 2 ? 4 : 2;
        } else if (chosen.card === "Fireblast") {
          foe.life -= 4;
        } else if (chosen.card === "Lava Dart") {
          foe.life -= 1;
        } else if (chosen.card === "Cast Down") {
          const idx = foe.battlefield.findIndex((p) => isCreatureCard(p.card));
          if (idx >= 0) {
            const [killed] = foe.battlefield.splice(idx, 1);
            foe.graveyard.push({ id: killed.id, uid: killed.uid, card: killed.card, token: killed.token });
          }
        } else if (chosen.card === "Rally at the Hornburg") {
          me.battlefield.push(toPermanent(makeObj("Human Soldier", true), false, false));
          me.battlefield.push(toPermanent(makeObj("Human Soldier", true), false, false));
        } else if (chosen.card === "Fanatical Offering") {
          drawCards(active, 2);
          me.battlefield.push(toPermanent(makeObj("Map", true), false, false));
        } else if (chosen.card === "Pulse of Murasa") {
          me.life += 6;
        } else if (chosen.card === "Dread Return") {
          const big = makeObj("Lotleth Giant");
          me.battlefield.push(toPermanent(big, false, true));
          foe.life -= Math.min(8, Math.max(5, me.graveyard.length + 2));
        } else if (chosen.card === "Snap") {
          const idx = foe.battlefield.findIndex((p) => isCreatureCard(p.card));
          if (idx >= 0) {
            const [bounced] = foe.battlefield.splice(idx, 1);
            foe.hand.push({ id: bounced.id, uid: bounced.uid, card: bounced.card, token: bounced.token });
          }
        } else if (chosen.card === "Cleansing Wildfire") {
          drawCards(active, 1);
          if (me.library > 0) {
            me.library--;
            me.battlefield.push(toPermanent(makeObj(pick(rng, tpls[active].lands)), true, false));
          }
        } else {
          drawCards(active, 1);
        }

        // Guttersnipe ping trigger
        const snipes = me.battlefield.filter((p) => p.card === "Guttersnipe").length;
        if (snipes > 0) foe.life -= snipes * 2;
      }

      if (foe.life <= 0) {
        winner = active;
        pushFrame({
          turn: turnNumber,
          phase: "precombat_main",
          step: "main1",
          active,
          actor: active,
          forced: false,
          choice: { label: `Target ${opp === 0 ? "Player 1" : "Player 2"} with ${chosen.card}`, kind: "choose_target", card: chosen.card },
          alts: ["Pass"],
          sharpness: 0.96,
        });
        break;
      }

      pushFrame({
        turn: turnNumber,
        phase: "precombat_main",
        step: "main1",
        active,
        actor: active,
        forced: true,
        choice: { label: `Resolve ${chosen.card}`, kind: "resolve", card: chosen.card },
      });
    }

    if (winner !== null) break;

    // Optional Wellwisher / Basilisk Gate activation before combat
    const wellwisher = me.battlefield.find((p) => p.card === "Wellwisher" && !p.tapped && !p.summoning_sick);
    if (wellwisher && me.life < 22) {
      wellwisher.tapped = true;
      const elfCount = me.battlefield.filter((p) => (CARD_DB[p.card]?.types || []).includes("Elf")).length;
      const gain = Math.max(2, elfCount);
      me.life += gain;
      pushFrame({
        turn: turnNumber,
        phase: "precombat_main",
        step: "main1",
        active,
        actor: active,
        choice: { label: `Activate Wellwisher's ability`, kind: "activate_ability", card: "Wellwisher" },
        alts: ["Pass"],
        sharpness: 0.72,
      });
    }

    const basiliskGate = me.battlefield.find((p) => p.card === "Basilisk Gate" && !p.tapped);
    const readyCreaturesForGate = me.battlefield.filter((p) => isCreatureCard(p.card) && !p.tapped && !p.summoning_sick);
    if (basiliskGate && readyCreaturesForGate.length > 0 && turnNumber >= 3) {
      basiliskGate.tapped = true;
      const gateCount = Math.max(2, me.battlefield.filter((p) => p.card.includes("Gate")).length);
      const pumped = readyCreaturesForGate[0];
      pumped.power = (pumped.power || 1) + gateCount;
      pumped.toughness = (pumped.toughness || 1) + gateCount;
      pushFrame({
        turn: turnNumber,
        phase: "combat",
        step: "begin_combat",
        active,
        actor: active,
        choice: { label: `Activate Basilisk Gate's ability`, kind: "activate_ability", card: "Basilisk Gate", targets: [pumped.card] },
        alts: ["Pass"],
        sharpness: 0.74,
      });
    }

    // Combat phase
    const eligibleAttackers = me.battlefield.filter(
      (p) => isCreatureCard(p.card) && !p.tapped && !p.summoning_sick && (p.power || 0) > 0
    );

    if (eligibleAttackers.length > 0) {
      const chosenAttackers = eligibleAttackers.filter((_, idx) => idx === 0 || rng() < 0.78);
      for (const atk of chosenAttackers) {
        atk.tapped = true;
        atk.attacking = true;
      }

      const atkNames = chosenAttackers.map((a) => a.card);
      const atkLabel =
        chosenAttackers.length === 1
          ? `Attack with ${atkNames[0]}`
          : `Attack with ${chosenAttackers.length} creatures`;

      pushFrame({
        turn: turnNumber,
        phase: "combat",
        step: "declare_attackers",
        active,
        actor: active,
        choice: { label: atkLabel, kind: "declare_attackers", card: atkNames[0], targets: atkNames },
        alts: [
          "Do not attack",
          chosenAttackers.length > 1 ? `Attack with ${atkNames[0]}` : "Hold back",
        ],
        sharpness: 0.62,
      });

      // Declare Blockers
      const potentialBlockers = foe.battlefield.filter(
        (p) => isCreatureCard(p.card) && !p.tapped && (p.toughness || 1) > 0
      );
      const blockPairs = [];
      if (potentialBlockers.length > 0 && rng() < 0.65) {
        const maxBlocks = Math.min(potentialBlockers.length, chosenAttackers.length, 2);
        for (let b = 0; b < maxBlocks; b++) {
          const blk = potentialBlockers[b];
          const atk = chosenAttackers[b];
          blk.blocking = atk.id;
          blockPairs.push({ blk, atk });
        }
      }

      if (blockPairs.length > 0) {
        const blkDesc = blockPairs.map((bp) => `Block ${bp.atk.card} with ${bp.blk.card}`).join("; ");
        pushFrame({
          turn: turnNumber,
          phase: "combat",
          step: "declare_blockers",
          active,
          actor: opp,
          choice: { label: blkDesc, kind: "declare_blockers", card: blockPairs[0].blk.card },
          alts: [`Let ${chosenAttackers[0].card} through`],
          sharpness: 0.54,
        });
      } else if (potentialBlockers.length > 0) {
        pushFrame({
          turn: turnNumber,
          phase: "combat",
          step: "declare_blockers",
          active,
          actor: opp,
          choice: { label: `Let ${chosenAttackers[0].card} through`, kind: "declare_blockers" },
          alts: [`Block ${chosenAttackers[0].card} with ${potentialBlockers[0].card}`],
          sharpness: 0.60,
        });
      }

      // Combat Damage
      const blockedIds = new Set(blockPairs.map((bp) => bp.atk.id));
      let unblockedDmg = 0;
      let lifelinkGain = 0;

      for (const atk of chosenAttackers) {
        const pwr = atk.power || 1;
        if (!blockedIds.has(atk.id)) {
          unblockedDmg += pwr;
          if (atk.card === "Sacred Cat" || atk.card === "Outlaw Medic") lifelinkGain += pwr;
        }
      }

      // Mark damage on blocked creatures
      const deadMe = [];
      const deadFoe = [];
      for (const { blk, atk } of blockPairs) {
        const aPwr = atk.power || 1;
        const bPwr = blk.power || 1;
        blk.damage = aPwr;
        atk.damage = bPwr;
        if (blk.card === "Sacred Cat" || blk.card === "Outlaw Medic") foe.life += bPwr;
        if (atk.card === "Sacred Cat" || atk.card === "Outlaw Medic") lifelinkGain += aPwr;
        if (blk.damage >= (blk.toughness || 1)) deadFoe.push(blk.uid);
        if (atk.damage >= (atk.toughness || 1)) deadMe.push(atk.uid);
      }

      foe.life -= unblockedDmg;
      me.life += lifelinkGain;

      // Move dying creatures to graveyard
      if (deadMe.length) {
        me.battlefield = me.battlefield.filter((p) => {
          if (deadMe.includes(p.uid)) {
            if (!p.token) me.graveyard.push({ id: p.id, uid: p.uid, card: p.card });
            return false;
          }
          return true;
        });
      }
      if (deadFoe.length) {
        foe.battlefield = foe.battlefield.filter((p) => {
          if (deadFoe.includes(p.uid)) {
            if (!p.token) foe.graveyard.push({ id: p.id, uid: p.uid, card: p.card });
            return false;
          }
          return true;
        });
      }

      // Clear combat flags after damage resolves
      for (const p of me.battlefield) p.attacking = false;
      for (const p of foe.battlefield) p.blocking = undefined;

      if (unblockedDmg > 0 || deadMe.length > 0 || deadFoe.length > 0) {
        const combatMsg =
          foe.life <= 0
            ? `Assign ${unblockedDmg} combat damage for lethal`
            : unblockedDmg > 0
              ? `Assign ${unblockedDmg} combat damage to ${opp === 0 ? "Player 1" : "Player 2"}`
              : "Creatures trade in combat";

        if (foe.life <= 0) {
          winner = active;
        }

        pushFrame({
          turn: turnNumber,
          phase: "combat",
          step: "combat_damage",
          active,
          actor: active,
          forced: winner === null,
          choice: { label: combatMsg, kind: "choose_combat_damage" },
          alts: winner !== null ? ["Pass"] : [],
          sharpness: 0.95,
        });
      }
    }

    if (winner !== null) break;

    // Occasional End Step pass (skipped during playback, reachable by stepping)
    pushFrame({
      turn: turnNumber,
      phase: "ending",
      step: "end",
      active,
      actor: active,
      forced: true,
      choice: { label: "Pass", kind: "pass" },
    });
  }

    // If max half-turns reached without lethal, resolve a dramatic finish on the last turn
  if (winner === null) {
    const lead = players[0].life >= players[1].life ? 0 : 1;
    const loser = 1 - lead;
    const finisher = tpls[lead].burn[0] || tpls[lead].creatures[0] || "Lightning Bolt";
    const dmg = Math.max(players[loser].life, 3);
    players[loser].life = Math.min(0, players[loser].life - dmg);
    if (players[lead].life <= 0) players[lead].life = 1;
    winner = lead;
    reason = "life_zero";
    pushFrame({
      turn: turnNumber,
      phase: "postcombat_main",
      step: "main2",
      active: lead,
      actor: lead,
      choice: { label: `Cast ${finisher}`, kind: "cast_spell", card: finisher },
      alts: ["Pass"],
      sharpness: 0.94,
    });
  }

  registerUsed();
  const cards = {};
  for (const name of usedCards) {
    const def = CARD_DB[name] || { types: ["Card"], text: "" };
    cards[name] = {
      name,
      types: def.types,
      mana_cost: def.mana_cost,
      power: def.power,
      toughness: def.toughness,
      text: def.text,
      token: def.token || undefined,
    };
  }

  const elapsed = Math.max(1, Math.round(performance.now() - t0));

  const trace = {
    schema: "mtgk-live-trace/1",
    engine: {
      kernel_commit: "mock-preview",
      bot: "Basilisk 3",
      bot_state_sha256: "preview-not-loaded",
    },
    seed: String(seed),
    decks: [deckA.id, deckB.id],
    starting_seat: firstSeat,
    cards,
    frames,
    result: {
      winner,
      reason,
      turn: turnNumber,
      life: [players[0].life, players[1].life],
      decisions: frames.length,
      physical_decisions: frames.filter((f) => !f.forced).length,
      compute_ms: 0,
    },
  };

  return {
    trace,
    compute_ms: elapsed,
    wasm_memory_bytes: null,
    is_mock: true,
  };
}
