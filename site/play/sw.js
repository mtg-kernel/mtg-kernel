// The assembler stamps a version over every Play file and its shared loader.
// A replacement waits for existing games to close before removing old files.
const version = "PLAY_CACHE_VERSION";
const prefix = "mtgk-play-" + self.registration.scope + "-";
const key = prefix + version;
const files = [
  "./", "./index.html", "./manifest.webmanifest", "./eye.svg", "./icon-192.png", "./icon-512.png",
  "./play.css", "./basilisk.webp", "./app.js", "./board.js", "./ui.js",
  "./controller.js", "./match.js", "./priority.js", "./spellbench-license.txt",
  "./worker.js", "./store.js", "./runtime.js", "../engine/engine.js",
  "./cards.json", "./assets.json", "./play.wasm.gz", "./basilisk-4.bin",
].map(path => new URL(path, self.registration.scope).href);

// A failed update can leave its cache behind. The lock keeps the version in
// charge from deleting that cache while a second try is filling it.
self.addEventListener("install", event => {
  event.waitUntil(navigator.locks.request(prefix, async () => {
    const cache = await caches.open(key);
    await cache.addAll(files.map(url => new Request(url, { cache: "reload" })));
  }));
});

// Only the version in charge calls this. A newer version that is installing or
// waiting has files here too, so leave everything until it takes over. A copy
// of Play in a folder below this one can share the prefix, but its folder name
// puts a slash in the rest of the name.
async function removeOldFiles() {
  await navigator.locks.request(prefix, { ifAvailable: true }, async lock => {
    if (!lock || self.registration.installing || self.registration.waiting) return;
    const old = (await caches.keys()).filter(name =>
      name.startsWith(prefix) && name !== key && !name.slice(prefix.length).includes("/"));
    await Promise.all(old.map(name => caches.delete(name)));
  });
}

self.addEventListener("activate", event => {
  event.waitUntil((async () => {
    await removeOldFiles();
    await self.clients.claim();
  })());
});

self.addEventListener("fetch", event => {
  const request = event.request;
  // WebKit can put a waiting version in charge after a full browser restart
  // without an activate event, so check again whenever Play opens.
  if (request.mode === "navigate") event.waitUntil(removeOldFiles());
  if (request.method !== "GET" || !files.includes(request.url)) return;
  event.respondWith((async () => (await (await caches.open(key)).match(request)) || fetch(request))());
});
