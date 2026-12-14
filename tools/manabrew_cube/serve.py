"""Serve a single private Manabrew pod on this computer, using only the stdlib."""

from __future__ import annotations

import argparse
import hmac
import json
import os
import secrets
import socket
import subprocess
import sys
import threading
import webbrowser
from contextlib import closing, contextmanager
from functools import lru_cache
from http import HTTPStatus
from http.client import HTTPException, HTTPSConnection
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from urllib.parse import unquote, urlsplit

if __package__:
    from .bridge import InvalidChoice, Pod
else:
    sys.path.insert(0, str(Path(__file__).resolve().parent))
    from bridge import InvalidChoice, Pod


# Manabrew's MANA_CODES, with the filename overrides from src/types/scryfall.ts.
# Requests select a fixed asset. No client-supplied URL, headers or query
# parameters go upstream, and Pixi can read the SVG on the pod's own origin.
SYMBOL_PATHS = {
    f"scryfall-symbols/{code}.svg": f"/card-symbols/{code}.svg"
    for code in (
        "T Q E P PW CHAOS A TK X Y Z HALF 100 1000000 INFINITY "
        "WU WB BR BG UB UR RG RW GW GU BGP BRP GUP GWP RGP RWP UBP URP WBP WUP "
        "CW CU CB CR CG 2W 2U 2B 2R 2G H WP UP BP RP GP CP HW HR W U B R G C S L D"
    ).split() + [str(i) for i in range(21)]
}
MAX_SYMBOL_BYTES = 64 * 1024


@lru_cache(maxsize=len(SYMBOL_PATHS))
def fetch_symbol(asset: str) -> bytes:
    # HTTPSConnection does not follow redirects. Only cache successful fetches.
    with closing(HTTPSConnection("svgs.scryfall.io", timeout=5)) as upstream:
        upstream.request("GET", asset, headers={"Accept": "image/svg+xml", "User-Agent": "Manabrew-Cube/1"})
        with closing(upstream.getresponse()) as response:
            if response.status != HTTPStatus.OK or response.headers.get_content_type() != "image/svg+xml":
                raise HTTPException("Unexpected symbol response")
            body = response.read(MAX_SYMBOL_BYTES + 1)
            if not 0 < len(body) <= MAX_SYMBOL_BYTES:
                raise HTTPException("Invalid symbol size")
            return body


class ClientServer(ThreadingHTTPServer):
    pod: Pod
    allow_reuse_address = False
    allow_reuse_port = False

    def server_bind(self) -> None:
        if os.name == "nt":
            self.socket.setsockopt(socket.SOL_SOCKET, socket.SO_EXCLUSIVEADDRUSE, 1)
        super().server_bind()

    def __init__(self, client: Path, port: int = 0) -> None:
        self.root = client.resolve(strict=True)
        self.token = secrets.token_urlsafe(32)
        super().__init__(("127.0.0.1", port), Handler)
        self.authority = f"127.0.0.1:{self.server_port}"
        self.origin = f"http://{self.authority}"

    @property
    def url(self) -> str:
        # The fragment is never sent in an HTTP request or a referrer.
        return f"{self.origin}/#{self.token}"

    def get_request(self):
        connection, address = super().get_request()
        connection.settimeout(10)
        return connection, address


class Handler(BaseHTTPRequestHandler):
    server: ClientServer

    def log_message(self, *args):
        pass

    def reply(self, status: int, body: bytes = b"", mime: str = "application/json") -> None:
        self.send_response(status)
        self.send_header("Content-Type", mime)
        self.send_header("Content-Length", str(len(body)))
        self.send_header("Cache-Control", "no-store" if mime == "application/json" else "no-cache")
        self.send_header("Referrer-Policy", "no-referrer")
        self.send_header("Cross-Origin-Resource-Policy", "same-origin")
        self.send_header("X-Content-Type-Options", "nosniff")
        self.send_header("X-Frame-Options", "DENY")
        if mime == "image/svg+xml":
            # Also constrain an SVG opened directly as a document.
            self.send_header("Content-Security-Policy", "sandbox; default-src 'none'; style-src 'unsafe-inline'")
        self.send_header("Content-Security-Policy", "frame-ancestors 'none'; base-uri 'none'; "
                         "object-src 'none'; script-src 'self' 'wasm-unsafe-eval'; "
                         "connect-src 'self' blob: data: https://api.scryfall.com https://*.scryfall.io "
                         "https://cdn.jsdelivr.net "
                         "https://raw.githubusercontent.com/joshbirnholz/cardconjurer/"
                         "33f2547137fe366b40e9e8dba4eb591af190fddf/ "
                         "https://raw.githubusercontent.com/MagicSetEditorPacks/Full-Magic-Pack/"
                         "16f1d13bb7f5924613fc1ddc25da582beccfefb6/; "
                         "img-src 'self' blob: data: https://*.scryfall.io; worker-src 'self' blob:")
        self.end_headers()
        self.wfile.write(body)

    def authorized(self) -> bool:
        token = self.headers.get("X-Pod-Token", "")
        return (self.headers.get("Host") == self.server.authority
                and self.headers.get("Origin", self.server.origin) == self.server.origin
                and token.isascii() and hmac.compare_digest(token, self.server.token))

    def state(self, status=HTTPStatus.OK, message=None) -> None:
        data = self.server.pod.snapshot()
        if message is not None:
            data["message"] = message
        self.reply(status, json.dumps(data, separators=(",", ":")).encode())

    def do_GET(self):
        if self.headers.get("Host") != self.server.authority:
            return self.reply(HTTPStatus.FORBIDDEN)
        if self.path == "/api/pod":
            if not self.authorized():
                return self.reply(HTTPStatus.FORBIDDEN)
            return self.state()
        # Serve build assets only. Never expose a directory listing or follow a
        # path outside the build, including through symlinks or Windows drives.
        try:
            path = unquote(urlsplit(self.path).path).lstrip("/") or "index.html"
        except ValueError:
            return self.reply(HTTPStatus.NOT_FOUND)
        if any(char in path for char in ("\\", "\0", ":")) or ".." in path.split("/"):
            return self.reply(HTTPStatus.NOT_FOUND)
        if path.startswith("scryfall-symbols/"):
            if (self.headers.get("Sec-Fetch-Site", "same-origin") != "same-origin"
                    or self.headers.get("Origin", self.server.origin) != self.server.origin):
                return self.reply(HTTPStatus.FORBIDDEN)
            asset = SYMBOL_PATHS.get(path)
            if asset is None:
                return self.reply(HTTPStatus.NOT_FOUND)
            try:
                body = fetch_symbol(asset)
            except (HTTPException, OSError):
                return self.reply(HTTPStatus.BAD_GATEWAY)
            return self.reply(HTTPStatus.OK, body, "image/svg+xml")
        if path == "config.js":
            return self.reply(HTTPStatus.OK, b"", "text/javascript")
        mime = {
            ".html": "text/html", ".js": "text/javascript", ".css": "text/css",
            ".webmanifest": "application/manifest+json", ".wasm": "application/wasm",
            ".woff2": "font/woff2", ".ogg": "audio/ogg", ".mp3": "audio/mpeg",
            ".wav": "audio/wav", ".webp": "image/webp", ".png": "image/png",
            ".jpg": "image/jpeg", ".svg": "image/svg+xml", ".ico": "image/x-icon",
        }.get(Path(path).suffix.lower())
        if path == "token_archive.json":
            mime = "application/json"
        try:
            file = (self.server.root / path).resolve(strict=True)
            if not mime or not file.is_relative_to(self.server.root) or not file.is_file():
                return self.reply(HTTPStatus.NOT_FOUND)
            body = file.read_bytes()
        except (OSError, ValueError, RuntimeError):
            return self.reply(HTTPStatus.NOT_FOUND)
        self.reply(HTTPStatus.OK, body, mime)

    def do_POST(self):
        if self.path != "/api/pod" or not self.authorized():
            return self.reply(HTTPStatus.FORBIDDEN)
        if self.headers.get_content_type() != "application/json" or "Transfer-Encoding" in self.headers:
            return self.reply(HTTPStatus.BAD_REQUEST)
        try:
            length = int(self.headers.get("Content-Length", "0"))
            if not 0 < length <= 16 * 1024:
                return self.reply(HTTPStatus.BAD_REQUEST)
            payload = json.loads(self.rfile.read(length))
            if not isinstance(payload, dict):
                return self.reply(HTTPStatus.BAD_REQUEST)
            self.server.pod.submit(payload.get("revision"), payload.get("choice"))
        except InvalidChoice as error:
            return self.state(HTTPStatus.CONFLICT, str(error))
        except (ValueError, RecursionError):
            return self.reply(HTTPStatus.BAD_REQUEST)
        except OSError:
            self.server.pod.stop()
        self.state()


def read_pod(process: subprocess.Popen, pod: Pod) -> None:
    try:
        pod.read(process.stdout)
        if process.wait(timeout=10):
            raise ValueError("Unsuccessful engine exit")
        pod.finish()
    except Exception as error:
        # This thread is the sole reader. Any decoding or protocol failure must
        # wake the UI and end the child, including malformed nested records.
        pod.stop()
        if process.poll() is None:
            process.kill()
        print(f"Human pod stopped ({type(error).__name__}). Check the operator log.", file=sys.stderr)


@contextmanager
def launch(client: Path, command: list, port: int = 0):
    """Reserve the URL before the engine creates its single-use journal."""
    if not (client / "index.html").is_file() or not (client / ".cube-client").is_file():
        raise ValueError("Provide the output directory of the Manabrew Cube build.")
    flags = subprocess.BELOW_NORMAL_PRIORITY_CLASS if os.name == "nt" else 0
    with ClientServer(client, port) as server, subprocess.Popen(
        command, stdin=subprocess.PIPE, stdout=subprocess.PIPE, creationflags=flags,
    ) as process:
        server.pod = Pod(process.stdin)
        reader = threading.Thread(target=read_pod, args=(process, server.pod), daemon=True)
        reader.start()
        try:
            yield server
        finally:
            if process.poll() is None:
                process.kill()
            process.wait(timeout=10)
            reader.join(timeout=10)


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--client", required=True, type=Path, help="Private Manabrew client build")
    parser.add_argument("--engine", required=True, type=Path, help="cube_human_pod_v1 executable")
    parser.add_argument("--config", required=True, type=Path, help="Fresh, pinned pod config")
    parser.add_argument("--port", type=int, default=0)
    parser.add_argument("--no-browser", action="store_true")
    args = parser.parse_args()
    if not 0 <= args.port <= 65535:
        parser.error("Invalid port")
    config = args.config.resolve(strict=True)
    if config.is_relative_to(args.client.resolve(strict=True)):
        parser.error("Keep operator inputs outside the web client.")
    with launch(args.client, [args.engine.resolve(strict=True), "--config", config], args.port) as server:
        try:
            if args.no_browser or not webbrowser.open(server.url):
                print(f"Private session: {server.url}", flush=True)
            print("Leave this window open while playing. Press Ctrl+C to finish.", flush=True)
            server.serve_forever()
        except KeyboardInterrupt:
            pass


if __name__ == "__main__":
    main()
