"""Find the run on main that left the newest compiled state (.github/actions/compiled-state).

usage: shared_state.py ARTIFACT_NAME

Prints the id of the newest run that uploaded an artifact of that name and was started by a push to this repository's
main, or an empty line when there is none to use. detect-changes asks once per pull request run.

A pull request, a fork's included, can upload an artifact of any name, and a fork's branch can be called main. A manual
run on main can build another branch's code (focused-tests.yml does), and a pushed tag called main looks like the branch
in the API. So an artifact counts only if its run is one of ci.yml, started by a push, at a commit in the history of
this repository's main. Only such a run's own jobs can put an artifact into it, so the build downloads by name from that
run. (A tag called main at such a commit passes this check. Its run has main's own ci.yml, which leaves a state only for
the branch.)

A state is no use either when the game rules have changed since, in main or in the pull request: that reaches most of the
crate, and the build then took 33 minutes from the state against 24 without one (rules batch 92, 2026-12-22). Every such
change gives the rules a new number.

Runs in the checkout of the pull request's merge commit, with its first parent there. Reads GH_TOKEN (actions: read,
contents: read), GITHUB_API_URL and GITHUB_REPOSITORY. Any error exits non-zero, and the pull request then builds without
a state.
"""
from __future__ import annotations

import json
import os
import subprocess
import sys
import urllib.parse
import urllib.request

WORKFLOW = ".github/workflows/ci.yml"
# Nearly every artifact of this name comes from a push to main, so the newest few are enough.
MOST_RUNS_ASKED = 5
# The file with the number of the rules.
RULES = "mtg-kernel/src/engine_identity_v1.rs"


def candidates(artifacts: list, name: str) -> list[int]:
    """The runs, newest artifact first, that may have left this state, by what the artifacts say about them."""
    found = []
    for artifact in artifacts:
        run = artifact["workflow_run"] or {}
        if (artifact["name"] == name and artifact["expired"] is False and run.get("head_branch") == "main"
                and type(run.get("id")) is int and type(run.get("repository_id")) is int
                and run.get("head_repository_id") == run["repository_id"]):
            found.append((artifact["created_at"], run["id"]))
    return [run for _, run in sorted(found, reverse=True)]


def pushed_to_main(run: dict) -> bool:
    """Whether this is a run of ci.yml that a push to this repository's main started."""
    return (run["event"] == "push" and run["path"] == WORKFLOW and run["head_branch"] == "main"
            and run["head_repository"]["id"] == run["repository"]["id"])


def in_history(comparison: dict) -> bool:
    """The API's comparison of a commit with main: whether main is that commit or has moved on from it."""
    return comparison["status"] in ("identical", "ahead")


def same_rules(comparison: dict) -> bool:
    """Whether main still has that commit's rules. The API lists 300 files at most."""
    files = [file["filename"] for file in comparison["files"]]
    return RULES not in files and len(files) < 300


def ask(path: str) -> dict:
    request = urllib.request.Request(
        f"{os.environ.get('GITHUB_API_URL', 'https://api.github.com')}/repos/{os.environ['GITHUB_REPOSITORY']}/{path}")
    request.add_header("Accept", "application/vnd.github+json")
    request.add_header("Authorization", f"Bearer {os.environ['GH_TOKEN']}")
    with urllib.request.urlopen(request, timeout=20) as response:
        return json.load(response)


def usable(number: int) -> bool:
    run = ask(f"actions/runs/{number}")
    if not pushed_to_main(run):
        return False
    comparison = ask(f"compare/{run['head_sha']}...refs/heads/main?per_page=1")
    return in_history(comparison) and same_rules(comparison)


def main() -> int:
    name = sys.argv[1]
    if subprocess.run(["git", "diff", "--quiet", "HEAD^1", "HEAD", "--", RULES]).returncode:
        print("")
        return 0
    artifacts = ask(f"actions/artifacts?per_page=30&name={urllib.parse.quote(name, safe='')}")["artifacts"]
    print(next(filter(usable, candidates(artifacts, name)[:MOST_RUNS_ASKED]), ""))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
