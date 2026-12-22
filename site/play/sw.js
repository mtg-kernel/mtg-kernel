// The assembler stamps a version over every Play file and its shared loader.
// A replacement waits for existing games to close before removing old files.
const version = "PLAY_CACHE_VERSION";
const prefix = "mtgk-play-" + self.registration.scope + "-";
const key = prefix + version;
// Not a real file. This entry in the version's own cache lists the older caches.
const older = new URL("./older-caches", self.registration.scope).href;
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
    // Versions install one at a time, so every other Play cache is older. A copy
    // of Play in a folder below this one can share the prefix, but its folder
    // name puts a slash in the rest of the name.
    const names = (await caches.keys()).filter(name => name.startsWith(prefix) &&
      name !== key && !name.slice(prefix.length).includes("/"));
    // The list goes first. If there is no room for it, nothing is downloaded.
    await cache.put(older, new Response(JSON.stringify(names)));
    await cache.addAll(files.map(url => new Request(url, { cache: "reload" })));
    // An older version that took over meanwhile may have removed this cache. Then
    // fail, so that the browser installs this version again later.
    if (!await caches.has(key)) throw new Error("The new files were removed.");
  })());
});

// Only the version in charge calls this. It removes what was there before it, so
// a newer version's files are not on its list. The site can go back to a version
// that is. So the list goes once those files are gone, and it isn't used while
// another version installs or waits.
async function removeOldFiles() {
  const cache = await caches.open(key);
  const names = await (await cache.match(older))?.json();
  if (!names || self.registration.installing || self.registration.waiting) return;
  await Promise.all(names.map(name => caches.delete(name)));
  await cache.delete(older);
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
