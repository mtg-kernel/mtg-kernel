import { loadEngine, playGame } from "./engine.js";

let enginePromise;
let playQueue = Promise.resolve();

function postError(error) {
  self.postMessage({ type: "error", message: error?.message || error?.cause?.message || String(error) });
}

self.addEventListener("message", ({ data }) => {
  if (data?.type === "load") {
    if (enginePromise) {
      postError(new Error("Basilisk is already loading or ready"));
      return;
    }
    const loading = loadEngine(data.wasmUrl, data.botUrl).then(engine => {
      self.postMessage({ type: "ready", info: engine.request({ op: "info" }) });
      return engine;
    });
    enginePromise = loading;
    loading.catch(error => {
      if (enginePromise === loading) enginePromise = undefined;
      postError(error);
    });
    return;
  }
  if (data?.type !== "play") {
    postError(new Error("Expected load or play"));
    return;
  }
  const loaded = enginePromise;
  playQueue = playQueue.then(async () => {
    if (!loaded || enginePromise !== loaded) throw new Error("Load Basilisk first");
    self.postMessage({ type: "trace", ...playGame(await loaded, data) });
  }).catch(error => {
    if (error instanceof WebAssembly.RuntimeError && enginePromise === loaded) {
      enginePromise = undefined;
    }
    postError(error);
  });
});
