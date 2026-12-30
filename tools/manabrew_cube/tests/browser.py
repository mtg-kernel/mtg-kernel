"""Check a built client with Chromium and the scripted human feed only."""

from __future__ import annotations

import argparse
import os
from pathlib import Path
import subprocess
import sys
import threading

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE.parents[1]))
from manabrew_cube.serve import launch


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--client", type=Path, required=True)
    parser.add_argument("--manabrew", type=Path, required=True)
    parser.add_argument("--browser", type=Path, help="Chromium executable, defaults to Playwright's")
    args = parser.parse_args()
    command = [sys.executable, "-I", "-B", "-u", HERE / "fixture.py"]
    with launch(args.client, command) as server:
        threading.Thread(target=server.serve_forever, daemon=True).start()
        try:
            subprocess.run(
                ["node", HERE / "browser.mjs", args.manabrew, *([args.browser] if args.browser else [])],
                env={**os.environ, "CUBE_URL": server.url}, check=True, timeout=240,
            )
            if server.pod.snapshot()["event"] != "complete":
                raise ValueError("Did not reach final standings")
        finally:
            server.shutdown()


if __name__ == "__main__":
    main()
