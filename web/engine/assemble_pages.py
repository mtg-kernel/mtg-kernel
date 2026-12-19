"""Build the same GitHub Pages tree for PR verification and deployment."""

import argparse
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile

ENGINE = Path(__file__).resolve().parent
ROOT = ENGINE.parents[1]
VIEWER = ROOT / "viewer"
PLAY = ROOT / "web/play"
REPO = "mtg-kernel/mtg-kernel"
ENTRY_POINTS = (
    "index.html",
    "studio/index.html",
    "blog/index.html",
    "engine/engine.wasm.gz",
    "engine/worker.js",
    "engine/engine.js",
    "play/index.html",
    "play/app.js",
    "play/worker.js",
    "play/manifest.webmanifest",
    "play/sw.js",
    "play/play.wasm.gz",
    "play/basilisk-4.bin",
    "play/assets.json",
    "play/cards.json",
)


def install_viewer(viewer_build, out):
    for name in ("studio", "blog"):
        path = out / name
        if path.exists() or path.is_symlink():
            raise SystemExit(f"Pages layout collision: {name}/ already exists")
    shutil.copytree(viewer_build, out / "studio", ignore=shutil.ignore_patterns("blog"))
    shutil.copytree(viewer_build / "blog", out / "blog")
    missing = [name for name in ENTRY_POINTS if not (out / name).is_file()]
    if missing:
        raise SystemExit("Missing Pages entry points: " + ", ".join(missing))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--out", type=Path, required=True)
    parser.add_argument("--play-dist", type=Path, help="Use already built Play assets.")
    parser.add_argument("--assemble-only", action="store_true",
                        help="Leave the engine smoke tests to the CI step that verifies the staged artifact.")
    args = parser.parse_args()
    if args.out.exists() or args.out.is_symlink():
        parser.error("--out must name a fresh directory")
    out = args.out.resolve()

    release_file = VIEWER / "demo-release.json"
    demo = json.loads(release_file.read_bytes())
    with tempfile.TemporaryDirectory(prefix="viewer-demo-") as temp:
        archive = Path(temp) / demo["asset"]
        subprocess.run([
            "gh", "release", "download", demo["tag"], "--repo", REPO,
            "--pattern", demo["asset"], "--dir", temp,
        ], check=True, cwd=ROOT)
        subprocess.run([
            sys.executable, ROOT / "python/tools/viewer_demo_pack_v1.py", "unpack",
            archive, VIEWER / "public/demo", "--release", release_file,
        ], check=True, cwd=ROOT)

    npm = "npm.cmd" if os.name == "nt" else "npm"
    subprocess.run([npm, "run", "build", "--", "--base=/mtg-kernel/studio/"], check=True, cwd=VIEWER)
    subprocess.run([sys.executable, ENGINE / "materialize_release.py"], check=True, cwd=ROOT)
    assemble = [sys.executable, ROOT / "site/scripts/assemble.py", "--out", out, "--play-dist"]
    if args.play_dist is None:
        with tempfile.TemporaryDirectory(prefix="play-pages-") as temp:
            play_dist = Path(temp) / "dist"
            subprocess.run([sys.executable, PLAY / "build.py", "--out", play_dist], check=True, cwd=ROOT)
            subprocess.run([*assemble, play_dist], check=True, cwd=ROOT)
    else:
        subprocess.run([*assemble, args.play_dist.resolve()], check=True, cwd=ROOT)
    install_viewer(VIEWER / "dist", out)
    if not args.assemble_only:
        subprocess.run(["node", ENGINE / "smoke.mjs", out / "engine"], check=True, cwd=ROOT)
        subprocess.run(["node", PLAY / "smoke.mjs", out / "play"], check=True, cwd=ROOT)


if __name__ == "__main__":
    main()
