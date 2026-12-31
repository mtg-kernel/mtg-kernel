"""Reads the jobs of a workflow run in small pages, and tries again while GitHub fails.

GitHub ends a request after ten seconds with HTTP 502. One page with the 85 jobs of run 51259466857 took longer each
time (2026-12-23), a page of 30 took five seconds.
"""
from __future__ import annotations

import http.client
import sys
import time
import urllib.error
from typing import Callable, Iterator

PAGE = 30
ATTEMPTS = 4
# The jobs that run these scripts have ten minutes. After four of them a failed read is final.
STARTED = time.monotonic()
LAST_TRY = STARTED + 240
# GitHub's own failures. A refusal such as 403 or 404 would only come again.
FAILURES = frozenset({500, 502, 503, 504})


def read(get: Callable[[str], object], path: str):
    """`get(path)`, repeated while GitHub fails. Only for reads: a repeated dispatch or comment could be a second one."""
    for attempt in range(1, ATTEMPTS + 1):
        try:
            return get(path)
        except (OSError, http.client.HTTPException) as error:  # an HTTP error, a lost connection or a timeout
            if (attempt == ATTEMPTS or getattr(error, "code", 502) not in FAILURES
                    or time.monotonic() + 2 ** attempt > LAST_TRY):
                raise
            print(f"{path}: {error}. Trying again.", file=sys.stderr)
            if isinstance(error, urllib.error.HTTPError):
                error.close()
        time.sleep(2 ** attempt)


def jobs(get: Callable[[str], object], repo: str, run_id, query: str = "") -> Iterator[dict]:
    """Every job of the run, or of one attempt (`run_id` "8/attempts/2"). Whoever stops early saves the other pages."""
    page = 1
    while True:
        rows = read(get, f"/repos/{repo}/actions/runs/{run_id}/jobs?{query}per_page={PAGE}&page={page}")["jobs"]
        yield from rows
        if len(rows) < PAGE:
            return
        page += 1
