// Run from the staged Manabrew web sources. Use its own Vite plugins and
// asset layout without building the relay, Rust engine or source-map archive.
import { pathToFileURL } from "node:url";
import { resolve } from "node:path";
import { readFile, writeFile } from "node:fs/promises";

const { build, loadConfigFromFile } = await import(
  pathToFileURL(resolve("node_modules/vite/dist/node/index.js"))
);
// The native loader keeps Vite's transient config bundle out of the
// installed dependency tree. Supply the directory normally injected by Vite.
await writeFile(
  "vite.config.ts",
  "const __dirname = import.meta.dirname;\n" + (await readFile("vite.config.ts", "utf8")),
);
const { config } = await loadConfigFromFile(
  { command: "build", mode: "production" },
  resolve("vite.config.ts"),
  process.cwd(),
  "warn",
  undefined,
  "native",
);
await build({
  ...config,
  configFile: false,
  cacheDir: ".cube-cache",
  plugins: config.plugins.filter((plugin) => plugin?.name !== "private-source-maps"),
  build: { ...config.build, sourcemap: false },
  logLevel: "warn",
});
