"""Find the run on main that left the newest compiled state (.github/actions/compiled-state).

usage: shared_state.py ARTIFACT_NAME

Prints the id of the run that uploaded the newest artifact of that name from this repository's main, or an empty
line when there is none. detect-changes asks once per pull request run, with the name of the build that takes
longest: a run that has this state has the others too, and a build whose state is missing there compiles everything.

A pull request, a fork's included, can upload an artifact of any name, and a fork's branch can be called main. So an
artifact counts only if its run's branch is main and its run's head repository is this repository.

Reads GH_TOKEN (actions: read), GITHUB_API_URL and GITHUB_REPOSITORY. Any error exits non-zero, and the pull request
then builds without a state.
"""
from __future__ import annotations

import json
import os
import sys
import urllib.parse
import urllib.request


def newest_main_run(artifacts: list) -> int | None:
    """The run id of the newest artifact that a run on this repository's main uploaded and that has not expired."""
    found = []
    for artifact in artifacts:
        run = artifact["workflow_run"] or {}
        if (artifact["expired"] is False and run.get("head_branch") == "main"
                and type(run.get("id")) is int and type(run.get("repository_id")) is int
                and run.get("head_repository_id") == run["repository_id"]):
            found.append((artifact["created_at"], run["id"]))
    return max(found)[1] if found else None


def main() -> int:
    name = sys.argv[1]
    request = urllib.request.Request(
        f"{os.environ.get('GITHUB_API_URL', 'https://api.github.com')}/repos/{os.environ['GITHUB_REPOSITORY']}"
        f"/actions/artifacts?per_page=30&name={urllib.parse.quote(name, safe='')}")
    request.add_header("Accept", "application/vnd.github+json")
    request.add_header("Authorization", f"Bearer {os.environ['GH_TOKEN']}")
    with urllib.request.urlopen(request, timeout=30) as response:
        artifacts = json.load(response)["artifacts"]
    print(newest_main_run([artifact for artifact in artifacts if artifact["name"] == name]) or "")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
