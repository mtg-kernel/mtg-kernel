"""The workflow's runs-on expressions send only trusted events to self-hosted runners.

The expressions are evaluated here with a small evaluator for the part of GitHub's expression language
they use (&&, ||, ==, !=, parentheses, string literals, context lookups, fromJSON, contains, startsWith, endsWith
and format).
"""
import json
import os
import re
import shlex
import shutil
import subprocess
import sys
import tempfile
import textwrap
import unittest
from pathlib import Path

WORKFLOW = Path(__file__).resolve().parents[3] / ".github" / "workflows" / "ci.yml"
TOKEN = re.compile(r"\s*(&&|\|\||==|!=|[(),]|'(?:[^']|'')*'|[A-Za-z_][\w.\-]*)")
REPOSITORY, OWNER = "owner/project", "maintainer"
ALLOWED = json.dumps([OWNER, "helper"])
WINDOWS_POOL, PR_POOL, LINUX_POOL = ["self-hosted", "windows-pool"], ["self-hosted", "pr-pool"], ["self-hosted", "linux-pool"]


def truthy(value):
    return value not in ("", None, False, 0)


def number(value):
    """GitHub's conversion for a loose comparison: null 0, booleans 1 and 0, strings parsed (NaN if not a number)."""
    if value is None:
        return 0.0
    if isinstance(value, (bool, int, float)):
        return float(value)
    if isinstance(value, str):
        try:
            return float(value.strip() or 0)
        except ValueError:
            return float("nan")
    return float("nan")


def equal(left, right):
    if isinstance(left, str) and isinstance(right, str):
        return left.lower() == right.lower()
    if isinstance(left, (list, dict)) or isinstance(right, (list, dict)):
        return left is right
    if type(left) is type(right):
        return left == right
    # Different primitive types compare as numbers: true == '1', null == '0', 100 == '1e2'.
    return number(left) == number(right)


class Evaluator:
    def __init__(self, text, context):
        self.tokens, self.context, self.at = TOKEN.findall(text), context, 0
        if "".join(self.tokens) != re.sub(r"\s+(?=(?:[^']*'[^']*')*[^']*$)", "", text):
            raise ValueError("unsupported expression syntax")

    def take(self, expected=None):
        token = self.tokens[self.at]
        if expected is not None and token != expected:
            raise ValueError(f"expected {expected}, found {token}")
        self.at += 1
        return token

    def peek(self):
        return self.tokens[self.at] if self.at < len(self.tokens) else None

    def either(self, resolve=True):
        value = self.both(resolve)
        while self.peek() == "||":
            self.take()
            use_other = resolve and not truthy(value)
            other = self.both(use_other)
            if use_other:
                value = other
        return value

    def both(self, resolve):
        value = self.comparison(resolve)
        while self.peek() == "&&":
            self.take()
            use_other = resolve and truthy(value)
            other = self.comparison(use_other)
            if use_other:
                value = other
        return value

    def comparison(self, resolve):
        value = self.operand(resolve)
        while self.peek() in ("==", "!="):
            negate = self.take() == "!="
            other = self.operand(resolve)
            if resolve:
                value = equal(value, other) != negate
        return value

    def operand(self, resolve):
        token = self.take()
        if token == "(":
            value = self.either(resolve)
            self.take(")")
            return value
        if token.startswith("'"):
            return token[1:-1].replace("''", "'")
        if self.peek() == "(":
            self.take("(")
            arguments = [self.either(resolve)]
            while self.peek() == ",":
                self.take()
                arguments.append(self.either(resolve))
            self.take(")")
            # Parse skipped branches without evaluating any functions in them.
            if token not in ("fromJSON", "format", "contains", "startsWith", "endsWith", "join"):
                raise ValueError(f"unsupported function {token}")
            return call(token, arguments) if resolve else None
        return self.context.get(token, "")


def text(value):
    """GitHub's string conversion of a primitive."""
    if value is None:
        return ""
    if isinstance(value, bool):
        return "true" if value else "false"
    if isinstance(value, float) and value.is_integer():
        return str(int(value))
    return value if isinstance(value, str) else ("Array" if isinstance(value, list) else "Object" if isinstance(value, dict) else str(value))


def call(name, arguments):
    if name == "fromJSON":
        return json.loads(arguments[0])
    if name == "join":
        return arguments[1].join(text(element) for element in arguments[0]) if isinstance(arguments[0], list) \
            else text(arguments[0])
    if name == "format":
        return re.sub(r"\{(\d+)\}", lambda match: str(arguments[1 + int(match.group(1))]), arguments[0])
    if isinstance(arguments[0], str):
        # GitHub compares strings case-insensitively; a missing value is ''.
        search, item = arguments[0].lower(), str(arguments[1]).lower()
        return {"contains": item in search, "startsWith": search.startswith(item), "endsWith": search.endswith(item)}[name]
    if name == "contains" and isinstance(arguments[0], list):
        # Array membership uses the == comparison (case-insensitive for strings); an object never equals a name.
        return any(equal(element, arguments[1]) for element in arguments[0])
    raise ValueError(f"{name} of a {type(arguments[0]).__name__}")


# Tests that run a step's own commands need the tools of a hosted Linux machine.
STEP_TOOLS = sys.platform.startswith("linux") and all(map(shutil.which, ("bash", "tar", "zstd")))


def evaluate(expression, **context):
    evaluator = Evaluator(expression, context)
    value = evaluator.either()
    if evaluator.peek() is not None:
        raise ValueError("trailing tokens")
    return value


def runs_on_expressions():
    """{job name: runs-on expression} for every job whose runner is chosen by an expression."""
    text = WORKFLOW.read_text(encoding="utf-8")
    jobs = re.split(r"^  ([a-z][a-z-]*):\n", text[text.index("\njobs:\n"):], flags=re.MULTILINE)
    found = {}
    for name, body in zip(jobs[1::2], jobs[2::2]):
        match = re.search(r"^    runs-on: \$\{\{ (.*) \}\}$", body, re.MULTILINE)
        if match:
            found[name] = match.group(1)
    return found


def event(name="pull_request", head=REPOSITORY, actor=OWNER, triggering=None, **more):
    # Trusted by default: the actor and the triggering actor are both in the self-hosted allow-list.
    context = {"github.event_name": name, "github.repository": REPOSITORY, "github.actor": actor,
               "github.triggering_actor": triggering or actor, "vars.MTG_CI_SELF_HOSTED_ACTORS": ALLOWED}
    if name == "pull_request":
        context["github.event.pull_request.head.repo.full_name"] = head
    return {**context, **more}


EVERY_POOL = {"vars.MTG_CI_WINDOWS_RUNNER": json.dumps(WINDOWS_POOL), "vars.MTG_CI_PR_WINDOWS_RUNNER": json.dumps(PR_POOL),
              "vars.MTG_CI_PR_WINDOWS_GROUPS": '["workspace-targets", "eternal"]',
              "needs.detect-changes.outputs.pr_windows_groups": '["workspace-targets", "eternal"]',
              "vars.MTG_CI_LINUX_RUNNER": json.dumps(LINUX_POOL), "vars.MTG_CI_LINUX_GROUPS": '["eternal", "workspace-targets"]'}


# Trusted except for the actor list: an unlisted actor, triggering actor or bot, and a missing, empty or malformed list.
UNLISTED = [event(actor="someone"), event("push", actor="someone"), event("workflow_dispatch", actor="github-actions[bot]"),
            event(actor="maintaine"), event(actor="maintainer2"), event(triggering="someone"),
            event("push", actor="someone", triggering=OWNER)]
BAD_LISTS = [event(**{"vars.MTG_CI_SELF_HOSTED_ACTORS": value})
             for value in ("", "[]", "null", f'"{OWNER}"', f'"{OWNER}x"', f'["{OWNER}"', f' ["{OWNER}"]', OWNER,
                           f'{{"{OWNER}": 1}}', f'[["{OWNER}"]]', f'[{{"{OWNER}": true}}]',
                           f'["{OWNER}","helper"]', f'["{OWNER}" , "helper"]')]

# Jobs on MTG_CI_DETECT_RUNNER: light, generic jobs whose runner does not depend on the matrix.
LIGHT_JOBS = ("detect-changes", "rust-tests")
DETECT_POOL = ["self-hosted", "fleet-mac-linux"]
LIGHT = {"vars.MTG_CI_DETECT_RUNNER": json.dumps(DETECT_POOL), "vars.MTG_CI_SELF_HOSTED_ACTORS": ALLOWED}


def by(actor, triggering=None, **context):
    return {"github.actor": actor, "github.triggering_actor": triggering or actor, **context}

class EvaluatorTests(unittest.TestCase):
    def test_operators_follow_github_semantics(self):
        self.assertEqual(evaluate("a == 'x' && fromJSON(b) || c", a="X", b='["p", "q"]', c="hosted"), ["p", "q"])
        self.assertEqual(evaluate("a == 'x' && fromJSON(b) || c", a="y", b='"p"', c="hosted"), "hosted")
        self.assertEqual(evaluate("missing || 'it''s'"), "it's")
        self.assertTrue(evaluate("contains(fromJSON(list || '[]'), item) && (a != 'b')", list='["k"]', item="k", a="c"))
        self.assertFalse(evaluate("contains(fromJSON(list || '[]'), item)", item="k"))
        with self.assertRaises(ValueError):
            evaluate("a ? b : c")

    def test_and_or_short_circuit_function_calls(self):
        self.assertEqual(evaluate("missing && fromJSON(setting) || 'hosted'", setting="["), "hosted")
        self.assertEqual(evaluate("'hosted' || fromJSON(setting)", setting="["), "hosted")
        with self.assertRaises(json.JSONDecodeError):
            evaluate("'selected' && fromJSON(setting)", setting="[")

    def test_and_or_short_circuit_and_string_functions(self):
        self.assertEqual(evaluate("a && fromJSON(b) || 'hosted'", b="not json"), "hosted")
        with self.assertRaises(ValueError):
            evaluate("a && fromJSON(b) || 'hosted'", a="x", b="not json")
        self.assertTrue(evaluate("startsWith(a, '[') && endsWith(a, ']') && contains(a, format('\"{0}\"', b))",
                                 a='["Who"]', b="who"))
        self.assertFalse(evaluate("startsWith(a, '[')"))
        self.assertTrue(evaluate("contains(fromJSON(a), b)", a='["Who"]', b="wHO"))
        self.assertFalse(evaluate("contains(fromJSON(a), b)", a='[{"who": true}, ["who"]]', b="who"))


class RoutingTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.expressions = runs_on_expressions()
        cls.groups = cls.expressions["rust-test-groups"]

    def route(self, system, group, **context):
        return evaluate(self.groups, **{"matrix.os": system, "matrix.group": group, **context})

    def test_every_expression_that_reads_a_setting_is_found(self):
        self.assertEqual(sorted(self.expressions), ["detect-changes", "eternal-integration-build", "eternal-lib-build", "limited-build",
                                                    "python-env-build", "python-env-build-linux",
                                                    "python-tests", "python-tests-linux",
                                                    "rust-eternal-integration-parts", "rust-eternal-lib-parts",
                                                    "rust-eternal-lib-rest", "rust-limited-groups",
                                                    "rust-test-groups", "rust-tests", "rust-workspace-lib-parts",
                                                    "rust-workspace-lib-parts-linux", "workspace-lib-build",
                                                    "workspace-lib-build-linux"])

    def test_a_fork_pull_request_always_runs_on_hosted_runners(self):
        fork = event(head="someone/fork", **EVERY_POOL)
        for name, expression in self.expressions.items():
            if name in LIGHT_JOBS:
                continue
            for system in ("ubuntu-24.04", "windows-2025"):
                for group in ("eternal", "workspace-targets", "standard"):
                    with self.subTest(job=name, system=system, group=group):
                        self.assertEqual(evaluate(expression, **{"matrix.os": system, "matrix.group": group, **fork}),
                                         system)

    def test_every_listed_actor_runs_on_self_hosted_runners(self):
        for actor in (OWNER, "helper", OWNER.upper()):
            with self.subTest(actor=actor):
                self.assertEqual(self.route("ubuntu-24.04", "eternal", **event(actor=actor), **EVERY_POOL), LINUX_POOL)
                self.assertEqual(self.route("windows-2025", "workspace-lib", **event("push", actor=actor), **EVERY_POOL),
                                 WINDOWS_POOL)

    def test_only_listed_actors_run_on_self_hosted_runners(self):
        # A same-repository branch pushed by any account outside MTG_CI_SELF_HOSTED_ACTORS (a collaborator, a
        # bot), a re-run by one, and a missing, empty or malformed list all stay hosted. No owner comparison:
        # in an organization github.repository_owner is the organization.
        for expression in self.expressions.values():
            self.assertNotIn("repository_owner", expression)
        for untrusted in UNLISTED + BAD_LISTS:
            for name, expression in self.expressions.items():
                for system in ("ubuntu-24.04", "windows-2025"):
                    with self.subTest(job=name, system=system, event=untrusted["github.event_name"]):
                        expected = "ubuntu-24.04" if name in LIGHT_JOBS else system
                        self.assertEqual(evaluate(expression, **{"matrix.os": system, "matrix.group": "eternal",
                                                                 "vars.MTG_CI_DETECT_RUNNER": json.dumps(DETECT_POOL),
                                                                 **EVERY_POOL, **untrusted}), expected)

    def test_a_non_string_member_never_admits_a_coerced_name(self):
        # Array contains() compares loosely (true == '1', null == '0', 100 == '1e2'); the rejoin check refuses any
        # list with a non-string member, so such a list admits nobody.
        for value, actor in ((f'["{OWNER}", true]', "1"), (f'["{OWNER}", null]', "0"), (f'["{OWNER}", 100]', "1e2"),
                             (f'["{OWNER}", 8]', "8")):
            with self.subTest(value=value):
                self.assertTrue(evaluate("contains(fromJSON(list), name)", list=value, name=actor))
                for context in (event(triggering=actor), event()):
                    self.assertEqual(self.route("ubuntu-24.04", "eternal",
                                                **{**context, **EVERY_POOL, "vars.MTG_CI_SELF_HOSTED_ACTORS": value}),
                                     "ubuntu-24.04")

    def test_a_bracketed_invalid_list_fails_closed(self):
        # GitHub fails the job when fromJSON cannot parse, before any runner takes it. A fork pull request
        # never parses the list, so it stays hosted.
        for value in (f"[{OWNER}]", f'["{OWNER}" garbage]'):
            with self.subTest(value=value):
                bad = {"vars.MTG_CI_SELF_HOSTED_ACTORS": value}
                with self.assertRaises(ValueError):
                    self.route("ubuntu-24.04", "eternal", **{**event(), **EVERY_POOL, **bad})
                self.assertEqual(self.route("ubuntu-24.04", "eternal", **{**event(head="someone/fork"), **EVERY_POOL, **bad}),
                                 "ubuntu-24.04")

    def test_a_manual_heartbeat_needs_a_listed_actor(self):
        text = (WORKFLOW.parent / "mac-heartbeat.yml").read_text(encoding="utf-8")
        condition, = re.findall(r"^    if: (.+)$", text, re.MULTILINE)
        self.assertTrue(evaluate(condition, **{"github.event_name": "schedule"}))
        self.assertTrue(evaluate(condition, **event("workflow_dispatch")))
        self.assertTrue(evaluate(condition, **event("workflow_dispatch", actor="helper")))
        for untrusted in (event("workflow_dispatch", actor="someone"), event("workflow_dispatch", triggering="someone"),
                          event("workflow_dispatch", **{"vars.MTG_CI_SELF_HOSTED_ACTORS": ""}),
                          event("workflow_dispatch", **{"vars.MTG_CI_SELF_HOSTED_ACTORS": f'["{OWNER}", 1]'})):
            self.assertFalse(evaluate(condition, **untrusted))

    def test_pull_request_windows_groups_follow_the_budget_output(self):
        # The variable names the candidates; only the groups detect-changes chose within the budget route.
        settings = {**EVERY_POOL, "vars.MTG_CI_PR_WINDOWS_GROUPS": '["native-store", "workspace-targets"]',
                    "needs.detect-changes.outputs.pr_windows_groups": '["workspace-targets"]'}
        self.assertEqual(self.route("windows-2025", "workspace-targets", **event(), **settings), PR_POOL)
        self.assertEqual(self.route("windows-2025", "native-store", **event(), **settings), WINDOWS_POOL)
        none = {**settings, "needs.detect-changes.outputs.pr_windows_groups": ""}
        self.assertEqual(self.route("windows-2025", "workspace-targets", **event(), **none), WINDOWS_POOL)

    def test_the_budget_step_reads_the_routing_variables_for_trusted_pull_requests_only(self):
        block = job_block("detect-changes", "rust-quality")
        budget = block.index("      - name: Choose the self-hosted pull request groups")
        self.assertLess(block.index("      - name: Choose the checks"), budget)
        step = block[budget:].split("\n      - name: ", 1)[0]
        condition, = re.findall(r"^        if: (.+)$", step, re.MULTILINE)
        context = event(**{"steps.scope.outputs.scope": "pr",
                           "steps.classify.outputs.rust_relevant": "true",
                           "steps.checks.outputs.checks": "all"})
        self.assertTrue(evaluate(condition, **context))
        for override in ({"steps.scope.outputs.scope": "draft"},
                         {"steps.classify.outputs.rust_relevant": "false"},
                         {"steps.checks.outputs.checks": "trainer"},
                         {"steps.checks.outputs.checks": "workflow"},
                         {"github.event_name": "workflow_dispatch"},
                         {"github.actor": "contributor"},
                         {"github.triggering_actor": "contributor"},
                         {"vars.MTG_CI_SELF_HOSTED_ACTORS": ""},
                         {"github.event.pull_request.head.repo.full_name": "someone/fork"}):
            with self.subTest(override=override):
                self.assertFalse(evaluate(condition, **{**context, **override}))
        for line in ("PR_GROUPS: ${{ vars.MTG_CI_PR_WINDOWS_GROUPS }}", "PR_RUNNER: ${{ vars.MTG_CI_PR_WINDOWS_RUNNER }}",
                     "PR_SLOTS: ${{ vars.MTG_CI_PR_WINDOWS_SLOTS }}", "run: python3 tools/ci/self_hosted_budget.py"):
            self.assertIn(line, step)
        self.assertIn("pr_windows_groups: ${{ steps.budget.outputs.groups }}", block)
        self.assertIn("      actions: read\n", block)
        self.assertIn("timeout-minutes: 2\n        continue-on-error: true\n", step)

    def test_named_linux_groups_go_to_the_linux_runner_for_trusted_events(self):
        for trusted in (event(), event("push"), event("workflow_dispatch")):
            with self.subTest(event=trusted["github.event_name"]):
                self.assertEqual(self.route("ubuntu-24.04", "eternal", **trusted, **EVERY_POOL), LINUX_POOL)
                self.assertEqual(self.route("ubuntu-24.04", "standard", **trusted, **EVERY_POOL), "ubuntu-24.04")

    def test_linux_stays_hosted_unless_both_settings_are_present(self):
        cases = [{}, {"vars.MTG_CI_LINUX_GROUPS": '["eternal"]'}, {"vars.MTG_CI_LINUX_RUNNER": json.dumps(LINUX_POOL)},
                 {"vars.MTG_CI_LINUX_GROUPS": "[]", "vars.MTG_CI_LINUX_RUNNER": json.dumps(LINUX_POOL)},
                 {"vars.MTG_CI_WINDOWS_RUNNER": json.dumps(WINDOWS_POOL), "vars.MTG_CI_PR_WINDOWS_RUNNER": json.dumps(PR_POOL),
                  "vars.MTG_CI_PR_WINDOWS_GROUPS": '["eternal"]', "needs.detect-changes.outputs.pr_windows_groups": '["eternal"]',
                  "inputs.windows_runner": json.dumps(WINDOWS_POOL)}]
        for settings in cases:
            with self.subTest(settings=settings):
                self.assertEqual(self.route("ubuntu-24.04", "eternal", **event(), **settings), "ubuntu-24.04")

    def test_linux_settings_do_not_move_windows_groups(self):
        linux_only = {key: value for key, value in EVERY_POOL.items() if "LINUX" in key}
        self.assertEqual(self.route("windows-2025", "eternal", **event(), **linux_only), "windows-2025")
        self.assertEqual(self.route("windows-2025", "eternal", **event("push"), **linux_only), "windows-2025")

    def test_the_values_set_today_route_what_they_routed_before(self):
        # A named Linux group to the Linux pool, a named Windows group of a pull request to the pull request
        # Windows pool. (From 2026-11-18 to 11-24 the named Linux group was the Eternal integration suite,
        # then one job of this matrix, and the named Windows group workspace-lib; both now run in hosted
        # parts of their own, which no variable routes.)
        today = {"vars.MTG_CI_LINUX_GROUPS": '["workspace-targets"]', "vars.MTG_CI_LINUX_RUNNER": json.dumps(LINUX_POOL),
                 "needs.detect-changes.outputs.pr_windows_groups": '["workspace-targets"]',
                 "vars.MTG_CI_PR_WINDOWS_RUNNER": json.dumps(PR_POOL)}
        self.assertEqual(self.route("ubuntu-24.04", "workspace-targets", **event(), **today), LINUX_POOL)
        self.assertEqual(self.route("ubuntu-24.04", "eternal", **event(), **today), "ubuntu-24.04")
        self.assertEqual(self.route("windows-2025", "workspace-targets", **event(), **today), PR_POOL)
        for part in ("native-store", "native-store-1"):
            with self.subTest(part=part):
                self.assertEqual(self.route("windows-2025", part, **event(), **today), "windows-2025")

    def test_a_group_run_as_parts_routes_each_part_by_its_own_name(self):
        first = {"needs.detect-changes.outputs.pr_windows_groups": '["native-store"]',
                 "vars.MTG_CI_PR_WINDOWS_RUNNER": json.dumps(PR_POOL)}
        self.assertEqual(self.route("windows-2025", "native-store", **event(), **first), PR_POOL)
        self.assertEqual(self.route("windows-2025", "native-store-1", **event(), **first), "windows-2025")
        both = {**first, "needs.detect-changes.outputs.pr_windows_groups": '["native-store", "native-store-1"]'}
        self.assertEqual(self.route("windows-2025", "native-store-1", **event(), **both), PR_POOL)

    def test_named_limited_groups_go_to_the_linux_runner_for_trusted_events(self):
        limited = self.expressions["rust-limited-groups"]
        settings = {"vars.MTG_CI_LINUX_GROUPS": '["limited-only-3", "limited"]', "vars.MTG_CI_LINUX_RUNNER": json.dumps(LINUX_POOL)}

        def route(system, group, **context):
            return evaluate(limited, **{"matrix.os": system, "matrix.group": group, **context})

        for trusted in (event(), event("push"), event("workflow_dispatch")):
            with self.subTest(event=trusted["github.event_name"]):
                self.assertEqual(route("ubuntu-24.04", "limited-only-3", **trusted, **settings), LINUX_POOL)
                self.assertEqual(route("ubuntu-24.04", "limited-only-2", **trusted, **settings), "ubuntu-24.04")
                self.assertEqual(route("ubuntu-24.04", "limited", **trusted, **settings), LINUX_POOL)
                self.assertEqual(route("ubuntu-24.04", "limited-only", **trusted, **settings), "ubuntu-24.04")
                self.assertEqual(route("ubuntu-24.04", "limited-model", **trusted, **settings), "ubuntu-24.04")
        self.assertEqual(route("ubuntu-24.04", "limited", **event(), **{"vars.MTG_CI_LINUX_GROUPS": '["limited"]'}),
                         "ubuntu-24.04")
        self.assertEqual(route("ubuntu-24.04", "limited", **event()), "ubuntu-24.04")
        # Linux settings never move a Windows Limited group, which keeps its own variable.
        self.assertEqual(route("windows-2025", "limited", **event("push"), **settings), "windows-2025")
        for group in ("limited", "limited-only-3"):
            self.assertEqual(route("windows-2025", group, **event("push"), **EVERY_POOL), WINDOWS_POOL)

    def test_windows_routing_is_unchanged(self):
        self.assertEqual(self.route("windows-2025", "workspace-targets", **event(), **EVERY_POOL), PR_POOL)
        self.assertEqual(self.route("windows-2025", "native-store", **event(), **EVERY_POOL), WINDOWS_POOL)
        self.assertEqual(self.route("windows-2025", "workspace-targets", **event("push"), **EVERY_POOL), WINDOWS_POOL)
        self.assertEqual(self.route("windows-2025", "workspace-targets", **event(), **EVERY_POOL,
                                    **{"inputs.windows_runner": '"windows-2025"'}), "windows-2025")
        self.assertEqual(self.route("windows-2025", "workspace-targets", **event()), "windows-2025")


class LightJobRoutingTests(unittest.TestCase):
    """detect-changes and the rust-tests gate: self-hosted only for a listed actor's trusted event."""

    @classmethod
    def setUpClass(cls):
        expressions = runs_on_expressions()
        cls.light = {name: expressions[name] for name in LIGHT_JOBS}

    def assertRoutes(self, expected, **context):
        for name, expression in self.light.items():
            for system in ("ubuntu-24.04", "windows-2025"):
                with self.subTest(job=name, system=system):
                    self.assertEqual(evaluate(expression, **{"matrix.os": system, **context}), expected)

    def test_both_jobs_share_one_expression(self):
        self.assertEqual(len(set(self.light.values())), 1)
        self.assertNotIn("repository_owner", self.light["detect-changes"])

    def test_unset_variable_keeps_the_hosted_runner(self):
        for trusted in (event(), event("push"), event("workflow_dispatch")):
            with self.subTest(event=trusted["github.event_name"]):
                self.assertRoutes("ubuntu-24.04", **{**trusted, **by(OWNER)})
                self.assertRoutes("ubuntu-24.04", **{**trusted, **by(OWNER), **EVERY_POOL,
                                                     "vars.MTG_CI_SELF_HOSTED_ACTORS": LIGHT["vars.MTG_CI_SELF_HOSTED_ACTORS"]})
                self.assertRoutes("ubuntu-24.04", **{**trusted, **by(OWNER), **LIGHT, "vars.MTG_CI_DETECT_RUNNER": ""})

    def test_a_listed_actor_runs_on_the_named_runner(self):
        for trusted in (event(), event("push"), event("workflow_dispatch")):
            for actor in (OWNER, "helper", "MAINTAINER"):
                with self.subTest(event=trusted["github.event_name"], actor=actor):
                    self.assertRoutes(DETECT_POOL, **{**trusted, **by(actor), **LIGHT})

    def test_an_unlisted_actor_stays_hosted(self):
        for actor, triggering in (("someone", None), ("maintaine", None), ("maintainer2", None), ("", None),
                                  (OWNER, "someone"), ("someone", OWNER)):
            with self.subTest(actor=actor, triggering=triggering):
                self.assertRoutes("ubuntu-24.04", **{**event(), **by(actor, triggering), **LIGHT})
                self.assertRoutes("ubuntu-24.04", **{**event("push"), **by(actor, triggering), **LIGHT})

    def test_a_fork_pull_request_stays_hosted_even_for_a_listed_actor(self):
        self.assertRoutes("ubuntu-24.04", **{**event(head="someone/fork"), **by(OWNER), **LIGHT})
        self.assertRoutes("ubuntu-24.04", **{**event(head="someone/fork"), **by("someone"), **LIGHT})

    def test_an_empty_or_unbracketed_list_admits_nobody_without_an_error(self):
        # A bare JSON string would make contains() a substring test, so the value must be bracketed.
        for value in ("", "[]", "null", f'"{OWNER}"', f'"{OWNER}x"', f'["{OWNER}"', f' ["{OWNER}"]', OWNER,
                      f'{{"{OWNER}": 1}}', f'[["{OWNER}"]]', f'[{{"{OWNER}": true}}]', f'["{OWNER}","helper"]',
                      f'["{OWNER}" , "helper"]', f'["{OWNER}",  "helper"]'):
            with self.subTest(value=value):
                self.assertRoutes("ubuntu-24.04", **{**event(), **by(OWNER), **LIGHT,
                                                     "vars.MTG_CI_SELF_HOSTED_ACTORS": value})

    def test_a_non_string_member_never_admits_a_coerced_name(self):
        # Array contains() compares loosely: true == '1', null == '0', 100 == '1e2'. The rejoin check refuses
        # any list with a non-string member, so such a list admits nobody (GitHub's parser also reads [010]
        # as [8]; a number never survives the rejoin either way).
        for value, actor in ((f'["{OWNER}", true]', "1"), (f'["{OWNER}", null]', "0"), (f'["{OWNER}", 100]', "1e2"),
                             (f'["{OWNER}", 8]', "8"), (f'["{OWNER}", ["1"]]', "1")):
            with self.subTest(value=value):
                listed = {**LIGHT, "vars.MTG_CI_SELF_HOSTED_ACTORS": value}
                self.assertTrue(evaluate("contains(fromJSON(list), name)", list=value, name=actor) or "[" in value[2:])
                self.assertRoutes("ubuntu-24.04", **{**event(), **by(OWNER, actor), **listed})
                self.assertRoutes("ubuntu-24.04", **{**event(), **by(OWNER), **listed})

    def test_only_the_exact_list_form_admits(self):
        for value in (f'["{OWNER}"]', f'["{OWNER}", "helper"]', f'["helper", "{OWNER}"]', f'["{OWNER.upper()}"]'):
            with self.subTest(value=value):
                self.assertRoutes(DETECT_POOL, **{**event(), **by(OWNER), **LIGHT,
                                                  "vars.MTG_CI_SELF_HOSTED_ACTORS": value})

    def test_a_bracketed_invalid_list_fails_closed(self):
        # GitHub fails the job when fromJSON cannot parse: the job never reaches a self-hosted runner. A fork
        # pull request or an unset runner variable never parses the list, so stays hosted. (Any other event,
        # listed or not, parses it and fails closed.)
        for value in (f"[{OWNER}]", f'["{OWNER}" garbage]'):
            with self.subTest(value=value):
                bad = {**LIGHT, "vars.MTG_CI_SELF_HOSTED_ACTORS": value}
                for expression in self.light.values():
                    with self.assertRaises(ValueError):
                        evaluate(expression, **{**event(), **by(OWNER), **bad})
                self.assertRoutes("ubuntu-24.04", **{**event(head="someone/fork"), **by(OWNER), **bad})
                self.assertRoutes("ubuntu-24.04", **{**event(), **by(OWNER), **bad, "vars.MTG_CI_DETECT_RUNNER": ""})

    def test_other_routing_variables_do_not_move_the_light_jobs(self):
        self.assertRoutes("ubuntu-24.04", **{**event("push"), **by(OWNER), **EVERY_POOL})


class DetectStepTests(unittest.TestCase):
    def test_the_group_set_step_works_without_the_github_cli(self):
        block = job_block("detect-changes", "rust-quality")
        self.assertIn("if command -v gh > /dev/null 2>&1; then", block)
        self.assertIn("python3 tools/ci/pr_lookup.py open-pr-head", block)
        self.assertIn('python3 tools/ci/pr_lookup.py pr-run "$GITHUB_SHA"', block)
        self.assertEqual(block.count("gh api"), 1)


def job_block(name, following):
    text = WORKFLOW.read_text(encoding="utf-8")
    return text[text.index(f"\n  {name}:\n"):text.index(f"\n  {following}:\n")]


def shared_build_settings(block):
    """The profile and the features of each command in a job that compiles Rust: Cargo keeps builds apart by them."""
    found = []
    lines = "\n".join(line for line in block.splitlines() if not line.lstrip().startswith("#"))
    for line in lines.replace("\\\n", " ").splitlines():
        if not re.search(r"\bcargo |run_rust_\w+\.py ", line):
            continue
        words = shlex.shlex(line, posix=True, punctuation_chars=True)
        words.whitespace_split, words.commenters = True, ""
        command = []
        for word in [*words, ";"]:
            if word not in (";", "&&", "||", "|"):
                command.append(word)
                continue
            args, command = command[:command.index("--")] if "--" in command else command, []
            # The Eternal helper packages, runs and checks a prebuilt executable only.
            if "python/tools/run_rust_eternal_lib.py" in args:
                continue
            runner = any(re.search(r"run_rust_\w+\.py$", item) for item in args)
            after_cargo = args[args.index("cargo") + 1:] if "cargo" in args else []
            if not runner and not {"build", "test", "run", "check", "clippy", "bench", "rustc"} & set(after_cargo):
                continue
            features = {"--all-features", "--no-default-features"} & set(args)
            for at, item in enumerate(args):
                if item in ("--features", "-F"):
                    features.update(re.split(r"[ ,]+", args[at + 1]))
                elif re.match(r"--features=|-F.", item):
                    features.update(re.split(r"[ ,]+", re.sub(r"^(?:--features=|-F=?)", "", item)))
            # The runner scripts always pass --release.
            found.append(("release" if runner or "--release" in args else "dev", frozenset(features)))
    return found


def matrix_groups(block):
    listing = block[block.index("        group:\n"):]
    end = re.search(r"^        [a-z]|^    [a-z]", listing[len("        group:\n"):], re.MULTILINE)
    listing = listing[:len("        group:\n") + end.start()]
    return re.findall(r"^          - ([a-z0-9-]+)$", listing, re.MULTILINE)


# A use of an artifact action, quoted or not.
ARTIFACT_USE = re.compile(r"""uses:\s*["']?(actions/(?:upload|download)-artifact@[^\s"']+)""")
# Only Clippy remains in rust-test-groups. The library and integration suites have separate builds.
ETERNAL_GROUPS = {"eternal-clippy"}
ETERNAL_PARTS = 8
ETERNAL_JOBS = ("eternal-integration-build", "rust-eternal-integration-parts", "eternal-integration-inventory")
# The workspace library tests (the workspace-lib group of the matrix until 2026-11-24): each job and the job after it.
LIBRARY_JOBS = ("workspace-lib-build", "rust-workspace-lib-parts", "workspace-lib-inventory")
LINUX_LIBRARY_JOBS = tuple(job + "-linux" for job in LIBRARY_JOBS)
LIBRARY_BLOCKS = tuple(zip(LIBRARY_JOBS, LIBRARY_JOBS[1:] + (LINUX_LIBRARY_JOBS[0],)))
LINUX_LIBRARY_BLOCKS = tuple(zip(LINUX_LIBRARY_JOBS, LINUX_LIBRARY_JOBS[1:] + ("python-env-build",)))


# The steps of rust-limited-groups that also run in the groups without the servers. A step belongs here only if it
# needs no server and builds none. (On a self-hosted runner, which gets no shared build, the validation steps
# compile the library's tests themselves.)
WITHOUT_SERVERS = {
    "Use Git Bash for bash steps on Windows", "Point Windows TEMP and TMP at runner.temp",
    "Point hosted Windows TEMP and TMP at a local fixed NTFS folder", "Check out repository",
    "Add swap space for Limited-only default-library builds", "Guard the hosted Linux runner's memory",
    "Prepare the self-hosted runner", "Give the Windows compiler a faster heap",
    "Install pinned Rust in a fresh toolchain directory", "Set up Python for grouped Rust filters",
    "Use the runner's persistent target directory", "Cache cargo registry", "Download the shared Limited build",
    "Unpack the shared Limited build as current output", "Check that a London session snapshot restores",
    "Report generated Limited catalog", "Retain generated Limited catalog source",
    "Validate Limited library families and catalog separation", "Check the bridge lockstep copy in the Limited build",
    "Validate new FDN family cores and owned consumers", "Check Limited rules-vector trigger context and event classes",
    "Check staged trigger order Rust to Python parity", "Validate complete current mixed model and Human subtrees",
    "Validate Drakuseth attack and retain its actual event sample", "Retain actual Drakuseth event sample",
    "Download the default-feature library case list", "Validate every other Limited-only library case",
    "Validate the shared library cases under Limited", "Report the hosted Linux runner's memory use"}
STARTS_SERVERS = re.compile(r"\bcargo(?:\.exe)?\s+(?!\s|>|--version\b|metadata\b)|/release\b(?!/build/)|\bkernel_limited_| --bin | --test "
                            r"| --example |run_rust_integration_tests")


# One link of a plain condition: always(), !cancelled(), or a name compared with a word.
LINK = re.compile(r"!?\w+\(\)|[\w.]+ [!=]= '[\w.-]+'")


def servers_missing(step, groups):
    """What is wrong with a step, given the groups that have the servers, or None. Its condition can require one of
    them: plain links joined by && on one line, one of them matrix.group == '...'. Otherwise it must do without
    servers."""
    condition = re.search(r"^(?:        )?if: (?:\$\{\{ )?(.+?)(?: \}\})?$(?!\s*\n {9})", step, re.MULTILINE)
    links = condition[1].split(" && ") if condition else []
    if all(map(LINK.fullmatch, links)) and {f"matrix.group == '{group}'" for group in groups} & set(links):
        return None
    name = re.search(r"^(?:        )?name: (.+)$", step, re.MULTILINE)
    if not name or name[1] not in WITHOUT_SERVERS:
        return "runs in groups without the servers and is not in WITHOUT_SERVERS"
    if STARTS_SERVERS.search(re.sub(r"^(?:\s*#|(?:        )?name: ).*$", "", step, flags=re.MULTILINE)):
        return "is in WITHOUT_SERVERS and starts a server or a build"
    return None


class MatrixTests(unittest.TestCase):
    def test_fixture_features_are_in_ci(self):
        import tomllib

        manifest = tomllib.loads((WORKFLOW.parents[2] / "mtg-kernel/Cargo.toml").read_text(encoding="utf-8"))
        fixtures = {name for name in manifest["features"] if name.endswith("-fixtures")}
        # Count literal build and test arguments, never comments, step names or lint alone.
        build = re.compile(r"\s*(?:run: )?(?:cargo (?:build|test)|python3? python/tools/run_rust_\w+\.py) ")
        workflow = WORKFLOW.read_text(encoding="utf-8").replace("\\\n", " ")
        commands = "\n".join(line.partition("#")[0] for line in workflow.splitlines() if build.match(line))
        covered = {feature for _, features in shared_build_settings(commands) for feature in features}
        self.assertEqual(fixtures - covered, {
            # The successor catalog changes the frozen Eternal layout. Its separate
            # validation commands are documented in data/eternal_v1/README.md.
            "eternal-anonymous-copy-fixtures",
        })

    def test_a_pull_request_and_its_windows_complement_cover_every_group_once(self):
        block = job_block("rust-test-groups", "limited-build")
        groups = matrix_groups(block)
        exclude = block[block.index("        exclude:"):].splitlines()[0]
        pull_request, complement, full = (json.loads(part) for part in re.findall(r"'(\[.*?\])'", exclude))
        # Popular is Linux-only, even on main and in Windows-only dispatches.
        def excluded(rows):
            return {row["group"] for row in rows if row["os"] == "windows-2025"}

        self.assertEqual(len(groups), len(set(groups)))
        linux_only = {"popular", "popular-clippy"}
        self.assertLessEqual(linux_only, set(groups))
        self.assertEqual(excluded(full), linux_only)
        pull_request, complement = excluded(pull_request), excluded(complement)
        self.assertEqual(pull_request | complement, set(groups))
        self.assertEqual(pull_request & complement, linux_only)
        # Windows runs the Eternal catalog on main and in the complement, never in a pull request's own run.
        self.assertEqual({group for group in groups if group.startswith("eternal")}, ETERNAL_GROUPS)
        self.assertLessEqual(ETERNAL_GROUPS, pull_request)
        # Pull requests keep both native Store parts on Windows.
        self.assertLessEqual({"native-store", "native-store-1"}, complement)

    def test_native_store_1_runs_on_windows_only(self):
        # Every exclude list of a set with Linux jobs (pr and full) drops the Linux native-store-1; the
        # Windows-only sets have no Linux job to drop.
        block = job_block("rust-test-groups", "limited-build")
        exclude = block[block.index("        exclude:"):].splitlines()[0]
        pull_request, complement, full = (json.loads(part) for part in re.findall(r"'(\[.*?\])'", exclude))
        linux = {"os": "ubuntu-24.04", "group": "native-store-1"}
        self.assertIn(linux, pull_request)
        self.assertIn(linux, full)
        self.assertEqual([entry for entry in pull_request + complement + full if entry["os"] == "ubuntu-24.04"],
                         [linux, linux])

    def test_every_shard_of_a_sharded_step_has_its_own_matrix_group(self):
        # A shard count larger than the parts in the matrix would leave a shard's tests in no job, and a
        # smaller one would fail the extra parts. Parts are named <group>, <group>-1, ..., <group>-(n-1).
        limited = job_block("rust-limited-groups", "rust-tests")
        eternal = job_block("rust-eternal-integration-parts", "eternal-integration-inventory")
        cases = [(limited, "limited-only", "--limited-only-workflow"),
                 (limited, "limited-shared", "--limited-shared-workflow"),
                 (limited, "limited-model", "current_mixed_policy_v1::"),
                 (eternal, "eternal-integration", "--executed-list")]  # Workspace counts checked per OS below.
        for block, family, marker in cases:
            with self.subTest(family=family):
                (line,) = [line for line in block.splitlines() if marker in line and "--shard-count" in line]
                count = int(re.search(r"--shard-count (\d+)", line).group(1))
                parts = [group for group in matrix_groups(block) if group == family or group.startswith(family + "-")]
                self.assertEqual(parts, [family] + [f"{family}-{index}" for index in range(1, count)])

    def test_each_native_store_command_runs_once_on_each_system(self):
        block = job_block("rust-test-groups", "limited-build")
        steps = [step for step in block.split("\n      - name: ") if "native-training-store-v2-production --" in step]
        library, stub = (next(step for step in steps if command in step)
                         for command in ("--lib native_store_production_capture_v2::",
                                         "--test native_cli_platform_stub_v2"))
        self.assertIn("if: matrix.group == 'native-store'\n", library)
        # Windows runs the stub in native-store-1; Linux, which has no native-store-1, in native-store.
        self.assertIn("if: matrix.group == 'native-store-1' || (matrix.group == 'native-store' && runner.os == 'Linux')",
                      stub)

    def test_limited_store_compiles_its_library_once(self):
        # As two Cargo calls, hosted Windows compiled the whole library twice and the job passed its two-hour limit.
        block = job_block("rust-test-groups", "limited-build")
        steps = [step for step in block.split("\n      - name: ") if "if: matrix.group == 'limited-store'\n" in step]
        calls = [line for step in steps for line in step.splitlines()
                 if re.search(r"\bcargo |run_rust_\w+\.py ", line)]
        self.assertEqual(len(calls), 1, "limited-store must run all its filters in one Cargo call")
        for test_filter in ("prior_fdn_batch", "ordinary_departure_retains_color_proof",
                            "actual_grant_source_still_requires_successor"):
            self.assertIn(test_filter, calls[0].split())

    def test_eternal_clippy_runs_once_in_order(self):
        block = job_block("rust-test-groups", "limited-build")
        (step,) = [step for step in block.split("\n      - name: ") if "cargo clippy" in step and "eternal-fixtures" in step]
        self.assertIn("        if: matrix.group == 'eternal-clippy'\n", step)
        commands = ["cargo clippy --release --locked -p mtg-kernel --lib --features eternal-fixtures -- -D warnings",
                    "cargo clippy --release --locked -p mtg-kernel --all-targets --features "
                    "eternal-fixtures,m5-driver-fixtures -- -D warnings"]
        script = step.split("        run: |\n", 1)[1].splitlines()
        self.assertEqual([line.strip() for line in script if line.strip() and not line.strip().startswith("#")],
                         ['if [ "$RUNNER_OS" = Linux ] && [ "$RUNNER_ENVIRONMENT" = github-hosted ]; then',
                          "export CARGO_BUILD_JOBS=2", "fi", *commands])
        for command in commands:
            self.assertEqual(WORKFLOW.read_text(encoding="utf-8").count(command), 1)

    def test_popular_lint_and_both_guarded_test_targets_run_in_their_groups(self):
        steps = job_block("rust-test-groups", "limited-build").split("\n      - name: ")
        (lint,) = [step for step in steps if "if: matrix.group == 'popular-clippy'\n" in step]
        (tests,) = [step for step in steps if "if: matrix.group == 'popular'\n" in step]
        self.assertIn('CARGO_BUILD_JOBS: "1"', lint)
        popular = "popular-202612-fixtures"
        with_driver = f"{popular},m5-driver-fixtures"
        self.assertEqual([line.strip() for line in lint.splitlines() if "cargo clippy" in line], [
            f"cargo clippy --release --locked -p mtg-kernel --lib --features {popular} -- -D warnings",
            f"cargo clippy --release --locked -p mtg-kernel --all-targets --features {with_driver} -- -D warnings",
        ])
        prefix = f"python python/tools/run_rust_lib_filters.py --features {with_driver} "
        library, integration = [line.strip() for line in tests.replace("\\\n", " ").splitlines()
                                if "run_rust_lib_filters.py" in line]
        self.assertTrue(library.startswith(prefix + "--lib "))
        self.assertTrue(integration.startswith(prefix + "--test eternal_integration "))
        for call in (library, integration):
            self.assertIn("popular_", call.split())
        self.assertIn("eternal_registry_follows_the_pauper_and_standard_ids", integration.split())

    def test_popular_and_the_split_eternal_groups_are_required(self):
        gate = job_block("rust-tests", "eternal-lib-build")
        report = WORKFLOW.read_text(encoding="utf-8").split("\n  post-merge-report:\n", 1)[1]
        for group, job, following in (("popular", "rust-test-groups", "limited-build"),
                                      ("popular-clippy", "rust-test-groups", "limited-build"),
                                      ("eternal-clippy", "rust-test-groups", "limited-build"),
                                      ("eternal-examples", "rust-eternal-integration-parts", "eternal-integration-inventory")):
            with self.subTest(group=group):
                block = job_block(job, following)
                self.assertEqual(matrix_groups(block).count(group), 1)
                self.assertIn("      fail-fast: false\n", block)
                for aggregate in (gate, report):
                    self.assertIn(job, re.search(r"^    needs: \[(.+)\]$", aggregate, re.MULTILINE)[1].split(", "))
                self.assertIn(f'test "${{{{ needs.{job}.result }}}}" = success', gate)

    def test_the_eternal_catalog_runs_each_integration_suite_once(self):
        def calls(block, suite):
            return [line.strip() for line in block.splitlines()
                    if f"run_rust_integration_tests.py {suite} --features eternal-fixtures" in line]

        # No longer a step of the group matrix.
        self.assertEqual(calls(job_block("rust-test-groups", "limited-build"), "eternal_integration"), [])
        self.assertEqual(calls(job_block("rust-test-groups", "limited-build"), "standard_integration"), [])
        build = job_block("eternal-integration-build", "rust-eternal-integration-parts")
        parts = job_block("rust-eternal-integration-parts", "eternal-integration-inventory")
        inventory = job_block("eternal-integration-inventory", "workspace-lib-build")
        # The build job compiles the Eternal suite, lists its tests and runs none. The parts start when it
        # ends, so it runs nothing else.
        (listing,) = calls(build, "eternal_integration")
        self.assertTrue(listing.endswith("--list-only eternal-integration-tests.json"))
        self.assertEqual(calls(build, "standard_integration"), [])
        # Each job of the parts matrix checks the build was reused (no test run, Cargo's lines without
        # color). Only the eight shards run part of the suite and record the names they executed.
        steps = {step.split("\n", 1)[0]: step for step in parts.split("\n      - name: ")[1:]}
        check, run = calls(parts, "eternal_integration")
        self.assertTrue(check.startswith("CARGO_TERM_COLOR=never python "))
        self.assertTrue(check.endswith("--no-run 2>&1 | tee eternal-integration-build.log"))
        self.assertNotIn("        if:", steps["Check that Cargo reuses the shared build"])
        self.assertTrue(run.endswith(
            f'--shard-index "$part" --shard-count {ETERNAL_PARTS} --executed-list eternal-integration-executed.json'))
        for name in ("Run this part of the Eternal integration suite", "Upload the names of the tests this part executed"):
            condition = re.search(r"^        if: (.+)$", steps[name], re.MULTILINE)[1]
            self.assertEqual([group for group in matrix_groups(parts) if evaluate(condition, **{"matrix.group": group})],
                             matrix_groups(parts)[:ETERNAL_PARTS])
        (standard,) = calls(parts, "standard_integration")
        self.assertNotIn("--shard", standard)
        self.assertIn(standard, steps["Run the Standard integration suite on the eternal catalog"])
        self.assertIn("        if: matrix.group == 'eternal-standard'\n",
                      steps["Run the Standard integration suite on the eternal catalog"])
        self.assertEqual(matrix_groups(parts),
                         ["eternal-integration"] + [f"eternal-integration-{index}" for index in range(1, ETERNAL_PARTS)]
                         + ["eternal-standard", "eternal-examples"])
        # A part without a downloadable build compiles the suite itself instead of failing.
        self.assertIn("        continue-on-error: true\n", steps["Download the shared Eternal integration build"])
        unpack = steps["Unpack the shared Eternal integration build as current output"]
        self.assertIn('if [ -z "$archive" ]; then', unpack)
        # The build names its commit, and a part stamps the files as current only for its own checkout.
        self.assertIn("git rev-parse HEAD > target/release/mtg-ci-build-commit\n          tar -cf - ", build)
        check = unpack.index('if [ "$built" != "$(git rev-parse HEAD)" ]; then')
        self.assertLess(unpack.index('"$archive" | tar -xf - -C target'), check)
        self.assertLess(check, unpack.index("rm -rf -- target\n            exit 0"))
        self.assertLess(unpack.index("rm -rf -- target\n            exit 0"), unpack.index("find target -exec touch"))
        # The inventory job compares the build job's list with every part's executed names.
        self.assertIn(f"check_rust_integration_parts.py --listed eternal-integration-lists "
                      f"--parts eternal-integration-parts --count {ETERNAL_PARTS}", inventory)
        self.assertIn("name: eternal-integration-list-${{ matrix.os }}-${{ github.run_attempt }}", build)
        self.assertIn("pattern: eternal-integration-list-${{ matrix.os }}-*", inventory)
        self.assertIn("name: eternal-integration-executed-${{ matrix.os }}-${{ matrix.group }}-${{ github.run_attempt }}",
                      parts)
        self.assertIn("pattern: eternal-integration-executed-${{ matrix.os }}-*", inventory)
        self.assertIn("name: eternal-integration-build-${{ matrix.os }}-${{ github.run_attempt }}", build)
        self.assertIn("pattern: eternal-integration-build-${{ matrix.os }}-*", parts)

    def test_eternal_library_uses_the_integration_systems_and_gates_the_merge(self):
        jobs = ("eternal-lib-build", "rust-eternal-lib-parts", "rust-eternal-lib-rest", "eternal-lib-inventory")
        build, parts, rest, inventory = [job_block(job, following) for job, following in
                                         zip(jobs, jobs[1:] + ("eternal-integration-build",))]
        integration = job_block("eternal-integration-build", "rust-eternal-integration-parts")
        for key in ("    if:", "        os:"):
            expected = next(line for line in integration.splitlines() if line.startswith(key))
            for block in (build, parts, rest, inventory):
                self.assertIn(expected, block)
        self.assertEqual(matrix_groups(parts), ["eternal", "eternal-cube"])
        self.assertEqual(matrix_groups(rest), ["eternal-rest"])
        self.assertIn("steps: &eternal-steps", parts)
        self.assertIn("steps: *eternal-steps", rest)
        self.assertNotIn("        exclude:", parts)
        self.assertIn("Use the newest build of this commit\n        id: eternal_binary", parts)
        self.assertIn("mv executed.txt extra.txt", parts)
        self.assertLess(parts.index("mv executed.txt extra.txt"), parts.index("Check infoset exports"))
        self.assertIn("Check infoset exports with the Eternal catalog\n"
                      "        if: ${{ !cancelled() && steps.eternal_binary.outcome == 'success' && "
                      "matrix.group == 'eternal-rest' && runner.os == 'Linux' }}", parts)
        # The parity check reads files that only the catalog step of its own job writes.
        (parity,) = [step for step in parts.split("\n      - name: ") if "test_features_v12.RustParityTests" in step]
        (catalog,) = [step for step in parts.split("\n      - name: ") if "issue1342_ issue567_ " in step]
        self.assertIn("        if: matrix.group == 'eternal' && runner.os == 'Linux'\n", parity)
        self.assertIn("        if: matrix.group == 'eternal'\n", catalog)
        read = set(re.findall(r'_OUT="\$PWD/(\S+)"', parity)) - {"flat-v9-cube-parity.json"}
        self.assertEqual(len(read), 4)
        self.assertLessEqual(read, set(re.findall(r'_OUT="\$PWD/(\S+)"', catalog)))
        self.assertLess(parts.index(catalog), parts.index(parity))
        (cube,) = [step for step in parts.split("\n      - name: ") if " cube_training_driver_v1::" in step]
        self.assertIn("        if: matrix.group == 'eternal-cube'\n", cube)
        # The inventory misses a filter dropped here: eternal-rest takes over what no step names, but not the cases
        # that the default library also runs, there with another card catalog.
        self.assertEqual(re.findall(r"^            (\S+)(?: \\)?$", cube, re.MULTILINE), [
            "human_bo3_v1::visible::cube::", "cube_pilot_adapter_v1::", "cube_d9_collector_tests::",
            "cube_training_driver_v1::", "cube_read_plan_v1::m5_tests::", "cube_read_plan_v1::m5_a2_api_tests::",
            "cube_read_plan_v1::m5_a3_api_tests::", "cube_read_plan_v1::m5_a3_tests::", "cube_client_session_tests::"])
        self.assertIn("            executed.txt\n            extra.txt\n            other.json", parts)
        self.assertIn("The Eternal test archive is missing or expired. Re-run all jobs.", parts)
        self.assertIn("needs: [detect-changes, eternal-lib-build]", parts)
        self.assertIn("needs: [detect-changes, eternal-lib-build, limited-build]", rest)
        self.assertIn("needs: [detect-changes, eternal-lib-build, rust-eternal-lib-parts, rust-eternal-lib-rest]", inventory)
        self.assertEqual(build.count("cargo test --release --locked -p mtg-kernel --features eternal-fixtures --lib"), 1)
        self.assertNotIn("cargo test ", parts)
        self.assertIn("MTG_CI_ETERNAL_BINARY=", parts)
        self.assertEqual(build.count("scope: tests-eternal\n"), 2)
        gate = job_block("rust-tests", "eternal-lib-build")
        report = WORKFLOW.read_text(encoding="utf-8").split("\n  post-merge-report:\n")[1]
        for job in jobs:
            for block in (gate, report):
                self.assertIn(job, re.search(r"^    needs: \[(.+)\]$", block, re.MULTILINE)[1].split(", "))
            self.assertIn(f'test "${{{{ needs.{job}.result }}}}" = success', gate)

    def test_shared_build_settings_read_every_spelling(self):
        # Quoted lists, repeated and short flags, continued lines and a second command on a line all count.
        for text in ('cargo test --release --features "a b" --lib',
                     "cargo --locked build --release -F a -F b --bin x",
                     "cargo --config x=1 test --release --features a,b",
                     "true && cargo test --release --features=a,b \\\n  --lib filter::name",
                     "cargo run --release -Fa,b 2>&1 | tee log",
                     "python python/tools/run_rust_lib_filters.py --features 'a, b' Upper::case"):
            with self.subTest(text=text):
                self.assertEqual(shared_build_settings(f"  run: |\n    {text}\n"), [("release", {"a", "b"})])
        # What differs from a shared build must read as different.
        for text, profile, features in (('cargo test --release --features "a b c"', "release", {"a", "b", "c"}),
                                        ("cargo test --features a,b", "dev", {"a", "b"}),
                                        ("cargo build --release", "release", set()),
                                        ("cargo build --release --all-features", "release", {"--all-features"}),
                                        ("cargo clippy --release --features a", "release", {"a"})):
            with self.subTest(text=text):
                self.assertEqual(shared_build_settings(text), [(profile, features)])
        for text in ("# cargo test --features z", "if command -v cargo >/dev/null; then", "- name: Cache cargo registry",
                     "cargo fetch --locked"):
            with self.subTest(text=text):
                self.assertEqual(shared_build_settings(text), [])

    def test_shared_builds_and_their_shards_use_the_same_release_lto(self):
        # A different setting makes Cargo rebuild the downloaded output. The job setting also
        # applies when a self-hosted runner builds its own copy, including on Linux arm64.
        def lto(block, system, group="", part=""):
            self.assertNotIn("CARGO_PROFILE_RELEASE_LTO", block.split("\n    steps:", 1)[1])
            (value,) = re.findall(r"^      CARGO_PROFILE_RELEASE_LTO: (.+)$", block, re.MULTILINE)
            if value.startswith("${{"):
                return evaluate(value[3:-2], **{"matrix.os": system, "matrix.group": group, "matrix.part": part})
            return json.loads(value)

        self.assertIn('\n  CARGO_PROFILE_RELEASE_LTO: "off"\n', WORKFLOW.read_text(encoding="utf-8"))
        for system in ("ubuntu-24.04", "windows-2025"):
            for build, users, after in (
                    ("limited-build", "rust-limited-groups", "rust-tests"),
                    ("eternal-lib-build", "rust-eternal-lib-parts", "rust-eternal-lib-rest"),
                    ETERNAL_JOBS, LINUX_LIBRARY_JOBS if system == "ubuntu-24.04" else LIBRARY_JOBS):
                builder = job_block(build, users)
                shards = job_block(users, after)
                # Both Limited archives go into target. Only default-list sends JSON alone.
                parts = ("tests", "binaries") if build == "limited-build" else ("",)
                for part in parts:
                    shared = lto(builder, system, part=part)
                    for group in matrix_groups(shards):
                        with self.subTest(system=system, build=build, part=part, group=group):
                            self.assertEqual(lto(shards, system, group), shared)
                    self.assertEqual(shared, "false" if build == LINUX_LIBRARY_JOBS[0] else "off")
            self.assertEqual(lto(job_block("rust-eternal-lib-rest", "eternal-lib-inventory"), system), "off")
            limited = job_block("limited-build", "rust-limited-groups")
            self.assertEqual(lto(limited, system, part="default-list"), "off")
            groups = job_block("rust-test-groups", "limited-build")
            for group in matrix_groups(groups):
                self.assertEqual(lto(groups, system, group), "off")
        # The trainer shards restore the Linux workspace library's build cache, and its key includes the setting.
        trainer = job_block("trainer-tests", "python-tools-tests")
        self.assertIn("scope: tests-workspace-lib", trainer)
        self.assertEqual(lto(trainer, "ubuntu-24.04"), lto(job_block(*LINUX_LIBRARY_JOBS[:2]), "ubuntu-24.04"))

    def test_jobs_on_a_shared_build_use_its_features(self):
        # Other features or another profile make Cargo compile the whole library again. The job still passes, only
        # later, so nothing else reports it: from 2026-12-05 to 2026-12-21 the Standard suite's step took 20 to 30
        # minutes instead of about 5.
        for build, users, after in (
                ("eternal-integration-build", "rust-eternal-integration-parts", "eternal-integration-inventory"),
                ("eternal-lib-build", "rust-eternal-lib-parts", "rust-eternal-lib-rest"),
                ("limited-build", "rust-limited-groups", "rust-tests")):
            with self.subTest(build=build):
                # The default-feature case list is compiled in a part of its own, which shares only the list.
                building = "\n".join(line for line in job_block(build, users).splitlines()
                                     if "--write-default-library-list" not in line)
                (shared,) = set(shared_build_settings(building))
                used = shared_build_settings(job_block(users, after))
                self.assertGreaterEqual(len(used), 5)
                self.assertEqual(set(used), {shared})

    def assert_cube_filters(self, filters, names, expected):
        # Count each substring match before the runner takes the union.
        selected = []
        for selector in filters:
            matches = [name for name in names if selector in name]
            self.assertTrue(selector and matches, f"No test matches {selector!r}")
            selected.extend(matches)
        self.assertCountEqual(selected, expected)

    def test_cube_filters_reject_missing_overlapping_empty_and_wrong_matches(self):
        expected = ["derive_seed_matches_the_python_port", "pod_game_seats_match_the_python_port"]
        names = [*expected, "a15_frozen_episode_replay_matches_runner"]
        for filters in (["derive_seed"], ["python_port", "derive_seed"], ["python_port", "typo"],
                        ["derive_seed", "a15_frozen"], ["python_port", "a15_frozen"]):
            with self.subTest(filters=filters), self.assertRaises(AssertionError):
                self.assert_cube_filters(filters, names, expected)

    def test_the_cube_examples_run_once_on_the_shared_build(self):
        # #1155: run every launcher test with the example's required features.
        import tomllib

        root = WORKFLOW.parents[2]
        manifest = tomllib.loads((root / "mtg-kernel" / "Cargo.toml").read_text(encoding="utf-8"))
        (example,) = [entry for entry in manifest["example"] if entry["name"] == "cube_training_launcher_v1"]
        (panel,) = [entry for entry in manifest["example"] if entry["name"] == "cube_t13_panel_v1"]
        source = (root / "mtg-kernel" / "examples" / "cube_training_launcher_v1.rs").read_text(encoding="utf-8")
        self.assertIn('#[path = "cube_training_launcher/tests.rs"]\nmod tests;', source)
        tests = (root / "mtg-kernel" / "examples" / "cube_training_launcher" / "tests.rs").read_text(encoding="utf-8")
        self.assertIn("#[test]", tests)

        parts = job_block("rust-eternal-integration-parts", "eternal-integration-inventory")
        steps = {step.split("\n", 1)[0]: step for step in parts.split("\n      - name: ")[1:]}
        (step,) = [body for body in steps.values() if "--example cube_training_launcher_v1" in body]
        self.assertIn("        if: matrix.group == 'eternal-examples'\n", step)
        prefix = "cargo test --release --locked -p mtg-kernel --features eternal-fixtures,m5-driver-fixtures --example "
        command = prefix + "cube_training_launcher_v1"
        # #1342: the tests of the panel's supervisor exist only in this example.
        supervisor = prefix + "cube_t13_panel_v1"
        # All commands must run outside the Linux-only limit, including on Windows.
        script = step.split("        run: |\n", 1)[1].replace("\\\n", " ")
        lines = [line.strip() for line in script.splitlines() if line.strip()]
        before_filters = ['if [ "$RUNNER_OS" = Linux ]; then', "export CARGO_BUILD_JOBS=4", "fi", command, supervisor]
        self.assertEqual(lines[:len(before_filters)], before_filters)
        census, seeds = lines[len(before_filters):]
        workflow = WORKFLOW.read_text(encoding="utf-8").replace("\\\n", " ")
        for example_command in (command, supervisor):
            self.assertEqual(workflow.count(example_command), 1)

        def filters(line, kind, target):
            args = shlex.split(line)
            prefix = ["python", "python/tools/run_rust_lib_filters.py", "--features",
                      "eternal-fixtures,m5-driver-fixtures", kind, target]
            self.assertEqual(args[:len(prefix)], prefix)
            self.assertEqual(len(re.findall(rf"{kind}(?:\s+|=){target}\b", workflow)), 1, target)
            return args[len(prefix):]

        census_filters = filters(census, "--example", "cube_b_census_v1")
        seed_filters = filters(seeds, "--test", "cube_read_seed_goldens_v1")
        self.assertIn("issue1342_", census_filters)

        # The seed target also contains the frozen A1.5 replay. The census example includes
        # a second test module, so even "tests::" would overlap the issue1342_ filter.
        def rust_tests(path, module=""):
            source = (root / "mtg-kernel" / path).read_text(encoding="utf-8")
            return [module + name for name in re.findall(r"^\s*#\[test\]\s+fn\s+(\w+)", source, re.MULTILINE)]

        seed_names = rust_tests("tests/cube_read_seed_goldens_v1.rs")
        self.assertIn("a15_frozen_episode_replay_matches_runner", seed_names)
        self.assert_cube_filters(seed_filters, seed_names, [
            "splitmix64_matches_the_published_vector",
            "derive_seed_matches_the_python_port",
            "pod_game_seats_match_the_python_port",
            "build_seeds_match_the_python_port",
        ])
        local = rust_tests("examples/cube_b_census_v1.rs", "tests::")
        included = rust_tests("examples/cube_b_census_v1/dealt_hand_tests.rs", "dealt_hand_tests::")
        existing = [name for name in included if "issue1342_" in name]
        self.assertEqual(len(existing), 6)
        self.assert_cube_filters(census_filters, local + included, [
            *existing,
            "tests::drafted_and_dealt_stack_caps_are_recorded_and_checked",
            "tests::heartbeat_preserves_drafted_and_dealt_output_bytes",
            "tests::decision_progress_resets_the_watchdog",
            "tests::heartbeat_file_keeps_a_slow_worker_alive_until_its_decisions_stop",
        ])

        features = command.split("--features ", 1)[1].split()[0].split(",")
        for entry in (example, panel):
            self.assertLessEqual(set(entry["required-features"]), set(features))
        # It follows the step that checks the shared build was reused, so it links that build's plain library.
        names = list(steps)
        self.assertLess(names.index("Check that Cargo reuses the shared build"),
                        names.index(step.splitlines()[0]))

    def test_python_comes_from_the_image_where_it_only_drives_cargo(self):
        # Installing the exact version took 32 to 88 seconds in every Windows job. Python tests keep it: the two
        # Python jobs, the one Rust group that runs some, and those run by uv, which reads .python-version itself.
        root = WORKFLOW.parents[2]
        minor = ".".join((root / ".python-version").read_text(encoding="utf-8").strip().split(".")[:2])
        text = WORKFLOW.read_text(encoding="utf-8")
        found = {}
        for block in re.split(r"^(?=  [a-z][a-z0-9-]*:\n)", text.split("\njobs:\n", 1)[1], flags=re.MULTILINE):
            for settings in re.findall(r"uses: actions/setup-python@\S+ # v6\n {8}with:\n((?: {10}.+\n)+)", block):
                found[block.split(":", 1)[0].strip()] = [line.strip() for line in settings.splitlines()]
        self.assertEqual(text.count("uses: actions/setup-python@"), len(found))
        exact = sorted(job for job, settings in found.items() if settings == ["python-version-file: .python-version"])
        self.assertEqual(exact, ["python-tests", "python-tools-tests"])
        version, file = found.pop("rust-test-groups")
        self.assertEqual([settings for job, settings in found.items() if job not in exact and
                          settings != [f"python-version: '{minor}'"]], [])
        version = re.fullmatch(r"python-version: \$\{\{ (.+) \}\}", version)[1]
        file = re.fullmatch(r"python-version-file: \$\{\{ (.+) \}\}", file)[1]
        groups = matrix_groups(job_block("rust-test-groups", "limited-build"))
        self.assertIn("saved-input", groups)
        for group in groups:
            with self.subTest(group=group):
                self.assertEqual([evaluate(setting, **{"matrix.group": group}) for setting in (version, file)],
                                 ["", ".python-version"] if group == "saved-input" else [minor, ""])
        plain = [step for step in re.split(r"\n      - (?:name|uses): ", text)
                 if re.search(r"^ +(?:run: )?python3? -m (?:unittest|pytest)", step, re.MULTILINE)]
        self.assertEqual([step.split("\n", 1)[0] for step in plain],
                         ["Check fixture coverage in CI", "Saved input, checkpoint and S learner diagnostic guards"])
        self.assertIn("        if: matrix.group == 'saved-input'\n", plain[1])

    def test_artifact_actions_are_pinned_by_commit(self):
        # Every workflow and composite action, either file suffix, quoted or not.
        files = [path for suffix in ("*.yml", "*.yaml") for path in WORKFLOW.parent.parent.rglob(suffix)]
        self.assertIn(WORKFLOW, files)
        self.assertTrue(any(path.parent.parent.name == "actions" for path in files))
        uses = 0
        for workflow in sorted(files):
            for use in ARTIFACT_USE.findall(workflow.read_text(encoding="utf-8")):
                uses += 1
                with self.subTest(workflow=workflow.name, use=use):
                    self.assertRegex(use, r"@[0-9a-f]{40}$")
        self.assertGreater(uses, 10)

    def test_the_pin_check_sees_quoted_and_unquoted_uses(self):
        text = ('        uses: actions/upload-artifact@v4\n'
                '      - uses: "actions/download-artifact@v4"\n'
                "        uses:   'actions/upload-artifact@main'  # note\n")
        self.assertEqual(ARTIFACT_USE.findall(text), ["actions/upload-artifact@v4", "actions/download-artifact@v4",
                                                      "actions/upload-artifact@main"])

    @unittest.skipUnless(STEP_TOOLS, "runs the step's own bash on Linux")
    def test_a_part_trusts_only_a_build_of_its_own_commit(self):
        # The unpack step itself, run on three archives: a build of this checkout's commit is stamped as
        # current; a build of another commit, or one that names no commit, is thrown away with a warning.
        # The same step of the workspace library parts, with its own names.
        suites = [(job_block("rust-eternal-integration-parts", "eternal-integration-inventory"), "Eternal integration",
                   "eternal-integration"),
                  (job_block("rust-workspace-lib-parts", "workspace-lib-inventory"), "workspace library",
                   "workspace-lib")]
        for parts, title, name in suites:
            with self.subTest(suite=name):
                self.check_unpack_step(parts, title, name)

    def check_unpack_step(self, parts, title, name):
        step = next(step for step in parts.split("\n      - name: ")
                    if step.startswith(f"Unpack the shared {title} build as current output"))
        script = textwrap.dedent(step.split("        run: |\n", 1)[1])
        self.assertNotIn("${{", script)
        own = "1" * 40
        for marker, kept in ((own, True), ("2" * 40, False), (None, False)):
            with self.subTest(marker=marker), tempfile.TemporaryDirectory() as directory:
                root = Path(directory)
                (root / "bin").mkdir()
                (root / "bin" / "git").write_text(f"#!/bin/sh\necho {own}\n", encoding="utf-8")
                (root / "bin" / "git").chmod(0o755)
                built = root / "built" / "release"
                built.mkdir(parents=True)
                (built / "binary").write_text("x", encoding="utf-8")
                os.utime(built / "binary", (1, 1))
                if marker:
                    (built / "mtg-ci-build-commit").write_text(marker + "\n", encoding="utf-8")
                staging = root / "temp" / f"shared-{name}-build" / f"{name}-build-ubuntu-24.04-1"
                staging.mkdir(parents=True)
                archive = staging / f"{name}.tar"
                subprocess.run(["tar", "-cf", str(archive), "-C", str(root / "built"), "release"], check=True)
                if f"/{name}.tar.zst" in script:
                    subprocess.run(["zstd", "-q", "--rm", "--long=31", str(archive)], check=True)
                work = root / "work"
                work.mkdir()
                environment = {**os.environ, "PATH": f"{root / 'bin'}{os.pathsep}{os.environ['PATH']}",
                               "RUNNER_TEMP": str(root / "temp"), "RUNNER_OS": "Linux"}
                result = subprocess.run(["bash", "-eo", "pipefail", "-c", script], cwd=work, env=environment,
                                        capture_output=True, text=True)
                self.assertEqual(result.returncode, 0, result.stderr)
                if kept:
                    self.assertNotIn("::warning::", result.stdout)
                    # Stamped after the checkout: no longer the archive's old time.
                    self.assertGreater((work / "target" / "release" / "binary").stat().st_mtime, 1_000_000)
                else:
                    self.assertIn(f"::warning::The shared {title} build is of commit", result.stdout)
                    self.assertFalse((work / "target").exists())

    def test_the_two_large_builds_are_packed_with_the_window_they_are_unpacked_with(self):
        # zstd refuses an archive whose window is larger than the one it was told to allow.
        packages = [(job_block("limited-build", "rust-limited-groups"), job_block("rust-limited-groups", "rust-tests"),
                     "limited-${{ matrix.part }}"),
                    (job_block("eternal-integration-build", "rust-eternal-integration-parts"),
                     job_block("rust-eternal-integration-parts", "eternal-integration-inventory"),
                     "eternal-integration")]
        for build, parts, name in packages:
            with self.subTest(package=name):
                self.assertIn("          tar -cf - --exclude=release/incremental -C target release | "
                              f"zstd -q -T0 -3 --long=31 -o {name}.tar.zst\n", build)
                # Packed already: the upload must not spend a minute on it again.
                (upload,) = [step for step in build.split("\n      - name: ") if f"path: {name}.tar.zst\n" in step]
                self.assertIn("          if-no-files-found: error\n", upload)
                self.assertIn("          compression-level: 0\n", upload)
                self.assertEqual(parts.count('zstd -dc --long=31 "$archive" | tar -xf - -C target\n'), 1)

    @unittest.skipUnless(STEP_TOOLS, "runs the steps' own bash on Linux")
    def test_limited_groups_unpack_what_the_build_packed(self):
        # Both steps themselves: pack the two parts, unpack those a group asks for, stop if one is missing.
        def script(block, name):
            (step,) = [step for step in block.split("\n      - name: ") if step.startswith(name)]
            return textwrap.dedent(step.split("        run: |\n", 1)[1])

        pack = script(job_block("limited-build", "rust-limited-groups"), "Package the shared Limited")
        unpack = script(job_block("rust-limited-groups", "rust-tests"), "Unpack the shared Limited build")
        self.assertNotIn("${{", unpack)

        def run(command, directory, **environment):
            return subprocess.run(["bash", "-eo", "pipefail", "-c", command], cwd=directory, text=True,
                                  env={**os.environ, "RUNNER_OS": "Linux", **environment}, capture_output=True)

        for built, wanted in (("tests", "tests"), ("binaries tests", "binaries tests"), ("tests", "binaries tests")):
            with self.subTest(built=built, wanted=wanted), tempfile.TemporaryDirectory() as directory:
                root = Path(directory)
                for part in built.split():
                    release = root / part / "target" / "release"
                    (release / "incremental").mkdir(parents=True)
                    (release / part).write_text(part, encoding="utf-8")
                    os.utime(release / part, (1, 1))
                    packed = run(pack.replace("${{ matrix.part }}", part), root / part)
                    self.assertEqual(packed.returncode, 0, packed.stderr)
                    staging = root / "temp" / "shared-limited-build" / f"limited-build-ubuntu-24.04-{part}-1"
                    staging.mkdir(parents=True)
                    (root / part / f"limited-{part}.tar.zst").rename(staging / f"limited-{part}.tar.zst")
                work = root / "work"
                work.mkdir()
                result = run(unpack, work, RUNNER_TEMP=str(root / "temp"), PARTS=wanted)
                if built != wanted:
                    self.assertNotEqual(result.returncode, 0)
                    self.assertIn("Missing shared Limited binaries artifact", result.stderr)
                    continue
                self.assertEqual(result.returncode, 0, result.stderr)
                files = {path.name: path.stat().st_mtime for path in (work / "target" / "release").iterdir()}
                self.assertEqual(sorted(files), wanted.split())
                self.assertGreater(min(files.values()), 1_000_000)

    def test_the_eternal_integration_jobs_run_where_the_group_ran_and_gate_the_merge(self):
        text = WORKFLOW.read_text(encoding="utf-8")
        blocks = [job_block("eternal-integration-build", "rust-eternal-integration-parts"),
                  job_block("rust-eternal-integration-parts", "eternal-integration-inventory"),
                  job_block("eternal-integration-inventory", "workspace-lib-build")]
        conditions = {re.search(r"^    if: (.+)$", block, re.MULTILINE).group(1) for block in blocks}
        systems = {re.search(r"^        os: \$\{\{ (.+) \}\}$", block, re.MULTILINE).group(1) for block in blocks}
        (condition,), (system,) = conditions, systems
        scope = "needs.detect-changes.outputs.scope"
        relevant = {"needs.detect-changes.outputs.rust_relevant": "true", "needs.detect-changes.outputs.checks": "all"}
        # Linux in the pr and full sets, Windows in every set but pr and windows-pr, nothing for a draft:
        # the rows the eternal-integration group had in rust-test-groups.
        expected = {"pr": ["ubuntu-24.04"], "full": ["ubuntu-24.04", "windows-2025"],
                    "windows-complement": ["windows-2025"], "windows-full": ["windows-2025"],
                    "windows-pr": None, "draft": None}
        for name, rows in expected.items():
            with self.subTest(scope=name):
                runs = evaluate(condition, **relevant, **{scope: name})
                self.assertEqual(bool(runs), rows is not None)
                if rows is not None:
                    self.assertEqual(evaluate(system, **{scope: name}), rows)
        self.assertFalse(evaluate(condition, **{**relevant, "needs.detect-changes.outputs.checks": "tools", scope: "pr"}))
        self.assertFalse(evaluate(condition, **{**relevant, "needs.detect-changes.outputs.rust_relevant": "false",
                                                scope: "pr"}))
        # The build and the parts never leave hosted runners; the inventory check has a fixed one.
        self.assertEqual([re.search(r"^    runs-on: (.+)$", block, re.MULTILINE).group(1) for block in blocks],
                         ["${{ matrix.os }}", "${{ matrix.os }}", "ubuntu-24.04"])
        # The Rust gate needs all three and requires each result; the post-merge report sees them.
        gate = job_block("rust-tests", "eternal-lib-build")
        (needs,) = re.findall(r"^    needs: \[(.+)\]$", gate, re.MULTILINE)
        # Without always() a failed part would skip the gate, and a skipped check does not block a merge.
        self.assertTrue(re.search(r"^    if: (.+)$", gate, re.MULTILINE).group(1).startswith("always() && "))
        # A change to the tools the parts use must itself run them.
        # (Relevance lives in ci_scope.py; the classify step calls it.)
        import sys
        sys.path.insert(0, str(WORKFLOW.parents[2] / "tools" / "ci"))
        import ci_scope
        self.assertIn("python3 tools/ci/ci_scope.py relevance", job_block("detect-changes", "rust-quality"))
        for tool in ("run_rust_integration_tests.py", "rust_integration_module_seconds.json",
                     "check_rust_integration_parts.py"):
            self.assertEqual(ci_scope.relevance([f"python/tools/{tool}"]), (True, True))
        for job in ETERNAL_JOBS:
            with self.subTest(job=job):
                self.assertIn(job, needs.split(", "))
                self.assertIn(f'test "${{{{ needs.{job}.result }}}}" = success', gate)
                self.assertIn(job, re.search(r"^  post-merge-report:\n.*\n    needs: \[(.+)\]$", text,
                                             re.MULTILINE).group(1).split(", "))
        # Parts wait for the build, and the inventory for both.
        self.assertIn("    needs: [detect-changes, eternal-integration-build]\n", blocks[1])
        self.assertIn("    needs: [detect-changes, eternal-integration-build, rust-eternal-integration-parts]\n", blocks[2])

    def test_the_workspace_library_jobs_run_where_the_group_ran_and_gate_the_merge(self):
        text = WORKFLOW.read_text(encoding="utf-8")
        scope = "needs.detect-changes.outputs.scope"
        relevant = {"needs.detect-changes.outputs.rust_relevant": "true", "needs.detect-changes.outputs.checks": "all"}
        scopes = ("pr", "full", "windows-pr", "windows-full", "windows-complement", "draft")
        for pairs, system, enabled in ((LIBRARY_BLOCKS, "windows-2025", scopes[:4]),
                                       (LINUX_LIBRARY_BLOCKS, "ubuntu-24.04", scopes[:2])):
            build, parts, inventory = (job_block(*pair) for pair in pairs)
            self.assertIn(f"    needs: [detect-changes, {pairs[0][0]}]\n", parts)
            self.assertIn(f"    needs: [detect-changes, {pairs[0][0]}, {pairs[1][0]}]\n", inventory)
            runners = ("${{ matrix.os }}", "${{ matrix.os }}", "ubuntu-24.04")
            for block, runner in zip((build, parts, inventory), runners):
                self.assertIn(f"    runs-on: {runner}\n", block)
                self.assertIn(f"        os: [{system}]\n", block)
                condition, = re.findall(r"^    if: (.+)$", block, re.MULTILINE)
                for name in scopes:
                    with self.subTest(system=system, scope=name):
                        self.assertEqual(bool(evaluate(condition, **relevant, **{scope: name})), name in enabled)
                for key, value in (("checks", "trainer"), ("rust_relevant", "false")):
                    self.assertFalse(evaluate(condition, **{**relevant, f"needs.detect-changes.outputs.{key}": value,
                                                           scope: "pr"}))
        # The group matrix no longer has the group, so nothing runs the library tests twice.
        groups = job_block("rust-test-groups", "limited-build")
        self.assertNotIn("workspace-lib", matrix_groups(groups))
        self.assertNotIn('"workspace-lib"', groups[groups.index("        exclude:"):].splitlines()[0])
        self.assertNotIn("--part lib", groups)
        self.assertIn("python python/tools/run_rust_workspace_tests.py --part targets --no-fail-fast", groups)
        gate = job_block("rust-tests", "eternal-lib-build")
        (needs,) = re.findall(r"^    needs: \[(.+)\]$", gate, re.MULTILINE)
        gate_condition = re.search(r"^    if: (.+)$", gate, re.MULTILINE).group(1)
        self.assertTrue(gate_condition.startswith("always() && "))
        for name in scopes:
            self.assertEqual(bool(evaluate(gate_condition.removeprefix("always() && "), **relevant, **{scope: name})),
                             name != "draft")
        for jobs, condition in ((LIBRARY_JOBS, 'if [ "${{ needs.detect-changes.outputs.scope }}" != windows-complement ]; then'),
                                (LINUX_LIBRARY_JOBS, 'if [ "${{ needs.detect-changes.outputs.scope }}" = pr ] || '
                                                     '[ "${{ needs.detect-changes.outputs.scope }}" = full ]; then')):
            required = gate.split(condition, 1)[1].split("\n          fi", 1)[0]
            for job in jobs:
                with self.subTest(job=job):
                    self.assertIn(job, needs.split(", "))
                    self.assertIn(f'test "${{{{ needs.{job}.result }}}}" = success', required)
                    self.assertIn(job, re.search(r"^  post-merge-report:\n.*\n    needs: \[(.+)\]$", text,
                                                 re.MULTILINE).group(1).split(", "))
        # A change to the tools the parts use must itself run them: the classify step asks ci_scope.py, whose
        # rule list is the only copy of the Rust-relevant tool paths.
        sys.path.insert(0, str(WORKFLOW.parents[2] / "tools" / "ci"))
        import ci_scope
        detect = job_block("detect-changes", "rust-quality")
        self.assertIn('python3 tools/ci/ci_scope.py relevance < "$RUNNER_TEMP/ci-changed-paths"', detect)
        for tool in ("run_rust_workspace_tests.py", "rust_workspace_lib_plan.py", "rust_workspace_lib_seconds.json",
                     "run_rust_integration_tests.py", "check_rust_integration_parts.py"):
            self.assertEqual(ci_scope.relevance([f"python/tools/{tool}"]), (True, True))

    def test_the_workspace_library_is_built_once_and_run_in_parts(self):
        def calls(block):
            return [line.strip() for line in block.splitlines() if "run_rust_workspace_tests.py" in line]

        build, parts, inventory = (job_block(*pair) for pair in LIBRARY_BLOCKS)
        # The build job compiles the library tests, lists them and runs none.
        self.assertEqual(calls(build), ["run: python python/tools/run_rust_workspace_tests.py --part lib "
                                        "--list-only workspace-lib-tests.json"])
        steps = {step.split("\n", 1)[0]: step for step in parts.split("\n      - name: ")[1:]}
        check, run = calls(parts)
        self.assertEqual(check, "CARGO_TERM_COLOR=never python python/tools/run_rust_workspace_tests.py --part lib "
                                "--no-run 2>&1 | tee workspace-lib-build.log")
        self.assertNotIn("        if:", steps["Check that Cargo reuses the shared build"])
        self.assertEqual(run, 'python python/tools/run_rust_workspace_tests.py --part lib --shard-index "$part" '
                              '--shard-count ${{ matrix.count }} --executed-list workspace-lib-executed.json')
        self.assertNotIn("        if:", steps["Run this part of the workspace library tests"])
        self.assertNotIn("        if:", steps["Upload the names of the tests this part executed"])
        self.assertIn("check_rust_integration_parts.py --listed workspace-lib-lists --parts workspace-lib-parts "
                      "--count ${{ matrix.count }}", inventory)
        linux = [job_block(*pair) for pair in LINUX_LIBRARY_BLOCKS]
        for windows, other, anchor in zip((build, parts, inventory), linux, ("build", "parts", "inventory")):
            self.assertIn(f"    steps: &workspace-{anchor}\n", windows)
            self.assertIn(f"    steps: *workspace-{anchor}\n", other)
        for shards, check, count in ((parts, inventory, 6), (linux[1], linux[2], 4)):
            for block in (shards, check):
                self.assertIn(f"        count: [{count}]\n", block)
            self.assertEqual(matrix_groups(shards), ["workspace-lib"] + [f"workspace-lib-{i}" for i in range(1, count)])
        # A part without a downloadable build compiles the library tests itself instead of failing, and stamps
        # an unpacked build as current only for its own checkout.
        self.assertIn("        continue-on-error: true\n", steps["Download the shared workspace library build"])
        unpack = steps["Unpack the shared workspace library build as current output"]
        self.assertIn('if [ -z "$archive" ]; then', unpack)
        self.assertIn("git rev-parse HEAD > target/release/mtg-ci-build-commit\n          tar -cf workspace-lib.tar",
                      build)
        commit = unpack.index('if [ "$built" != "$(git rev-parse HEAD)" ]; then')
        self.assertLess(unpack.index('tar -xf "$archive" -C target'), commit)
        self.assertLess(commit, unpack.index("rm -rf -- target\n            exit 0"))
        self.assertLess(unpack.index("rm -rf -- target\n            exit 0"), unpack.index("find target -exec touch"))
        # Artifacts: one name per system and attempt, and patterns no other artifact family matches.
        for name, block in (("workspace-lib-build-${{ matrix.os }}-${{ github.run_attempt }}", build),
                            ("workspace-lib-list-${{ matrix.os }}-${{ github.run_attempt }}", build),
                            ("workspace-lib-executed-${{ matrix.os }}-${{ matrix.group }}-${{ github.run_attempt }}",
                             parts)):
            self.assertIn(f"name: {name}\n", block)
        self.assertIn("pattern: workspace-lib-build-${{ matrix.os }}-*\n", parts)
        self.assertIn("pattern: workspace-lib-list-${{ matrix.os }}-*\n", inventory)
        self.assertIn("pattern: workspace-lib-executed-${{ matrix.os }}-*\n", inventory)
        # The build restores the compiled output the group kept; one part, never part 0 (which holds the plan's
        # heaviest unit), saves it after its tests. No other job saves that scope.
        self.assertIn("scope: tests-workspace-lib\n", build)
        self.assertNotIn("mode: save", build)
        save = steps["Save compiled test output"]
        self.assertIn("        if: success() && matrix.group == 'workspace-lib-1'\n", save)
        self.assertIn("scope: tests-workspace-lib\n          mode: save", save)
        text = WORKFLOW.read_text(encoding="utf-8")
        self.assertEqual(text.count("scope: tests-workspace-lib\n          mode: save"), 1)
        self.assertLess(parts.index("      - name: Upload the names of the tests this part executed"),
                        parts.index("      - name: Save compiled test output"))

    def test_limited_only_shards_read_the_default_list_one_job_writes(self):
        build = job_block("limited-build", "rust-limited-groups")
        limited = job_block("rust-limited-groups", "rust-tests")
        self.assertEqual(matrix_groups(build.replace("        part:\n", "        group:\n")),
                         ["tests", "binaries", "default-list"])
        self.assertIn("--write-default-library-list default-library-list.json", build)
        self.assertIn("name: limited-default-list-${{ matrix.os }}-${{ github.run_attempt }}", build)
        self.assertIn("pattern: limited-default-list-${{ matrix.os }}-*", limited)
        for marker in ("--limited-only-workflow", "--limited-shared-workflow"):
            (line,) = [line for line in limited.splitlines() if marker in line]
            self.assertIn('--default-library-list "$list"', line)
        # The shared Limited build's own download pattern does not pick up the list.
        self.assertIn("pattern: limited-build-${{ matrix.os }}-", limited)

    def test_every_step_of_the_limited_jobs_runs_in_its_groups(self):
        # A wrong condition skips its step in some or all jobs, and every job stays green.
        limited = job_block("rust-limited-groups", "rust-tests")
        every = set(matrix_groups(limited))
        machines = [(system, machine) for system in ("Linux", "Windows") for machine in ("github-hosted", "self-hosted")]
        # Steps for one system or one kind of machine. Every other step runs on all of them in its groups.
        special = {"Use Git Bash for bash steps on Windows": "Windows", "Point Windows TEMP and TMP at runner.temp": "Windows",
                   "Point hosted Windows TEMP and TMP at a local fixed NTFS folder": "Windows github-hosted",
                   "Prepare the self-hosted runner": "self-hosted", "Cache cargo registry": "github-hosted",
                   "Download the shared Limited build": "github-hosted",
                   "Unpack the shared Limited build as current output": "github-hosted",
                   "Report generated Limited catalog": "Linux", "Retain generated Limited catalog source": "Linux",
                   "Check staged trigger order Rust to Python parity": "Linux"}
        runs = {}
        for step in limited.split("\n      - name: ")[1:]:
            name = step.split("\n", 1)[0]
            written = re.search(r"^        if: (?:\$\{\{ )?(.+?)(?: \}\})?$", step, re.MULTILINE)
            condition = re.sub(r"(?:!cancelled|always)\(\) && ", "", written[1]) if written else "true"
            where = {group: {(system, machine) for system, machine in machines if truthy(evaluate(condition, **{
                "true": True, "matrix.group": group, "runner.os": system, "runner.environment": machine,
                "matrix.os": {"Linux": "ubuntu-24.04", "Windows": "windows-2025"}[system],
                "steps.memory_guard.outcome": "success", "steps.limited_setup.outcome": "success",
                "steps.limited_list.outcome": "success"}))} for group in every}
            runs[name] = {group for group in every if where[group]}
            right = {both for both in machines if set(special.get(name, "").split()) <= set(both)}
            for group in runs[name]:
                self.assertEqual(where[group], right, (name, group))
        self.assertLessEqual(set(special), set(runs))
        self.assertEqual([name for name, groups in runs.items() if not groups], [])
        # Every step that only some groups run, in order. A self-hosted machine downloads no build, so the catalog that
        # `limited` reports comes from its first step.
        swap, listed = "Add swap space for Limited-only default-library builds", "Download the default-feature library case list"
        own = {
            "limited": [
                "Check that a London session snapshot restores", "Report generated Limited catalog",
                "Retain generated Limited catalog source", "Validate Limited library families and catalog separation",
                "Check the bridge lockstep copy in the Limited build", "Validate new FDN family cores and owned consumers",
                "Check Limited rules-vector trigger context and event classes",
                "Check staged trigger order Rust to Python parity"],
            "limited-integration": ["Validate London mulligans and original fixture games", "Validate FDN Limited gameplay"],
            "limited-protocols": [
                "Validate Limited common server and Python client",
                "Validate current Limited V2 server and complete Fake consumers",
                "Validate Ravenous V51 consumers and Limited V3 process", "Validate Limited V4 Elenda process",
                *(f"Validate successor Limited V{version} process plumbing" for version in (6, 7, 8))],
            "limited-v5": ["Validate Prepared V57 consumers and Limited V5 process"],
            "limited-match": ["Validate the Limited match process"],
            "limited-shared": [swap, listed, "Validate the shared library cases under Limited"],
            "limited-only": [
                swap, "Validate Drakuseth attack and retain its actual event sample", "Retain actual Drakuseth event sample",
                listed, "Validate every other Limited-only library case"],
            **{f"limited-only-{part}": [swap, listed, "Validate every other Limited-only library case"] for part in (1, 2, 3)},
            **{group: ["Validate complete current mixed model and Human subtrees"]
               for group in ("limited-model", *(f"limited-model-{part}" for part in range(1, 10)))}}
        self.assertEqual({group: [name for name, groups in runs.items() if group in groups and groups != every]
                          for group in every}, own)

    def test_limited_jobs_keep_testing_after_a_test_failure_but_not_a_setup_failure(self):
        limited = job_block("rust-limited-groups", "rust-tests")
        steps = []
        for step in limited.split("\n      - name: ")[1:]:
            name = step.splitlines()[0]
            fields = dict(re.findall(r"^        (id|if|continue-on-error): (.+)$", step, re.MULTILINE))
            steps.append((name, fields))

        def remaining(group, failure, machine="github-hosted", cancel=False, system="Linux"):
            # A step without a status function has an implicit success() check.
            context = {"matrix.group": group, "runner.os": system, "runner.environment": machine,
                       "matrix.os": "ubuntu-24.04" if system == "Linux" else "windows-2025",
                       "not_cancelled": True, "true": True}
            failed = False
            later = []
            for name, fields in steps:
                condition = fields.get("if", "true").removeprefix("${{ ").removesuffix(" }}")
                explicit = "!cancelled()" in condition or "always()" in condition
                expr = condition.replace("!cancelled()", "not_cancelled").replace("always()", "true")
                runs = (not failed or explicit) and truthy(evaluate(expr, **context))
                if failed and runs:
                    later.append(name)
                if name == failure:
                    self.assertTrue(runs, (group, name))
                    self.assertNotIn("continue-on-error", fields, name)
                    failed = True
                    context["not_cancelled"] = not cancel
                if "id" in fields:
                    outcome = "failure" if name == failure else "success" if runs else "skipped"
                    context[f"steps.{fields['id']}.outcome"] = outcome
            self.assertTrue(failed, failure)
            return later

        memory = "Report the hosted Linux runner's memory use"
        for group in matrix_groups(limited):
            for system in ("Linux", "Windows"):
                reports = [memory]
                if group == "limited" and system == "Linux":
                    reports = ["Report generated Limited catalog", "Retain generated Limited catalog source", memory]
                if group == "limited-only":
                    reports = ["Retain actual Drakuseth event sample", memory]
                for setup in ("Download the shared Limited build", "Unpack the shared Limited build as current output"):
                    self.assertEqual(remaining(group, setup, system=system), reports, (system, group, setup))
                if group.startswith("limited-only") or group == "limited-shared":
                    for machine in ("github-hosted", "self-hosted"):
                        self.assertEqual(remaining(group, "Download the default-feature library case list",
                                                   machine, system=system), [memory], (system, machine, group))
        self.assertEqual(remaining("limited-only", "Validate Drakuseth attack and retain its actual event sample"),
                         ["Retain actual Drakuseth event sample", "Download the default-feature library case list",
                          "Validate every other Limited-only library case", memory])
        first = "Validate Limited common server and Python client"
        for machine in ("github-hosted", "self-hosted"):
            later = remaining("limited-protocols", first, machine)
            self.assertEqual(len(later), 7)  # V2, V3, V4, V6, V7, V8 and the memory report.
            self.assertIn("Validate successor Limited V8 process plumbing", later)
            self.assertEqual(remaining("limited-protocols", first, machine, cancel=True), [memory])
        self.assertEqual(remaining("limited-v5", "Prepare the self-hosted runner", "self-hosted"), [memory])

    def test_only_limited_groups_that_start_servers_download_them(self):
        # The servers are 6 GB unpacked, the library's test program is 0.5 GB.
        limited = job_block("rust-limited-groups", "rust-tests")
        steps = limited[limited.index("\n    steps:"):].split("\n      - ")[1:]
        first_lines = [step.split("\n", 1)[0] for step in steps]
        fetch = steps[first_lines.index("name: Download the shared Limited build")]
        unpack = steps[first_lines.index("name: Unpack the shared Limited build as current output")]
        (pattern,) = re.findall(r"^          pattern: (.+)$", fetch, re.MULTILINE)
        (parts,) = re.findall(r"^          PARTS: (.+)$", unpack, re.MULTILINE)
        self.assertIn("          for part in $PARTS; do\n", unpack)

        def filled(value, group):
            return re.sub(r"\$\{\{ (.+?) \}\}", lambda found: str(evaluate(
                found[1], **{"matrix.os": "ubuntu-24.04", "matrix.group": group})), value)

        with_servers = ["limited-integration", "limited-v5", "limited-match", "limited-protocols"]
        self.assertLessEqual(set(with_servers), set(matrix_groups(limited)))
        for group in matrix_groups(limited):
            with self.subTest(group=group):
                one = "tests" if group not in with_servers else "binaries" if group == "limited-match" else ""
                self.assertEqual(filled(pattern, group), f"limited-build-ubuntu-24.04-{one and one + '-'}*")
                self.assertEqual(filled(parts, group), one or "binaries tests")
        # The match process uses one program and none of the library's tests.
        (match,) = [step for step in steps if "matrix.group == 'limited-match'" in step and "run: |" in step
                    and "Unpack" not in step]
        self.assertNotIn("run_rust_", match)
        self.assertEqual(re.findall(r"cargo \w+", match), ["cargo build"])
        for step, first_line in zip(steps, first_lines):
            with self.subTest(step=first_line):
                self.assertIsNone(servers_missing(step, with_servers))
        names = re.findall(r"^      - name: (.+)$", limited, re.MULTILINE)
        self.assertEqual(WITHOUT_SERVERS - set(names), set())
        for step, right in (
                ("run: python python/tools/new_check.py", False), ("name: New\n        run: cargo --version", False),
                ("name: New\n        if: matrix.group != 'limited-v5'", False),
                ("name: New\n        if: matrix.group == 'limited-v5' || vars.MORE", False),
                ("name: New\n        if: ${{ !(always() && matrix.group == 'limited-v5' && vars.MORE) }}", False),
                ("name: New\n        if: ${{ !contains(')', 'x' && matrix.group == 'limited-v5' && '(') }}", False),
                ("name: New\n        if: runner.os == 'Linux' # && matrix.group == 'limited-v5' && always()", False),
                ("name: New\n        if: matrix.group == 'limited-v5'\n          || always()\n        run: cargo build", False),
                ("if: matrix.group == 'limited-v5'\n\n          || always()", False),
                ("name: New\n        if: matrix.group == 'limited-model'", False),
                ("name: New\n        if: matrix.group == 'limited'", False),
                ("name: Check out repository\n        run: cd target/release && ./server", False),
                ("name: Check out repository\n        run: cargo +stable build", False),
                ("name: Check out repository\n        run: cargo metadata --no-deps", True),
                ("name: New\n        if: ${{ !cancelled() && matrix.group == 'limited-v5' }}\n        run: cargo build", True)):
            with self.subTest(step=step):
                self.assertEqual(servers_missing(step, with_servers) is None, right)

    def test_the_budget_step_knows_exactly_the_pull_request_windows_groups(self):
        block = job_block("rust-test-groups", "limited-build")
        groups = matrix_groups(block)
        exclude = block[block.index("        exclude:"):].splitlines()[0]
        pull_request = set(re.findall(r'\{"os":"windows-2025","group":"([a-z0-9-]+)"\}',
                                      exclude.split("'windows-complement'")[0]))
        detect = job_block("detect-changes", "rust-quality")
        (line,) = [line for line in detect.splitlines() if "PR_ELIGIBLE:" in line]
        self.assertEqual(json.loads(line.split("PR_ELIGIBLE:", 1)[1].strip().strip("'")),
                         [group for group in groups if group not in pull_request])

    def test_the_parts_of_a_group_share_one_build_cache(self):
        block = job_block("rust-test-groups", "limited-build")
        self.assertIn("scope: tests-${{ env.MTG_CI_BUILD_GROUP }}", block)
        self.assertNotIn("scope: tests-${{ matrix.group }}", block)
        self.assertIn("matrix.group == env.MTG_CI_BUILD_GROUP", block)


MAC_POOL = ["self-hosted", "Linux", "ARM64", "fleet-mac-linux"]
MAC_JOBS = ("rust-test-groups", "rust-limited-groups", "python-tests-linux")


class MacRoutingTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.expressions = runs_on_expressions()

    def route(self, job, system, group, **context):
        return evaluate(self.expressions[job], **{"matrix.os": system, "matrix.group": group, **context})

    def test_chosen_linux_groups_go_to_the_mac_for_listed_actors_only(self):
        chosen = {"needs.detect-changes.outputs.mac_groups": '["limited-only", "standard", "python-shard-0"]',
                  "vars.MTG_CI_MAC_GROUPS": '["limited-only", "standard", "python-shard-0"]'}
        for job, group in (("rust-test-groups", "standard"), ("rust-limited-groups", "limited-only"),
                           ("python-tests-linux", "python-shard-0")):
            with self.subTest(job=job):
                for trusted in (event(), event("push"), event("workflow_dispatch")):
                    self.assertEqual(self.route(job, "ubuntu-24.04", group, **trusted, **chosen), MAC_POOL)
                for untrusted in [event(head="someone/fork")] + UNLISTED + BAD_LISTS:
                    self.assertEqual(self.route(job, "ubuntu-24.04", group, **untrusted, **chosen), "ubuntu-24.04")
                # A group detect-changes did not choose, or no choice at all, stays hosted.
                self.assertEqual(self.route(job, "ubuntu-24.04", group + "-x", **event(), **chosen), "ubuntu-24.04")
                self.assertEqual(self.route(job, "ubuntu-24.04", group, **event()), "ubuntu-24.04")
                # The step output alone never routes: the variable must name the group too.
                output_only = {"needs.detect-changes.outputs.mac_groups": chosen["needs.detect-changes.outputs.mac_groups"]}
                self.assertEqual(self.route(job, "ubuntu-24.04", group, **event(), **output_only), "ubuntu-24.04")
                self.assertEqual(self.route(job, "ubuntu-24.04", group, **event(), **output_only,
                                            **{"vars.MTG_CI_MAC_GROUPS": "[]"}), "ubuntu-24.04")
                # The Mac never takes a Windows row.
                self.assertEqual(self.route(job, "windows-2025", group, **event(), **chosen), "windows-2025")

    def test_the_mac_comes_before_the_linux_pool(self):
        both = {"needs.detect-changes.outputs.mac_groups": '["eternal"]', "vars.MTG_CI_MAC_GROUPS": '["eternal"]',
                "vars.MTG_CI_LINUX_GROUPS": '["eternal"]',
                "vars.MTG_CI_LINUX_RUNNER": json.dumps(LINUX_POOL)}
        self.assertEqual(self.route("rust-test-groups", "ubuntu-24.04", "eternal", **event(), **both), MAC_POOL)

    def test_malformed_mac_setting_keeps_linux_on_hosted_runners(self):
        settings = {"vars.MTG_CI_MAC_GROUPS": '["python-shard-0"',
                    "needs.detect-changes.outputs.mac_groups": "[]"}
        for job, group in zip(MAC_JOBS, ("standard", "limited-only", "python-shard-0")):
            with self.subTest(job=job):
                self.assertEqual(self.route(job, "ubuntu-24.04", group, **event(), **settings), "ubuntu-24.04")

    def test_the_mac_step_runs_for_listed_actors_from_this_repository_only(self):
        block = job_block("detect-changes", "rust-quality")
        index = block.index("      - name: Choose the Mac groups")
        self.assertLess(block.index("      - name: Choose the checks"), index)
        self.assertLess(block.index("      - name: Choose the self-hosted pull request groups"), index)
        self.assertEqual(block.count("      - name: Check out merge ref with parents"), 1)
        step = block[index:]
        condition, = re.findall(r"^        if: (.+)$", step.split("\n      - name: ", 1)[0], re.MULTILINE)
        settings = {"vars.MTG_CI_MAC_GROUPS": '["standard"]'}
        self.assertTrue(evaluate(condition, **event(), **settings))
        self.assertTrue(evaluate(condition, **event("push"), **settings))
        self.assertFalse(evaluate(condition, **event()))
        for untrusted in [event(head="someone/fork")] + UNLISTED + BAD_LISTS:
            with self.subTest(event=untrusted):
                self.assertFalse(evaluate(condition, **untrusted, **settings))
        self.assertIn("timeout-minutes: 2\n        continue-on-error: true\n", step)
        self.assertIn("run: python3 tools/ci/mac_route.py", step)
        self.assertIn("CHECKS: ${{ steps.checks.outputs.checks || 'all' }}", step)
        self.assertIn("mac_groups: ${{ steps.mac.outputs.groups }}", block)

    def test_every_eligible_group_is_a_linux_row(self):
        detect = job_block("detect-changes", "rust-quality")
        (line,) = [line for line in detect.splitlines() if "MAC_ELIGIBLE:" in line]
        eligible = json.loads(line.split("MAC_ELIGIBLE:", 1)[1].strip().strip("'"))
        rows = set(matrix_groups(job_block("rust-test-groups", "limited-build"))) - {"native-store-1"}
        rows |= set(matrix_groups(job_block("rust-limited-groups", "rust-tests")))
        rows |= {"python-shard-0", "python-shard-1"}
        self.assertTrue(eligible)
        self.assertLessEqual(set(eligible), rows)
        # No Eternal or workspace library row has been cleared for arm64.
        self.assertFalse([group for group in eligible if group.startswith(("eternal", "workspace-lib"))])

    def test_python_shards_wait_for_their_own_build_and_cover_each_index(self):
        block = job_block("python-tests", "python-env-build-linux")
        linux = job_block("python-tests-linux", "trainer-tests")
        for suffix, shards, count in (("", block, 5), ("-linux", linux, 2)):
            build = job_block("python-env-build" + suffix, "python-tests" + suffix)
            self.assertIn(f"    needs: [detect-changes, python-env-build{suffix}]\n", shards)
            self.assertIn(f"        shard: {list(range(count))}\n", shards)
            self.assertIn(f"        count: [{count}]\n", shards)
            alias = "*" if suffix else "&"
            self.assertIn(f"    steps: {alias}python-build\n", build)
            self.assertIn(f"    steps: {alias}python-shards\n", shards)
            self.assertIn(f"    env: {alias}python-binaries\n", shards)
            self.assertIn("    needs: detect-changes\n", build)
            self.assertIn("        suffix: ['']" if suffix else "        suffix: [.exe]", build)
        for shard in (0, 1):
            self.assertIn(f"- {{shard: {shard}, group: python-shard-{shard}}}", linux)
        self.assertIn("--shard-index ${{ matrix.shard }} --shard-count ${{ matrix.count }} "
                      "${{ matrix.os == 'windows-2025' && '--windows-tools' || '' }}", block)
        # An arm64 runner builds its own binaries instead of the shared x86-64 ones.
        self.assertIn("if: runner.arch == 'ARM64'", block)
        self.assertEqual(block.count("if: runner.arch != 'ARM64'"), 2)


if __name__ == "__main__":
    unittest.main()
