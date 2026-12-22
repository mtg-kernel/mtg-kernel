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

self.addEventListener("install", event => {
  event.waitUntil((async () => {
    const cache = await caches.open(key);
    await cache.addAll(files.map(url => new Request(url, { cache: "reload" })));
  })());
});

// Only the version in charge calls this. A newer version that is installing or
// waiting has files here too, so leave everything until it takes over.
async function removeOldFiles() {
  const keys = await caches.keys();
  if (self.registration.installing || self.registration.waiting) return;
  await Promise.all(keys.filter(name => name.startsWith(prefix) && name !== key).map(name => caches.delete(name)));
}

self.addEventListener("activate", event => {
  event.waitUntil((async () => {
    await removeOldFiles();
    await self.clients.claim();
  })());
});

self.addEventListener("fetch", event => {
  const request = event.request;
  if (request.method !== "GET" || !files.includes(request.url)) return;
  // WebKit can put a waiting version in charge after a full browser restart
  // without an activate event, so check again whenever Play opens.
  if (request.mode === "navigate") event.waitUntil(removeOldFiles());
  event.respondWith((async () => (await (await caches.open(key)).match(request)) || fetch(request))());
});
