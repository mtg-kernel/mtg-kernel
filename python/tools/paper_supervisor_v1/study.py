"""Serial RL 06 study for an explicitly authorized, supervised caller.

The caller authenticates inputs, enforces resource and process timeouts, and
keeps job receipts private. Only the completion index identifies a complete
set of frozen exports. No game scores or analysis are returned here.
"""

from hashlib import sha256
import time

import paper_paired_ppo_v1 as study
from paper_paired_ppo_v1 import canonical, check_hash, require, Stopped


class EnvironmentalVoid(RuntimeError):
    """An incident classified and documented by the operator at interruption."""

    def __init__(self, incident):
        require(isinstance(incident, str) and incident.strip(), "missing environmental incident")
        super().__init__(incident)


class _Budget:
    """Charge each contiguous phase once, rounding elapsed time up to milliseconds."""

    def __init__(self, plan, execute, clock):
        self.clock, self.execute = clock, execute
        self.start = clock()
        self.paid = plan["preflight_ms"]
        self.limit = plan["max_total_ms"]
        for value in (self.paid, self.limit, plan["reserve_tail_ms"]):
            require(type(value) is int and value > 0, "missing or invalid study charge or limit")
        require(self.limit <= study.TOTAL_MS, "study ceiling exceeds design")

    def elapsed(self):
        duration = self.clock() - self.start
        require(duration >= 0, "clock moved backwards")
        return (duration + 999_999) // 1_000_000

    def remaining(self, training=False):
        limit = self.limit - self.paid
        return (min(limit, study.LIMIT_MS) if training else limit) - self.elapsed()

    def settle(self):
        now = self.clock()
        require(now >= self.start, "clock moved backwards")
        charge = (now - self.start + 999_999) // 1_000_000
        self.start = now
        self.paid += charge
        if self.paid > self.limit:
            raise Stopped("study time exhausted")
        return charge

    def call(self, job):
        training = job["op"] == "block"
        timeout = self.remaining(training)
        if timeout <= 0:
            raise Stopped("worker deadline exhausted")
        result = self.execute(job, timeout)
        if self.remaining(training) < 0:
            raise Stopped("worker exceeded deadline")
        return result


def _block(ordinal, attempt, publications, block, *, replay=False):
    def predecessor(index):
        return publications[index - 1]["checkpoint"] if index > 0 else None

    job = dict(op="replay" if replay else "block", ordinal=ordinal, attempt=attempt, block=block,
               current=predecessor(block - 1), previous=predecessor(block - 2))
    if replay:
        job["checkpoint"] = predecessor(block)
    return job


def _training(plan, starts, budget, publish):
    runs, checkpoints, receipts = [], set(), set()
    orders, streams = {}, set()
    for ordinal, start in enumerate(starts):
        run = dict(start, ordinal=ordinal, attempts=[],
                   training_schedule_sha256=study.training_identity(start["training_seed"]))
        for attempt in range(2):
            publications = run["publications"] = []
            seen = set()
            record = dict(status="failed", initial_parameters_sha256=start["initial_parameters_sha256"])
            incident = None
            try:
                for block in range(1, study.BLOCKS + 1):
                    job = _block(ordinal, attempt, publications, block)
                    row = budget.call(job)
                    # The worker returns only after its checkpoint is durable.
                    row = dict(row, elapsed_ms=budget.elapsed())
                    pin = row["checkpoint"]
                    check_hash(pin)
                    require(pin not in seen and pin not in checkpoints, "duplicate training checkpoint")
                    require(type(row["block"]) is int and row["block"] == block
                            and type(row["games"]) is int and row["games"] == block * study.GAMES,
                            "wrong block or game count")
                    require(row["elapsed_ms"] > (publications[-1]["elapsed_ms"] if publications else 0),
                            "invalid publication time")
                    seen.add(pin)
                    publications.append(row)
                    if block == 1 and row["elapsed_ms"] > study.TIME_MS:
                        raise Stopped("no checkpoint at the time budget")
                    # Validate each prefix before another block can start.
                    # A void cannot contribute to the completed-pair checks.
                    if block == study.BLOCKS:
                        study.check_optimizer(run, orders, streams)
                    else:
                        study.check_optimizer(run, orders.copy(), streams.copy())
                checkpoints.update(seen)
                record["status"] = "complete"
            except EnvironmentalVoid as error:
                record.update(status="void", reason="environmental")
                incident = str(error)
                if attempt:
                    raise
            finally:
                # The exclusive attempt file keeps partial and void histories,
                # even though only a successful history can appear in a panel.
                receipt = publish(f"study-attempt-{ordinal}-{attempt}.json", dict(
                    record, ordinal=ordinal, attempt=attempt, start=start, incident=incident,
                    manifest_sha256=plan["manifest_sha256"], publications=publications,
                    elapsed_ms=budget.elapsed()))
                check_hash(receipt)
                require(receipt not in receipts, "reused attempt receipt")
                receipts.add(receipt)
                charged = budget.settle()
                if charged > study.LIMIT_MS:
                    raise Stopped("attempt time exhausted")
                run["attempts"].append(dict(record, receipt_sha256=receipt, elapsed_ms=charged))
            require(charged > 0, "missing attempt charge")
            if record["status"] == "complete":
                run["status"] = "complete"
                runs.append(run)
                break
    return runs


def _replay(runs, budget):
    # Reproduce both learners of the first registered pair, from their
    # original starts through all updates. Run.block verifies the full store.
    for run in runs[:len(study.ARMS)]:
        history = run["publications"]
        for block, expected in enumerate(history, 1):
            job = _block(run["ordinal"], len(run["attempts"]) - 1, history, block, replay=True)
            actual = budget.call(job)
            require(canonical(actual) == canonical({k: v for k, v in expected.items() if k != "elapsed_ms"}),
                    "primary store replay mismatch")


def _development(plan, schedule, runs, budget):
    expected = [{(a, b, seed, seat): first for a, b, seed, seat, first in study.panel(schedule["decks"])
                 if seat == f"p{i}"} for i in (0, 1)]
    exports, evaluated = {}, {}
    for endpoint in ("games", "time"):
        for opponent in study.OPPONENTS:
            header = dict(protocol_sha256=plan["manifest_sha256"], allocation_sha256=plan["allocation_sha256"],
                          panel_sha256=schedule["panel_sha256"][opponent],
                          opponent_sha256=plan["opponent_sha256"][opponent],
                          opponent_checkpoint_sha256=study.REBOUND[opponent])
            panel = dict(header, budget=endpoint, opponent=opponent, runs=[])
            for run in runs:
                selected = study.checkpoint(run["publications"], endpoint)
                pin = selected["checkpoint"]
                # A fast learner can reach block 50 by four hours. Its two
                # endpoints use the exact same games against this opponent.
                if (pin, opponent) in evaluated:
                    panel["runs"].append(evaluated[pin, opponent])
                    continue
                rows, deals = [], {}
                for seat in (0, 1):
                    half = budget.call(dict(op="development", ordinal=run["ordinal"],
                                            attempt=len(run["attempts"]) - 1, block=selected["block"],
                                            current=None, previous=None, checkpoint=pin,
                                            opponent=opponent, seat=seat))
                    # Check the exact seat, key set, endings and identity of
                    # each half before advancing. Do not form a statistic.
                    games = half["games"]
                    checked = study.score(games, expected[seat], pin, header)
                    deals.update((key, deal) for key, (deal, _) in checked.items())
                    rows.extend(games)
                observed = sha256(canonical(sorted(deals.items())).encode()).hexdigest()
                require(observed == study.DEVELOPMENT_DEALS_SHA, "unexpected development openings")
                evaluated[pin, opponent] = dict(run, **header, evaluated_checkpoint=pin, games=rows)
                panel["runs"].append(evaluated[pin, opponent])
            exports[f"study-{endpoint}-{opponent}.json"] = panel
    return exports


def run_study(plan, starts, execute, publish, *, monotonic_ns=time.monotonic_ns):
    """Run only under a separate study authorization, never during qualification.

    execute(job, timeout_ms) returns the pinned trainer's block or development
    result. publish(filename, record) durably creates a private, immutable
    JSON file and returns its digest. No analysis until all six files and
    the completion index have been written and authenticated.
    """
    budget = _Budget(plan, execute, monotonic_ns)
    phase = "preflight"
    try:
        schedule = study.schedule()
        check_hash(plan["manifest_sha256"])
        check_hash(plan["allocation_sha256"])
        opponents = plan["opponent_sha256"]
        require(set(opponents) == set(study.OPPONENTS) and len(set(opponents.values())) == len(opponents),
                "incomplete or repeated opponent identity")
        for digest in opponents.values():
            check_hash(digest)
        study.starting_parameters(starts)
        require([[s["training_seed"], s["arm"]] for s in starts] == schedule["serial_order"],
                "wrong study run order")
        costs = dict(preflight_ms=plan["preflight_ms"] + budget.settle())
        if budget.remaining() <= plan["reserve_tail_ms"]:
            raise Stopped("insufficient time for training")
        phase = "training"
        runs = _training(plan, starts, budget, publish)
        if budget.remaining() < plan["reserve_tail_ms"]:
            raise Stopped("insufficient time for replay and evaluation")
        phase = "replay"
        _replay(runs, budget)
        costs["replay_ms"] = budget.settle()
        require(costs["replay_ms"] > 0, "missing replay charge")
        phase = "development"
        panels = _development(plan, schedule, runs, budget)
        costs["evaluation_ms"] = budget.settle()
        require(costs["evaluation_ms"] > 0, "missing evaluation charge")
        # All device work is over. Only now add the common final charges
        # and write the six exports. A partial set has no completion index.
        phase = "export"
        pins = {}
        for name, panel in panels.items():
            pins[name] = publish(name, dict(panel, **costs))
            check_hash(pins[name])
        result = dict(status="complete", manifest_sha256=plan["manifest_sha256"], exports=pins,
                      costs=costs, total_ms=budget.paid)
        publish("study-complete.json", result)
        return result
    except BaseException as error:
        publish("study-stopped.json", dict(status="stopped", phase=phase, reason=type(error).__name__,
                                           total_ms=budget.paid + budget.elapsed()))
        raise
