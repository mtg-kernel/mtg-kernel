"""Build an isolated Manabrew web client without editing the installed checkout."""

from __future__ import annotations

import argparse
import os
from pathlib import Path
import shutil
import subprocess
import tempfile
import zipfile

# Same client protocol as Spellbench's local Manabrew host. Extract only
# upstream web sources. No checkout, launcher or existing dist is modified.
MANABREW = "8c1d79da381e785faa8df063ce5e047f7ad6d4a2"
HERE = Path(__file__).resolve().parent
GENERATED = ("src/protocol", "src/api/hubTypes.ts", "src/wasm")


def build(source: Path, output: Path, *, check: bool) -> None:
    source = source.resolve(strict=True)
    output = output.resolve()
    if output.exists() or output.is_relative_to(source):
        raise ValueError("Choose a new output directory outside the Manabrew checkout.")
    modules = source / "node_modules"
    for relative in (*GENERATED, "node_modules/vite/bin/vite.js"):
        if not (source / relative).exists():
            raise ValueError(f"Use a prepared Manabrew source tree. Missing {relative}.")
    subprocess.run(["git", "-C", source, "merge-base", "--is-ancestor", MANABREW, "HEAD"], check=True)
    output.parent.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(prefix="cube-web-", dir=output.parent) as work:
        stage = Path(work)
        archive = stage / "client.zip"
        subprocess.run([
            "git", "-C", source, "archive", "--format=zip", "-o", archive, MANABREW, "--",
            "src", "public", "packages/forge-wasm", "index.html", "package.json", "tsconfig.app.json",
            "vite.config.ts", "lingui.config.ts", "ops/manifest.json",
        ], check=True)
        with zipfile.ZipFile(archive) as files:
            files.extractall(stage)
        archive.unlink()
        for relative in GENERATED:
            item = source / relative
            if item.is_dir():
                shutil.copytree(item, stage / relative)
            else:
                shutil.copyfile(item, stage / relative)
        shutil.copytree(HERE / "web", stage / "src" / "cube")
        # Use the upstream bootstrap, theme and language loader. Only replace
        # the application entry in this disposable source tree.
        (stage / "src/App.tsx").write_text(
            'export { default } from "./cube/PodApp";' + "\n", encoding="utf-8"
        )
        link = stage / "node_modules"
        if os.name == "nt":
            # A directory junction does not require Developer Mode on Windows.
            subprocess.run([
                "powershell.exe", "-NoProfile", "-NonInteractive", "-Command",
                "New-Item -ItemType Junction -Path $env:CUBE_MODULE_LINK "
                "-Target $env:CUBE_MODULE_SOURCE -ErrorAction Stop | Out-Null",
            ], env={**os.environ, "CUBE_MODULE_LINK": str(link), "CUBE_MODULE_SOURCE": str(modules)},
                check=True)
        else:
            link.symlink_to(modules, target_is_directory=True)
        try:
            env = {**os.environ, "APP_BUILD_COMMIT": MANABREW, "APP_BUILD_TARGET": "cube-local"}
            if check:
                subprocess.run([
                    "node", modules / "typescript/bin/tsc", "-p", "tsconfig.app.json",
                    "--noEmit", "--pretty", "false",
                ], cwd=stage, env=env, check=True)
            subprocess.run(["node", HERE / "bundle.mjs"], cwd=stage, env=env, check=True)
            (stage / "dist/.cube-client").write_text(MANABREW + "\n", encoding="utf-8")
            (stage / "dist").rename(output)
        finally:
            if os.name == "nt":
                link.rmdir()
            else:
                link.unlink()


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--manabrew", type=Path, required=True)
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument("--check", action="store_true", help="Also type-check the client")
    args = parser.parse_args()
    build(args.manabrew, args.output, check=args.check)
