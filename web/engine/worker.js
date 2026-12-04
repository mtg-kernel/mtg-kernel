import { loadEngine, playGame } from "./engine.js";

let enginePromise;
let playQueue = Promise.resolve();

self.addEventListener("message", ({ data }) => {
  if (data?.type === "load") {
    if (enginePromise) {
      self.postMessage({ type: "error", message: "Basilisk is already loading or ready" });
      return;
    }
    enginePromise = loadEngine(data.wasmUrl, data.botUrl);
    enginePromise.then(
      engine => self.postMessage({ type: "ready", info: engine.request({ op: "info" }) }),
      error => {
        enginePromise = undefined;
        self.postMessage({ type: "error", message: String(error.message ?? error) });
      },
    );
    return;
  }
  if (data?.type !== "play") {
    self.postMessage({ type: "error", message: "Expected load or play" });
    return;
  }
  const loaded = enginePromise;
  playQueue = playQueue.then(async () => {
    if (!loaded) throw new Error("Load Basilisk first");
    self.postMessage({ type: "trace", ...playGame(await loaded, data) });
  }).catch(error => {
    self.postMessage({ type: "error", message: String(error.message ?? error) });
  });
});
