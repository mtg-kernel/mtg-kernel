"""Find the run on main that left the newest compiled state (.github/actions/compiled-state).

usage: shared_state.py ARTIFACT_NAME

Prints the id of the newest run that uploaded an artifact of that name and was started by a push to this repository's
main, or an empty line when there is none. detect-changes asks once per pull request run.

A pull request, a fork's included, can upload an artifact of any name, and a fork's branch can be called main. A manual
run on main can build another branch's code (focused-tests.yml does). So an artifact counts only if its run is one of
ci.yml, started by a push, on main of this repository. Only such a run's own jobs can put an artifact into it, so the
build downloads by name from that run.

Reads GH_TOKEN (actions: read), GITHUB_API_URL and GITHUB_REPOSITORY. Any error exits non-zero, and the pull request
then builds without a state.
"""
from __future__ import annotations

import json
import os
import sys
import urllib.parse
import urllib.request

WORKFLOW = ".github/workflows/ci.yml"
# Every run on main leaves one, so the newest candidates are nearly always enough.
MOST_RUNS_ASKED = 5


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


def ask(path: str) -> dict:
    request = urllib.request.Request(
        f"{os.environ.get('GITHUB_API_URL', 'https://api.github.com')}/repos/{os.environ['GITHUB_REPOSITORY']}"
        f"/actions/{path}")
    request.add_header("Accept", "application/vnd.github+json")
    request.add_header("Authorization", f"Bearer {os.environ['GH_TOKEN']}")
    with urllib.request.urlopen(request, timeout=20) as response:
        return json.load(response)


def main() -> int:
    name = sys.argv[1]
    artifacts = ask(f"artifacts?per_page=30&name={urllib.parse.quote(name, safe='')}")["artifacts"]
    runs = candidates(artifacts, name)[:MOST_RUNS_ASKED]
    print(next((run for run in runs if pushed_to_main(ask(f"runs/{run}"))), ""))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
