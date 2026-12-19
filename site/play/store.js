// One device-local game and a bounded history. A single IndexedDB transaction
// replaces the active record or finishes it, even in two competing tabs.
const fresh = () => ({ live: null, history: [] });
const conflict = "This game changed in another tab. Reopen it to continue.";
const version = game => game ? game.id + "/" + game.answers.length : null;

export function commit(previous, expected, next, result) {
  if (version(previous.live) !== expected) throw new Error(conflict);
  const history = result ? [result, ...previous.history].slice(0, 100) : previous.history;
  return { live: next, history };
}

export async function openStore() {
  let db;
  try {
    db = await new Promise((resolve, reject) => {
      const request = indexedDB.open("mtgk-basilisk-play", 1);
      request.onupgradeneeded = () => request.result.createObjectStore("games");
      request.onsuccess = () => resolve(request.result);
      request.onerror = () => reject(request.error);
      request.onblocked = () => reject(new Error("Storage blocked."));
    });
  } catch {
    // Private browsing can forbid IndexedDB. Never claim a volatile save is durable.
    let memory = fresh();
    return {
      durable: false,
      read: async () => memory,
      write: async (old, next, result) => (memory = commit(memory, version(old), next, result)),
      clear: async () => (memory = { ...memory, history: [] }),
    };
  }

  function transact(change) {
    return new Promise((resolve, reject) => {
      const tx = db.transaction("games", change ? "readwrite" : "readonly");
      const store = tx.objectStore("games");
      let next, error;
      const read = store.get("local");
      read.onsuccess = () => {
        try {
          const prev = read.result || fresh();
          next = change ? change(prev) : prev;
          if (change) store.put(next, "local");
        } catch (cause) {
          error = cause;
          tx.abort();
        }
      };
      tx.oncomplete = () => resolve(next);
      tx.onabort = () => reject(error || new Error("Could not save on this device. Check browser storage."));
    });
  }

  db.onversionchange = () => db.close();
  return {
    durable: true,
    read: () => transact(),
    write: (old, next, result) => transact(previous => commit(previous, version(old), next, result)),
    clear: () => transact(previous => ({ ...previous, history: [] })),
  };
}
