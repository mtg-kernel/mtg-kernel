"""Manabrew's fixed-seat adapter, using only a synthetic human JSONL feed."""

from __future__ import annotations

from concurrent.futures import ThreadPoolExecutor
import contextlib
from http.client import HTTPConnection
from io import BytesIO, StringIO
import json
from pathlib import Path
import sys
import tempfile
import threading
import unittest
from unittest.mock import Mock, patch

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "tools"))
from manabrew_cube import bridge
from manabrew_cube.bridge import DRAFT, PLAY, POD, InvalidChoice, Pod, command, public_view
from manabrew_cube.serve import MAX_SYMBOL_BYTES, ClientServer, fetch_symbol, launch, read_pod
from manabrew_cube.tests.fixture import BASICS, START, card, decision, frame, opening, transcript
sys.path.pop(0)

PICK = frame(DRAFT, "pick", round=0, pick=0, direction="left", pool=[], pack=[card(17, "Card")])
CHOICE = {"kind": "pick", "card": 17, "round": 9, "pick": 15, "private": "ignored"}


def picking():
    pod = Pod(BytesIO())
    pod.receive(START)
    pod.receive(PICK)
    return pod


def submit(pod, choice):
    pod.submit(pod.snapshot()["revision"], choice)
    return json.loads(pod.writer.getvalue().splitlines()[-1])


class AdapterTest(unittest.TestCase):
    def test_phased_out_rows_are_visible_without_adding_legal_actions(self):
        for seat in ("p0", "p1"):
            clean = decision(seat, 1, 1, ["Pass priority"])["view"]
            self.assertNotIn("phased_out", public_view("decision", clean)["public"])
            prompt = decision(seat, 1, 2, ["Pass priority", "Decline the effect"])["view"]
            view = public_view("decision", prompt)
            token, gear = view["public"]["phased_out"]
            self.assertEqual(token["card"]["stable"], gear["phased_out_with"])
            self.assertEqual(token["card"]["stable"]["controller"], seat)
            self.assertEqual(view["public"]["battlefield"], [[], []])
            self.assertEqual(view["actions"], prompt["decision"]["actions"])

    def play_to_final_frame(self):
        pod = Pod(BytesIO())
        stream = transcript()
        answer = None
        while True:
            try:
                item = stream.send(answer)
            except StopIteration:
                break
            pod.receive(item)
            state = pod.snapshot()
            event = item["event"]
            answer = None
            if event == "pick":
                view = state["view"]
                self.assertEqual(len(view["pool"]), view["round"] * 15 + view["pick"])
                answer = submit(pod, {"kind": "pick", "card": view["pack"][-1]["id"]})
            elif event == "build":
                self.assertEqual(len(state["view"]["pool"]), 45)
                answer = submit(pod, {"kind": "build", "cards": list(range(23)) + [1000] * 17})
            elif event == "opening":
                round_no = state["round"]["round"]
                hand = state["view"]["opening"]
                if round_no == 2:
                    answer = submit(pod, {"kind": "concede"})
                elif hand["phase"] == "bottom":
                    answer = submit(pod, {"kind": "bottom", "order": [2]})
                elif round_no == 1 and hand["mulligans_taken"] == 0:
                    answer = submit(pod, {"kind": "mulligan"})
                else:
                    answer = submit(pod, {"kind": "keep"})
            elif event == "decision":
                answer = submit(pod, {"kind": "action", "action_index": 1})
                self.assertEqual(answer["prompt_seq"], item["view"]["prompt_seq"])
        self.assertEqual(pod.snapshot()["event"], "scoring")
        return pod

    def test_final_frame_alone_is_not_success(self):
        for extra, status in [(b"", 1), (b"bad\n", 0)]:
            pod = self.play_to_final_frame()
            proc = Mock(stdout=BytesIO(extra), wait=Mock(return_value=status), poll=Mock(return_value=status))
            with contextlib.redirect_stderr(StringIO()):
                read_pod(proc, pod)
            self.assertEqual(pod.snapshot()["event"], "stopped")

    def test_entire_pod_and_clean_exit(self):
        pod = self.play_to_final_frame()
        read_pod(Mock(stdout=BytesIO(), wait=Mock(return_value=0)), pod)
        state = pod.snapshot()
        self.assertEqual(state["event"], "complete")
        self.assertEqual([r["human_seat"] for r in state["results"]], ["p0", "p1", "p0"])
        self.assertEqual(state["results"][-1]["reason"], "conceded")
        self.assertEqual(len(state["standings"]), 8)
        self.assertEqual(state["standings"][3]["points"], 6)

    def test_pick_rejection_and_two_tabs_racing(self):
        pod = picking()
        rev = pod.snapshot()["revision"]
        for bad in [None, [], {}, {"kind": "pick", "card": True}, {"kind": "pick", "card": 88}]:
            with self.assertRaises(InvalidChoice):
                pod.submit(rev, bad)
        self.assertFalse(pod.writer.getvalue())
        with self.assertRaises(InvalidChoice):
            pod.submit(True, CHOICE)

        def choose(_):
            try:
                pod.submit(rev, CHOICE)
                return True
            except InvalidChoice:
                return False

        with ThreadPoolExecutor(2) as threads:
            self.assertEqual(sum(threads.map(choose, range(2))), 1)
        self.assertEqual(json.loads(pod.writer.getvalue()), {"kind": "pick", "card": 17, "round": 0, "pick": 0})
        pod.receive(frame(DRAFT, "error", message="private operator diagnostic"))
        self.assertNotIn("private", str(pod.snapshot()))
        self.assertEqual(pod.snapshot()["event"], "pick")
        with self.assertRaises(InvalidChoice):
            pod.submit(rev, CHOICE)
        submit(pod, CHOICE)
        self.assertEqual(len(pod.writer.getvalue().splitlines()), 2)

    def test_deck_requires_pool_multiplicity_and_exact_size(self):
        view = {"pool": [card(1, "One"), card(2, "Two")], "basics": BASICS}
        deck = [1, 2] + [1000] * 38
        self.assertEqual(command("build", view, {"kind": "build", "cards": deck})["cards"], deck)
        for invalid in [deck[:-1], deck + [1000], [1, 1] + deck[2:], [True] + deck[1:],
                        [999] + deck[1:], [1.0] + deck[1:], None]:
            with self.subTest(invalid=invalid), self.assertRaises(InvalidChoice):
                command("build", view, {"kind": "build", "cards": invalid})

    def test_ordered_bottom_and_legal_indices(self):
        view = opening("p1", 123, 4, "bottom", 2)["view"]
        self.assertEqual(command("opening", view, {"kind": "bottom", "order": [2, 0]}),
                         {"kind": "bottom", "episode": 123, "prompt_seq": 4, "order": [2, 0]})
        for order in [[0], [0, 0], [1, 9], [0, False], "12"]:
            with self.assertRaises(InvalidChoice):
                command("opening", view, {"kind": "bottom", "order": order})
        with self.assertRaises(InvalidChoice):
            command("opening", view, {"kind": "keep"})
        last = opening("p0", 1, 8, "mulligan", 7)["view"]
        with self.assertRaises(InvalidChoice):
            command("opening", last, {"kind": "mulligan"})
        view = decision("p0", 111, 42, ["Pass priority"])["view"]
        view["decision"]["actions"][0]["action_index"] = 9
        choice = {"kind": "action", "action_index": 9, "episode": 9, "prompt_seq": 8}
        self.assertEqual(command("decision", view, choice), {**choice, "episode": 111, "prompt_seq": 42})
        for index in [0, 8, 9.0, None]:
            with self.assertRaises(InvalidChoice):
                command("decision", view, {**choice, "action_index": index})

    def test_only_project_the_human_feed(self):
        pod = Pod(BytesIO())
        pod.receive({**START, "view": {**START["view"], "journal_path": "canary", "seed": "canary"}})
        pod.receive({**PICK, "view": {**PICK["view"], "other_pools": "canary", "seen_not_taken": "canary"}})
        self.assertNotIn("canary", str(pod.snapshot()))
        view = decision("p1", 1, 1, ["Pass priority"])["view"]
        d = view["decision"]
        for obj in (view, d, d["state"], d["state"]["public"], d["actions"][0], d["state"]["extensions"]):
            obj["canary"] = "canary"
        self.assertNotIn("canary", str(public_view("decision", view)))
        self.assertEqual(public_view("decision", view)["hand"][0]["name"], "Plains")

    def test_bad_nested_frame_stops_reader_and_process(self):
        pod = picking()
        submit(pod, CHOICE)
        pod.receive(frame(DRAFT, "build", pool=[card(17, "Card")], basics=BASICS))
        submit(pod, {"kind": "build", "cards": [17] + [1000] * 39})
        pod.receive(frame(DRAFT, "build_accepted"))
        pod.receive(frame(POD, "round", round=0, play_chair=3, draw_chair=1, human_seat="p0"))
        pod.receive(opening("p0", 12, 1, "mulligan", 0))
        submit(pod, {"kind": "keep"})
        malformed = decision("p0", 12, 2, ["Pass priority"])
        malformed["view"]["decision"]["state"]["extensions"] = []
        line = json.dumps(malformed).encode() + b"\n"
        proc = Mock(stdout=BytesIO(line), poll=Mock(return_value=None))
        with contextlib.redirect_stderr(StringIO()):
            read_pod(proc, pod)
        self.assertEqual(pod.snapshot()["event"], "stopped")
        proc.kill.assert_called_once()

    def test_incomplete_malformed_or_unexpected_stream_stops(self):
        for bad in (b"", b"null\n", b"{", b"{}\n", b"bad\n", json.dumps(START).encode(),
                    json.dumps(frame(POD, "pod_complete", standings=[])).encode() + b"\n"):
            proc = Mock(stdout=BytesIO(bad), wait=Mock(return_value=0), poll=Mock(return_value=None))
            pod = Pod(BytesIO())
            with contextlib.redirect_stderr(StringIO()):
                read_pod(proc, pod)
            self.assertEqual(pod.snapshot()["event"], "stopped")
            self.assertNotIn("canary", str(pod.snapshot()))
        with patch.object(bridge, "MAX_LINE", 4), self.assertRaises(ValueError):
            Pod(BytesIO()).read(BytesIO(b"12345\n"))
        with self.assertRaises(ValueError):
            picking().receive(PICK)
        with self.assertRaises(ValueError):
            Pod(BytesIO()).receive(frame(PLAY, "pick"))


class ServerTest(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name) / "client"
        self.root.mkdir()
        (self.root / "index.html").write_text("index", encoding="utf-8")
        (self.root / "operator.json").write_text("private", encoding="utf-8")
        (self.root / "token_archive.json").write_text("[]", encoding="utf-8")
        (self.root.parent / "outside.js").write_text("private", encoding="utf-8")
        self.server = ClientServer(self.root)
        self.server.pod = picking()
        self.addCleanup(self.server.server_close)
        thread = threading.Thread(target=self.server.serve_forever, args=(0.02,), daemon=True)
        thread.start()
        self.addCleanup(thread.join)
        self.addCleanup(self.server.shutdown)
        self.headers = {"X-Pod-Token": self.server.token, "Origin": self.server.origin,
                        "Content-Type": "application/json"}

    def request_with_headers(self, path="/api/pod", body=None, **headers):
        with contextlib.closing(HTTPConnection(*self.server.server_address, timeout=3)) as client:
            client.request("GET" if body is None else "POST", path, body=body, headers={**self.headers, **headers})
            resp = client.getresponse()
            return resp.status, resp.read(), resp.headers

    def request(self, path="/api/pod", body=None, **headers):
        return self.request_with_headers(path, body, **headers)[:2]

    def test_occupied_port_does_not_start_the_engine(self):
        (self.root / ".cube-client").touch()
        with patch("manabrew_cube.serve.subprocess.Popen") as popen:
            with self.assertRaises(OSError), launch(self.root, ["unused"], self.server.server_port):
                self.fail("Server reused an occupied port")
            popen.assert_not_called()

    def test_local_token_and_single_submission(self):
        self.assertEqual(self.server.server_address[0], "127.0.0.1")
        for invalid in [{"X-Pod-Token": ""}, {"Host": "untrusted"}, {"Origin": "https://untrusted.invalid"}]:
            self.assertEqual(self.request(**invalid)[0], 403)
            self.assertEqual(self.request(body="{}", **invalid)[0], 403)
        status, body = self.request()
        self.assertEqual(status, 200)
        self.assertNotIn(self.server.token.encode(), body)
        rev = json.loads(body)["revision"]
        payload = json.dumps({"revision": rev, "choice": CHOICE})
        self.assertEqual(self.request(body="null")[0], 400)
        self.assertEqual(self.request(body="{" * 17000)[0], 400)
        self.assertEqual(self.request(body=payload, **{"Content-Type": "text/plain"})[0], 400)
        self.assertEqual(self.request(body=payload)[0], 200)
        self.assertEqual(self.request(body=payload)[0], 409)
        self.assertEqual(len(self.server.pod.writer.getvalue().splitlines()), 1)

    def test_static_file_boundary(self):
        self.assertEqual(self.request("/"), (200, b"index"))
        self.assertEqual(self.request("/token_archive.json"), (200, b"[]"))
        for path in ["/operator.json", "/private.jsonl", "/%2e%2e/outside.js", "/..%5Coutside.js",
                     "/C%3A/outside.js", "/index.html%00.js", "/somewhere/"]:
            self.assertEqual(self.request(path)[0], 404)
        try:
            (self.root / "link.js").symlink_to(self.root.parent / "outside.js")
        except OSError:
            return  # Windows can restrict creation of symbolic links.
        self.assertEqual(self.request("/link.js")[0], 404)

    @patch("manabrew_cube.serve.HTTPSConnection")
    def test_unknown_symbol_paths_never_redirect(self, connect):
        for name in ("UNKNOWN.svg", "W%0D%0A.svg", "W.svg%0A", "W%2FU.svg", "W.svg%00"):
            with self.subTest(name=name):
                status, _, headers = self.request_with_headers("/scryfall-symbols/" + name)
                self.assertEqual(status, 404)
                self.assertNotIn("Location", headers)
        for headers in ({"Sec-Fetch-Site": "cross-site"}, {"Origin": "https://other.invalid"}):
            self.assertEqual(self.request("/scryfall-symbols/W.svg", **headers)[0], 403)
        connect.assert_not_called()

    @patch("manabrew_cube.serve.HTTPSConnection")
    def test_mana_symbol_is_local_and_cached_without_forwarding_headers(self, connect):
        self.addCleanup(fetch_symbol.cache_clear)
        upstream = connect.return_value
        response = upstream.getresponse.return_value
        response.status = 200
        response.headers.get_content_type.return_value = "image/svg+xml"
        response.read.return_value = b"<svg/>"
        status, body, headers = self.request_with_headers("/scryfall-symbols/WU.svg?ignored=yes")
        self.assertEqual((status, body), (200, b"<svg/>"))
        self.assertEqual(headers.get_content_type(), "image/svg+xml")
        self.assertNotIn("Location", headers)
        self.assertTrue(any("sandbox" in policy for policy in headers.get_all("Content-Security-Policy")))
        self.assertEqual(self.request("/scryfall-symbols/WU.svg"), (200, body))
        connect.assert_called_once_with("svgs.scryfall.io", timeout=5)
        upstream.request.assert_called_once_with(
            "GET", "/card-symbols/WU.svg", headers={"Accept": "image/svg+xml", "User-Agent": "Manabrew-Cube/1"}
        )
        response.read.assert_called_once_with(MAX_SYMBOL_BYTES + 1)

    @patch("manabrew_cube.serve.HTTPSConnection")
    def test_symbol_rejects_bad_upstream_responses_and_does_not_cache_failures(self, connect):
        self.addCleanup(fetch_symbol.cache_clear)
        response = connect.return_value.getresponse.return_value
        for status, mime, body in [
            (302, "image/svg+xml", b"redirect"), (200, "text/html", b"other"),
            (200, "image/svg+xml", b""), (200, "image/svg+xml", b"x" * (MAX_SYMBOL_BYTES + 1)),
        ]:
            response.status = status
            response.headers.get_content_type.return_value = mime
            response.read.return_value = body
            self.assertEqual(self.request("/scryfall-symbols/W.svg"), (502, b""))
        connect.side_effect = TimeoutError
        self.assertEqual(self.request("/scryfall-symbols/W.svg"), (502, b""))
        self.assertEqual(connect.call_count, 5)


if __name__ == "__main__":
    unittest.main()
