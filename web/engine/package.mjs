import { createHash } from "node:crypto";
import { copyFile, mkdir, readFile, stat, writeFile } from "node:fs/promises";
import { constants as os, setPriority } from "node:os";
import { spawnSync } from "node:child_process";
import { brotliCompress, constants, gzip } from "node:zlib";
import { promisify } from "node:util";

if (process.env.DEMOTAPE_ROOT) setPriority(os.priority.PRIORITY_BELOW_NORMAL);

const gzip9 = bytes => promisify(gzip)(bytes, { level: 9 });
const brotli9 = bytes => promisify(brotliCompress)(bytes, {
  params: { [constants.BROTLI_PARAM_QUALITY]: 9 },
});
const hash = bytes => createHash("sha256").update(bytes).digest("hex");
const dist = new URL("./dist/", import.meta.url);
const localPath = /(?<![a-z0-9])[a-z]:[/\\]{1,2}(?:users|demotape-|cube-|mtg-|phase[0-9]-|program files)[^\x00-\x20\x7f]*|\/(?:Users|home)\//i;

async function measure(bytes) {
  const [gzip, br] = await Promise.all([gzip9(bytes), brotli9(bytes)]);
  return {
    gzip,
    sizes: { raw: bytes.length, gzip9: gzip.length, brotli9: br.length, sha256: hash(bytes) },
  };
}

async function wasmVariant(bytes) {
  if (localPath.test(bytes.toString("latin1"))) {
    throw new Error("The WASM contains an absolute workstation path. Build with the path remaps in build.sh.");
  }
  const module = await WebAssembly.compile(bytes);
  const exports = new Set(WebAssembly.Module.exports(module).map(({ name }) => name));
  for (const name of ["memory", "engine_alloc", "engine_free", "engine_call"]) {
    if (!exports.has(name)) throw new Error("Reactor export is missing: " + name);
  }
  if (exports.has("_start")) throw new Error("Expected a reactor ABI");
  return measure(bytes);
}

const [input] = process.argv.slice(2);
if (!input) throw new Error("usage: node package.mjs <module.wasm>");
await mkdir(dist, { recursive: true });
const bot = await readFile(new URL("basilisk-3.bin", dist));
const receipt = JSON.parse(await readFile(new URL("basilisk-3.manifest.json", dist), "utf8"));
if (receipt.bot_sha256 !== hash(bot)) throw new Error("Bot export SHA differs from its manifest");

const raw = await wasmVariant(await readFile(input));
let selected = raw;
let binaryen;
if (process.env.WASM_OPT) {
  const optimizedPath = input + ".opt.wasm";
  const tool = process.env.WASM_OPT;
  const args = [input, "-Oz", "--enable-bulk-memory", "--enable-mutable-globals",
    "--enable-nontrapping-float-to-int", "-o", optimizedPath];
  const useNode = process.env.WASM_OPT_NODE === "1";
  const optimized = spawnSync(useNode ? process.execPath : tool,
    useNode ? [tool, ...args] : args, { stdio: "inherit" });
  if (optimized.error) throw optimized.error;
  if (optimized.status !== 0) throw new Error("wasm-opt failed");
  binaryen = await wasmVariant(await readFile(optimizedPath));
  if (binaryen.gzip.length < raw.gzip.length) selected = binaryen;
}

await writeFile(new URL("engine.wasm.gz", dist), selected.gzip);
for (const file of ["engine.js", "worker.js"]) {
  await copyFile(new URL(file, import.meta.url), new URL(file, dist));
}
const shipped = ["engine.wasm.gz", "basilisk-3.bin", "basilisk-3.manifest.json", "engine.js", "worker.js"];
const assetBytes = await Promise.all(shipped.map(file => stat(new URL(file, dist)).then(({ size }) => size)));
const dist_bytes = assetBytes.reduce((sum, bytes) => sum + bytes, 0);
const report = JSON.stringify({
  dist_bytes,
  wasm: { ...selected.sizes, gzip_sha256: hash(selected.gzip) },
  selected: selected === raw ? "rust" : "binaryen",
  rust: raw.sizes,
  binaryen: binaryen?.sizes,
  bot: (await measure(bot)).sizes,
}, null, 2) + "\n";
await writeFile(new URL("receipt.json", dist), report);
process.stdout.write(report);
