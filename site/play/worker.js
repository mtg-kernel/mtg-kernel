import { openStore } from "./store.js";
import { load } from "./runtime.js";
import { createController } from "./controller.js";

const storage = openStore();
let run = createController(load);
let queue = Promise.resolve();
self.onmessage = ({ data }) => {
  queue = queue.then(async () => {
    try {
      const store = await storage;
      const result = await run(store, data);
      self.postMessage({ ...result, durable: store.durable });
    } catch (error) {
      run = createController(load);
      // Engine internals and browser diagnostics stay in the worker.
      const problem = error instanceof Error && error.constructor === Error &&
        /^(The saved|This (choice|save|game)|The game|Could not |The save|Basilisk could|This decision)/.test(error.message)
        ? error.message : "The game stopped. Reopen it to retry the last saved decision.";
      self.postMessage({ problem });
    }
  });
};
