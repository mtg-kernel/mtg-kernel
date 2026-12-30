# Live game trace

`result.compute_ms` is always `0` in schema 1. The worker measures the wall-clock compute time separately and includes it on the message carrying the trace. This keeps trace bytes independent of machine speed and load.

`result.physical_decisions` is an additional count. `result.decisions` counts policy selections, including forced selections and substeps. It equals the number of frames.

## Worker protocol

Create one module worker and load it once. Requests sent after `ready` play in order. A worker can be reused for any number of games. If the engine traps, send a new `load` to create a fresh instance.

```ts
type Setup = { seed: string; decks: [string, string]; startingSeat: 0 | 1 };
type In =
  | { type: "load"; wasmUrl: string; botUrl: string }
  | ({ type: "play" } & Setup);
type Out =
  | { type: "ready"; info: Info }
  | { type: "trace"; trace: Trace; compute_ms: number; wasm_memory_bytes: number }
  | { type: "error"; message: string };
type Info = {
  engine: Identity;
  decks: { id: string; name: string; mainboard: { card: string; count: number }[] }[];
};
```

Use a decimal string for the seed, including values above JavaScript's safe integer range. It must fit in a uint64. Deck IDs are case-sensitive. Select from `Wildfire`, `Rally`, `Affinity`, `Elves`, `Spy`, `Burn`, `CawGates` and `Faeries`. Identical decks and either starting seat are valid.

Both URLs should be absolute or resolved against the worker module. The supplied assets are `engine.wasm.gz` and `basilisk-3.bin`. The JS module accepts an uncompressed file or gzip. It verifies the module size and SHA-256 after decompression and before compilation. Serve the worker and module as JavaScript. For cross-origin assets, allow reads via CORS. The bit-verification step uses Web Crypto in a secure context such as HTTPS or localhost.

## Trace

```ts
type Seat = 0 | 1;
type Identity = {
  kernel_commit: string;
  bot: "Basilisk 3";
  bot_state_sha256: string;
  module_sha256?: string;
};
type Trace = {
  schema: "mtgk-live-trace/1";
  engine: Identity;
  seed: string;
  decks: [string, string];
  starting_seat: Seat;
  cards: Record<string, Card>;
  frames: Frame[];
  result: {
    winner: Seat | null;
    reason: string;
    turn: number;
    life: [number, number];
    decisions: number;
    physical_decisions: number;
    compute_ms: 0;
  };
};
type Card = {
  name: string;
  types: string[];
  mana_cost?: string;
  power?: number;
  toughness?: number;
  text?: string;
  token?: boolean;
};
type Frame = {
  turn: number;
  phase: string;
  step?: string;
  active_seat: Seat;
  actor: Seat;
  forced: boolean;
  choice: { index: number; label: string; kind?: string; card?: string; targets?: string[] };
  candidates?: { index: number; label: string; p: number; targets?: string[] }[];
  state: State;
};
type State = {
  players: [Player, Player];
  stack: { id: number; label: string; controller: Seat; card?: string }[];
};
type Player = {
  life: number;
  library: number;
  poison?: number;
  hand: Obj[];
  battlefield: Permanent[];
  graveyard: Obj[];
  exile: Obj[];
};
type Obj = { id: number; uid?: number; card: string; token?: boolean };
type Permanent = Obj & {
  tapped: boolean;
  attacking?: boolean;
  blocking?: number;
  power?: number;
  toughness?: number;
  damage?: number;
  counters?: Record<string, number>;
  summoning_sick?: boolean;
};
```

- Frame turn, phase, step, actor and active seat describe the position at the decision. Frame state is the position after applying the choice and advancing to the next decision or terminal. The kernel can advance several automatic steps within a single frame. Its turn counter counts rounds.
- The phase values are `beginning`, `precombat_main`, `combat`, `postcombat_main` and `ending`. Step values are `untap`, `upkeep`, `draw`, `main1`, `begin_combat`, `declare_attackers`, `declare_blockers`, `combat_damage`, `end_combat`, `main2`, `end` and `cleanup`.
- The watch view shows both hands. Libraries are counts. A physical card's `uid` and arena `id` agree and persist through zone changes. `blocking` is an attacker's arena ID. Stack rows run bottom to top and have their own incarnation IDs.
- Card keys are English names from the pinned card database. Token names use their printed name. A card and token can share a catalog key, such as Sacred Cat. Use the object's `token` field to distinguish them. Face-down objects have a placeholder key. Gather printed rules text from your card-data source as needed. Power and toughness in the catalog are printed values when available, and the battlefield reports effective values.
- Choices use the kernel's current menu index. The release keeps the Decision Studio labeler crate-private, so the adapter formats the public menu semantics. A cast and its targets can occur in separate decisions. In labels, Player N refers to seat N minus one. In `targets`, player references are `seat:0` or `seat:1`. Other target strings are display names, which can repeat. The five candidates with the highest integer sampling mass use the same denominator of 2^64 as the deployed sampler. Lower engine index breaks a mass tie. The list is truncated and can sum to less than one. The chosen index can be outside the list.
- A choice with `kind: "reveal_order"` orders cards from a public reveal before a single graveyard move. Consecutive frames for the same source can be grouped into one beat. The Spy fixture has 39 explicit selections for 40 revealed cards. The engine fills in the sole remaining card and commits the entire batch when the final selection resolves.
- A forced frame has one legal action and no candidates array. A draw or an engine termination without a winner has `winner: null`. Use `reason` to distinguish the kernel's terminal outcomes.
- The engine identity names the original trained checkpoint state. Packaging writes module and bot hashes and sizes to `web/engine/dist/receipt.json`. The module entry includes separate SHA-256 hashes for the raw WASM and shipped gzip file. Schema 1 omits the module hash from the trace.

## Reactor ABI

The `wasm32-wasip1` reactor exports `memory`, `engine_alloc(len)`, `engine_free(ptr, len)` and `engine_call(ptr, len)`. Invoke the optional `_initialize` once if present. JSON uses UTF-8 and a response envelope of `{"ok":value}` or `{"error":"message"}`. The response packed into the return i64 holds the byte length in the high 32 bits and pointer in the low 32 bits. Free input and output with their original lengths. Call the instance sequentially. Discard the instance on a WASM trap and release its memory by dropping all references.

`engine.js` handles model setup, then sends `{"op":"info"}`, `{"op":"new_game","seed":"130","decks":["Spy","Faeries"],"starting_seat":0}` and `{"op":"play_out"}`. `new_game` replaces the pending game after successful validation. `play_out` consumes that game. A future interactive implementation can add `legal_actions` and `apply` operations with the same ABI. It will need its own seat-visible projection for human play.

