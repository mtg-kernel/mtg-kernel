// Serves an assembled site at the path GitHub Pages uses. `prepare` can delay
// or change a file before it is sent.
import { readFile } from "node:fs/promises";
import { createServer } from "node:http";
import { extname, resolve, sep } from "node:path";
import { once } from "node:events";

const types = {
  ".js": "text/javascript", ".html": "text/html", ".css": "text/css",
  ".webmanifest": "application/manifest+json", ".json": "application/json",
  ".txt": "text/plain", ".svg": "image/svg+xml", ".png": "image/png", ".webp": "image/webp",
};

export async function serve(directory, prepare = (path, body) => body) {
  const root = resolve(directory);
  const server = createServer(async (request, response) => {
    try {
      const path = new URL(request.url, "http://localhost").pathname;
      if (!path.startsWith("/mtg-kernel/")) throw new Error();
      const file = resolve(root, path.slice("/mtg-kernel/".length), path.endsWith("/") ? "index.html" : "");
      if (!file.startsWith(root + sep)) throw new Error();
      const body = await prepare(path, await readFile(file));
      response.writeHead(200, { "Content-Type": types[extname(file)] || "application/octet-stream" });
      response.end(body);
    } catch {
      response.writeHead(404).end();
    }
  });
  server.listen(0, "127.0.0.1");
  await once(server, "listening");
  return server;
}
