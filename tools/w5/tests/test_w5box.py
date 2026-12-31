"""Unit tests of the W5 launcher's pure parts (any OS). The cgroup sequence runs in cgroup_acceptance.py."""
from contextlib import nullcontext
import errno
import json
import os
import sys
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

HERE = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(HERE))
import w5box  # noqa: E402

CPUINFO_9950X = "processor\t: 0\nmodel name\t: AMD Ryzen 9 9950X 16-Core Processor\n"


def fake_sysfs(root: Path, cores: int = 16, ccds: int = 2, smt: bool = True) -> Path:
    """A 9950X-like topology: CPU i and i + cores are siblings; each CCD has its own L3."""
    sys_cpu = root / "cpu"
    total = cores * (2 if smt else 1)
    sys_cpu.mkdir(parents=True)
    (sys_cpu / "online").write_text(f"0-{total - 1}\n")
    per = cores // ccds
    for cpu in range(total):
        core = cpu % cores
        ccd = core // per
        siblings = f"{core},{core + cores}" if smt else f"{core}"
        l3 = f"{ccd * per}-{ccd * per + per - 1}" + (f",{ccd * per + cores}-{ccd * per + per - 1 + cores}" if smt else "")
        (sys_cpu / f"cpu{cpu}" / "topology").mkdir(parents=True)
        (sys_cpu / f"cpu{cpu}" / "topology" / "thread_siblings_list").write_text(siblings + "\n")
        (sys_cpu / f"cpu{cpu}" / "cache" / "index3").mkdir(parents=True)
        (sys_cpu / f"cpu{cpu}" / "cache" / "index3" / "shared_cpu_list").write_text(l3 + "\n")
    return sys_cpu


class CpuListTests(unittest.TestCase):
    def test_round_trip(self):
        self.assertEqual(w5box.parse_cpu_list("0-3,8,10-11\n"), [0, 1, 2, 3, 8, 10, 11])
        self.assertEqual(w5box.format_cpu_list([11, 10, 8, 3, 2, 1, 0]), "0-3,8,10-11")
        self.assertEqual(w5box.format_cpu_list([5]), "5")


class LayoutTests(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.topology = w5box.read_topology(fake_sysfs(Path(self.tmp.name)))

    def tearDown(self):
        self.tmp.cleanup()

    def test_default_two_core_boxes(self):
        layout = w5box.compute_layout(self.topology, 2, 2)
        self.assertEqual(len(layout["boxes"]), 6)
        self.assertEqual(layout["boxes"][0]["cpus"], [2, 3, 18, 19])
        self.assertEqual(layout["boxes"][3]["cpus"], [10, 11, 26, 27])
        self.assertEqual(layout["offbox_cpus"], [0, 1, 8, 9, 16, 17, 24, 25])
        self.assertEqual(layout["threads_per_core"], 2)
        for box in layout["boxes"]:  # every box sits inside one CCD
            self.assertTrue(all(c % 16 < 8 for c in box["cpus"]) or all(c % 16 >= 8 for c in box["cpus"]))

    def test_three_core_option_gives_four_boxes(self):
        layout = w5box.compute_layout(self.topology, 3, 2)
        self.assertEqual([b["cpus"] for b in layout["boxes"]],
                         [[2, 3, 4, 18, 19, 20], [5, 6, 7, 21, 22, 23], [10, 11, 12, 26, 27, 28],
                          [13, 14, 15, 29, 30, 31]])

    def test_positions_hash_is_host_independent_and_shape_sensitive(self):
        again = w5box.read_topology(fake_sysfs(Path(self.tmp.name) / "other"))
        self.assertEqual(w5box.compute_layout(self.topology, 2, 2)["positions_sha256"],
                         w5box.compute_layout(again, 2, 2)["positions_sha256"])
        self.assertNotEqual(w5box.compute_layout(self.topology, 2, 2)["positions_sha256"],
                            w5box.compute_layout(self.topology, 3, 2)["positions_sha256"])

    def test_box_count_limit(self):
        self.assertEqual(len(w5box.compute_layout(self.topology, 2, 2, 3)["boxes"]), 3)
        with self.assertRaises(w5box.Refusal):
            w5box.compute_layout(self.topology, 2, 2, 7)

    def test_host_class(self):
        self.assertEqual(w5box.host_class(CPUINFO_9950X, list(range(32))), "linux-zen5-9950x")
        self.assertEqual(w5box.host_class(CPUINFO_9950X, list(range(16))),
                         "linux-amd-ryzen-9-9950x-16-core-processor")
        self.assertEqual(w5box.host_class("model name : AMD EPYC 7763 64-Core Processor\n", [0, 1, 2, 3]),
                         "linux-amd-epyc-7763-64-core-processor")

    def test_hybrid_topology_threads_per_core_filter(self):
        hybrid = {
            "online": list(range(24)),
            "domains": [
                [[2 * k, 2 * k + 1] for k in range(8)] + [[16 + e] for e in range(8)]
            ],
        }
        with self.assertRaisesRegex(w5box.Refusal, "mix SMT and non-SMT"):
            w5box.compute_layout(hybrid, 2, 2)
        p_layout = w5box.compute_layout(hybrid, 2, 2, threads_per_core=2)
        self.assertEqual(p_layout["threads_per_core"], 2)
        self.assertEqual([b["cpus"] for b in p_layout["boxes"]],
                         [[4, 5, 6, 7], [8, 9, 10, 11], [12, 13, 14, 15]])
        self.assertEqual(p_layout["offbox_cpus"], [0, 1, 2, 3] + list(range(16, 24)))
        self.assertEqual(w5box.detect_plan_layout(p_layout, hybrid), p_layout)
        e_layout = w5box.compute_layout(hybrid, 4, 0, threads_per_core=1)
        self.assertEqual(e_layout["threads_per_core"], 1)
        self.assertEqual([b["cpus"] for b in e_layout["boxes"]],
                         [[16, 17, 18, 19], [20, 21, 22, 23]])
        self.assertEqual(e_layout["offbox_cpus"], list(range(16)))
        self.assertEqual(w5box.detect_plan_layout(e_layout, hybrid), e_layout)
        # Homogeneous hosts keep detecting tampered threads_per_core.
        tampered = dict(w5box.compute_layout(self.topology, 2, 2), threads_per_core=1)
        self.assertNotEqual(w5box.detect_plan_layout(tampered, self.topology)["threads_per_core"], 1)


class GrantLayoutTests(unittest.TestCase):
    """`w5box.py layout --grant`: one box of an explicit SMT-complete CPU set, here across both L3 domains of the
    synthetic two-CCD topology (0-7,16-23 and 8-15,24-31)."""

    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        self.sys_cpu = fake_sysfs(Path(self.tmp.name) / "sys")
        self.topology = w5box.read_topology(self.sys_cpu)
        self.assertEqual(len(self.topology["domains"]), 2)

    def grant(self, text="2-13,18-29"):
        return w5box.compute_grant_layout(self.topology, w5box.parse_grant(text))

    def test_one_box_across_two_domains(self):
        layout = self.grant()
        self.assertEqual(len(layout["boxes"]), 1)
        box = layout["boxes"][0]
        self.assertEqual(box["slot"], 0)
        self.assertEqual(box["cpus"], list(range(2, 14)) + list(range(18, 30)))
        self.assertEqual(box["cores"], [[c, c + 16] for c in range(2, 14)])
        self.assertTrue(any(c < 8 for c in range(2, 14)) and any(c >= 8 for c in range(2, 14)))  # both CCDs
        self.assertEqual(layout["offbox_cpus"], [0, 1, 14, 15, 16, 17, 30, 31])
        self.assertEqual(layout["cores_per_box"], 12)
        self.assertEqual(layout["threads_per_core"], 2)
        self.assertIsNone(layout["offbox_cores_per_domain"])
        self.assertEqual(layout["grant"], "2-13,18-29")
        self.assertEqual(layout["schema"], w5box.LAYOUT_SCHEMA)
        # The grant's text form does not matter: the canonical list is the same layout.
        self.assertEqual(self.grant("18-29,2-7,8-13"), layout)

    def test_detect_plan_layout_rebuilds_the_grant_from_the_live_topology(self):
        layout = self.grant()
        frozen = json.loads(json.dumps(dict(layout, host_class="linux-zen5-9950x")))
        again = w5box.read_topology(fake_sysfs(Path(self.tmp.name) / "other"))
        detected = w5box.detect_plan_layout(frozen, again)
        self.assertEqual(detected, layout)
        self.assertEqual(w5box.layout_identity(frozen), w5box.layout_identity(detected))
        # A host whose topology no longer holds the grant refuses (a CPU of it offline).
        (self.sys_cpu / "online").write_text("0-12,14-31\n")
        with self.assertRaisesRegex(w5box.Refusal, "not online"):
            w5box.detect_plan_layout(frozen, w5box.read_topology(self.sys_cpu))

    def test_grant_identity_differs_from_the_shape_layouts(self):
        layout = self.grant()
        shaped = w5box.compute_layout(self.topology, 6, 2)  # the same cores as two boxes, one per domain
        self.assertNotEqual(w5box.layout_identity(layout), w5box.layout_identity(shaped))
        self.assertNotEqual(layout["positions_sha256"], self.grant("2-7,18-23")["positions_sha256"])
        # A layout without a grant is compared on LAYOUT_KEYS alone, exactly as before.
        plain = w5box.compute_layout(self.topology, 2, 2)
        self.assertNotIn("grant", plain)
        self.assertEqual(w5box.layout_identity(plain), {k: plain[k] for k in w5box.LAYOUT_KEYS})
        self.assertEqual(w5box.detect_plan_layout(plain, self.topology), plain)
        # A plan whose grant was edited (or dropped) no longer matches the detected layout.
        edited = dict(layout, grant="2-13,18-28")
        self.assertNotEqual(w5box.layout_identity(edited), w5box.layout_identity(layout))
        dropped = {k: v for k, v in layout.items() if k != "grant"}
        self.assertNotEqual(w5box.layout_identity(dropped), w5box.layout_identity(layout))

    def test_check_pins_accepts_the_grant_layout_and_refuses_another(self):
        with tempfile.TemporaryDirectory() as tmp:
            binary, config = Path(tmp) / "bin", Path(tmp) / "cfg.json"
            binary.write_bytes(b"x")
            config.write_bytes(b"{}")
            bref = {"path": str(binary), "sha256": w5box.sha256_file(binary)}
            cref = {"path": str(config), "sha256": w5box.sha256_file(config)}
            layout = self.grant()
            plan = {"host_class": "linux-zen5-9950x", "layout": json.loads(json.dumps(layout)),
                    "state_root": tmp, "isolation": "none", "box_slots": [0],
                    "filler": {"argv": [str(binary), "--config", str(config), "--seed", "{seed_root}"],
                               "binary": bref, "config": cref, "memory_max_bytes": 1,
                               "seed_root_template": "w5/filler{j}"}}
            spec = {"box_slot": 0, "arm": "C", "seed_root": "w5/chain1", "binary": bref, "config": cref,
                    "memory_max_bytes": 1, "argv": [str(binary), f"--config={config}", "--seed", "{seed_root}"]}
            w5box.check_pins(plan, "c1", spec, w5box.detect_plan_layout(plan["layout"], self.topology),
                             "linux-zen5-9950x")
            with self.assertRaisesRegex(w5box.Refusal, "box layout differs"):
                w5box.check_pins(plan, "c1", spec, self.grant("2-12,18-28"), "linux-zen5-9950x")
            with self.assertRaisesRegex(w5box.Refusal, "box layout differs"):
                w5box.check_pins(plan, "c1", spec, w5box.compute_layout(self.topology, 6, 2),
                                 "linux-zen5-9950x")

    def test_refusals(self):
        for text, why in (("2-13", "splits physical cores"), ("2-13,18-28", "splits physical cores"),
                          ("2-13,18-29,40", "not online"), ("", "Bad CPU list"), ("2-13;18-29", "Bad CPU list"),
                          ("13-2", "Bad CPU range"), ("-1", "Bad CPU list"), ("2 - 13", "Bad CPU list")):
            with self.subTest(text=text), self.assertRaisesRegex(w5box.Refusal, why):
                self.grant(text)
        hybrid = {"online": list(range(6)), "domains": [[[0, 1], [2, 3], [4], [5]]]}
        with self.assertRaisesRegex(w5box.Refusal, "mix SMT and non-SMT"):
            w5box.compute_grant_layout(hybrid, [2, 3, 4])

    def test_layout_command(self):
        out = Path(self.tmp.name) / "layout.json"
        with patch.object(w5box, "read_topology", return_value=self.topology), \
                patch.object(w5box, "host_class", return_value="linux-zen5-9950x"), \
                patch("sys.stdout"):
            self.assertEqual(w5box.main(["layout", "--grant", "2-13,18-29", "--out", str(out)]), 0)
            doc = json.loads(out.read_text(encoding="utf-8"))
            self.assertEqual(doc, dict(self.grant(), host_class="linux-zen5-9950x"))
            with patch("sys.stderr"):
                self.assertEqual(w5box.main(["layout", "--grant", "2-13,18-29", "--boxes", "1"]),
                                 w5box.EXIT_REFUSED)
            # Without --grant the defaults are as before (two-core boxes, two off-box cores per domain).
            plain = Path(self.tmp.name) / "plain.json"
            self.assertEqual(w5box.main(["layout", "--out", str(plain)]), 0)
            self.assertEqual(json.loads(plain.read_text(encoding="utf-8")),
                             dict(w5box.compute_layout(self.topology, 2, 2), host_class="linux-zen5-9950x"))


class LedgerTests(unittest.TestCase):
    def test_recover_after_missing_final_newline(self):
        for present, final in ((True, 75), (False, 50)):
            with self.subTest(cgroup_present=present), tempfile.TemporaryDirectory() as tmp:
                root = Path(tmp)
                spec = dict(box_slot=0, arm="C", argv=[], binary={}, config={}, memory_max_bytes=1, seed_root="test")
                plan = dict(state_root=str(root / "state"), cgroup_root=str(root / "cgroups"), chains={"c1": spec})

                def supervisor():
                    return w5box.Supervisor(plan, "plan", "c1", None, None, {"boxes": [{"slot": 0}]}, "host", None)

                sup = supervisor()
                ledger = sup.ledger
                ledger.append({"event": "open", "instance": 0, "base_usec": 0})
                ledger.append({"event": "close", "instance": 0, "final_usec": 100, "closed_total_usec": 100})
                ledger.append({"event": "open", "instance": 1, "base_usec": 100, "cgroup_inode": 42})
                ledger.append({"event": "pause", "instance": 1, "seq": 0, "usage_usec": 50})
                original = ledger.path.read_bytes()
                self.assertTrue(original.endswith(b"\n"))
                ledger.path.write_bytes(original[:-1])
                self.assertEqual(ledger.summary()["open"]["instance"], 1)

                with patch.object(sup, "chain_cg") as cg:
                    cg.exists.return_value = present
                    cg.inode.return_value = 42
                    cg.populated.return_value = False
                    cg.usage_usec.return_value = 75
                    cg.keyed.return_value = {}
                    sup.recover()

                recovered = ledger.path.read_bytes()
                for _ in range(2):
                    reopened = supervisor()
                    reopened.recover()
                    self.assertEqual(reopened.ledger.summary(), {
                        "closed_total_usec": 100 + final, "open": None, "next_instance": 2,
                        "unresolved_lower_bounds": [] if present else [1],
                    })
                    self.assertEqual(ledger.path.read_bytes(), recovered)
                close = reopened.ledger.records()[-1]
                self.assertEqual(close["prev_sha256"], w5box.sha256_bytes(original.splitlines()[-1]))
                self.assertEqual(close["final_usec"], final)
                self.assertIs(close["lower_bound"], not present)
                self.assertEqual(recovered, original + w5box.canonical(close) + b"\n")

    def test_append_to_empty_and_terminated_ledger(self):
        with tempfile.TemporaryDirectory() as tmp:
            ledger = w5box.Ledger(Path(tmp) / "ledger.jsonl")
            ledger.path.touch()
            first = ledger.append({"event": "open", "instance": 0, "base_usec": 0})
            self.assertIsNone(first["prev_sha256"])
            self.assertEqual(ledger.path.read_bytes(), w5box.canonical(first) + b"\n")
            # The link covers the original line, including any JSON whitespace.
            raw = json.dumps(first).encode()
            ledger.path.write_bytes(raw + b"\n")
            second = ledger.append({"event": "pause", "instance": 0, "seq": 0, "usage_usec": 50})
            self.assertEqual(second["prev_sha256"], w5box.sha256_bytes(raw))
            self.assertEqual(ledger.path.read_bytes(), raw + b"\n" + w5box.canonical(second) + b"\n")
            self.assertEqual(ledger.records(), [first, second])

    def test_append_refuses_invalid_tail_without_changing_bytes(self):
        with tempfile.TemporaryDirectory() as tmp:
            ledger = w5box.Ledger(Path(tmp) / "ledger.jsonl")
            ledger.append({"event": "open", "instance": 0, "base_usec": 0})
            prefix = ledger.path.read_bytes()
            pause = ledger.append({"event": "pause", "instance": 0, "seq": 0, "usage_usec": 50})
            for name, tail in (("malformed", b"not JSON"), ("truncated", w5box.canonical(pause)[:-1]),
                               ("wrong link", w5box.canonical(dict(pause, prev_sha256="0" * 64)))):
                with self.subTest(name=name):
                    ledger.path.write_bytes(prefix + tail)
                    with self.assertRaises(ValueError):
                        ledger.append({"event": "close", "instance": 0, "final_usec": 75, "closed_total_usec": 75})
                    self.assertEqual(ledger.path.read_bytes(), prefix + tail)

    def test_closed_total_and_hash_chain(self):
        with tempfile.TemporaryDirectory() as tmp:
            ledger = w5box.Ledger(Path(tmp) / "ledger.jsonl")
            ledger.append({"event": "open", "instance": 0, "base_usec": 0})
            ledger.append({"event": "pause", "instance": 0, "seq": 0, "usage_usec": 50})
            ledger.append({"event": "close", "instance": 0, "final_usec": 100, "closed_total_usec": 100})
            ledger.append({"event": "open", "instance": 1, "base_usec": 100})
            summary = ledger.summary()
            self.assertEqual(summary["closed_total_usec"], 100)
            self.assertEqual(summary["next_instance"], 2)
            self.assertEqual(summary["open"]["instance"], 1)
            lines = ledger.path.read_bytes().splitlines()
            lines[1] = lines[1].replace(b"50", b"51")
            ledger.path.write_bytes(b"\n".join(lines) + b"\n")
            with self.assertRaises(ValueError):
                ledger.records()

    def test_bad_base_is_refused(self):
        with tempfile.TemporaryDirectory() as tmp:
            ledger = w5box.Ledger(Path(tmp) / "ledger.jsonl")
            ledger.append({"event": "open", "instance": 0, "base_usec": 0})
            ledger.append({"event": "close", "instance": 0, "final_usec": 100, "closed_total_usec": 100})
            ledger.append({"event": "open", "instance": 1, "base_usec": 0})
            with self.assertRaises(w5box.Refusal):
                ledger.summary()


def throughput_record(binding, identity_b=None):
    box = {"seconds": 100.0, "updates": 10, "ledger_usec": 350_000_000, "identity": {"u10": "aa"}}
    full = [dict(box) for _ in range(binding["boxes"])]
    if identity_b:
        full[-1]["identity"] = identity_b
    return {"schema": w5box.THROUGHPUT_SCHEMA, "binding": binding,
            "phases": [{"concurrent_boxes": 1, "boxes": [dict(box)]},
                       {"concurrent_boxes": binding["boxes"], "boxes": full}]}


class GuardTests(unittest.TestCase):
    binding = {"host_class": "linux-zen5-9950x", "positions_sha256": "p", "cores_per_box": 2, "boxes": 6,
               "arm": "C", "binary_sha256": "b", "config_sha256": "c", "launch_spec_sha256": "l"}

    def test_accepts_serial_and_full_node(self):
        result = w5box.require_throughput(throughput_record(self.binding), self.binding)
        self.assertAlmostEqual(result["full_node_updates_per_second"], 0.6)
        self.assertEqual(result["in_box_cpu_per_wall"], [3.5] * 6)

    def test_refusals(self):
        with self.assertRaises(w5box.Refusal):
            w5box.require_throughput(None, self.binding)
        with self.assertRaises(w5box.Refusal):
            w5box.require_throughput(throughput_record(dict(self.binding, arm="X8")), self.binding)
        with self.assertRaises(w5box.Refusal):
            w5box.require_throughput(throughput_record(self.binding, {"u10": "bb"}), self.binding)
        serial_only = throughput_record(self.binding)
        serial_only["phases"] = serial_only["phases"][:1]
        with self.assertRaises(w5box.Refusal):
            w5box.require_throughput(serial_only, self.binding)

    def test_box_subset_full_phase_is_the_plans_boxes(self):
        binding = dict(self.binding, box_slots=[3, 4, 5])
        record = throughput_record(dict(binding, boxes=3))
        record["binding"] = binding
        for k, box in enumerate(record["phases"][-1]["boxes"]):
            box["slot"] = 3 + k
        result = w5box.require_throughput(record, binding)
        self.assertEqual(len(result["in_box_cpu_per_wall"]), 3)
        elsewhere = json.loads(json.dumps(record))
        elsewhere["phases"][-1]["boxes"][0]["slot"] = 0
        with self.assertRaisesRegex(w5box.Refusal, "box_slots"):  # measured on other boxes than it runs
            w5box.require_throughput(elsewhere, binding)
        with self.assertRaises(w5box.Refusal):  # a whole-layout record does not qualify the subset plan
            whole = throughput_record(self.binding)
            whole["binding"] = binding
            w5box.require_throughput(whole, binding)
        with self.assertRaises(w5box.Refusal):  # nor a subset record the whole-layout plan
            w5box.require_throughput(record, self.binding)

    def test_pins(self):
        with tempfile.TemporaryDirectory() as tmp:
            binary, config = Path(tmp) / "bin", Path(tmp) / "cfg.json"
            binary.write_bytes(b"x")
            config.write_bytes(b"{}")
            bref = {"path": str(binary), "sha256": w5box.sha256_file(binary)}
            cref = {"path": str(config), "sha256": w5box.sha256_file(config)}
            layout = w5box.compute_layout(w5box.read_topology(fake_sysfs(Path(tmp) / "sys")), 2, 2)
            plan = {"host_class": "linux-zen5-9950x", "layout": json.loads(json.dumps(layout)),
                    "state_root": tmp, "isolation": "partition-root",
                    "filler": {"argv": [str(binary), "--config", str(config), "--seed", "{seed_root}"],
                               "binary": bref, "config": cref, "memory_max_bytes": 1,
                               "seed_root_template": "w5/filler{j}"}}
            spec = {"box_slot": 0, "arm": "C", "seed_root": "w5/chain1", "binary": bref, "config": cref,
                    "memory_max_bytes": 1, "argv": [str(binary), f"--config={config}", "--seed", "{seed_root}"]}
            w5box.check_pins(plan, "c1", spec, layout, "linux-zen5-9950x")
            self.assertEqual(w5box.chain_argv(spec, "c1", Path(tmp))[-1], "w5/chain1")
            with self.assertRaises(w5box.Refusal):
                w5box.check_pins(plan, "c1", spec, layout, "linux-other")
            edited = json.loads(json.dumps(plan))
            edited["layout"]["boxes"][0]["cpus"] = [2, 3]  # stale hash field kept: still refused
            with self.assertRaises(w5box.Refusal):
                w5box.check_pins(edited, "c1", spec, layout, "linux-zen5-9950x")
            with self.assertRaises(w5box.Refusal):  # argv[0] must be the pinned binary
                w5box.check_pins(plan, "c1", dict(spec, argv=["/bin/sh"] + spec["argv"][1:]), layout,
                                 "linux-zen5-9950x")
            with self.assertRaises(w5box.Refusal):  # the pinned config must be named
                w5box.check_pins(plan, "c1", dict(spec, argv=[str(binary)]), layout, "linux-zen5-9950x")
            # the throughput binding covers the launch template, not the chain's seeds
            same_arm = dict(spec, seed_root="w5/chain2", box_slot=1)
            self.assertEqual(w5box.throughput_binding(plan, spec), w5box.throughput_binding(plan, same_arm))
            self.assertNotEqual(w5box.throughput_binding(plan, spec),
                                w5box.throughput_binding(plan, dict(spec, argv=spec["argv"] + ["--fast"])))
            # box_slots: the binding names them (absent otherwise) and a chain outside them is refused
            self.assertNotIn("box_slots", w5box.throughput_binding(plan, spec))
            subset = dict(plan, box_slots=[3, 4, 5], isolation="none")
            self.assertEqual(w5box.throughput_binding(subset, spec)["box_slots"], [3, 4, 5])
            w5box.check_pins(subset, "c1", dict(spec, box_slot=4), layout, "linux-zen5-9950x")
            with self.assertRaisesRegex(w5box.Refusal, "box_slots"):
                w5box.check_pins(subset, "c1", spec, layout, "linux-zen5-9950x")
            for bad in ([], [4, 3], [3, 3], [6], [-1], "3"):
                with self.assertRaisesRegex(w5box.Refusal, "box_slots"):
                    w5box.check_pins(dict(subset, box_slots=bad), "c1", dict(spec, box_slot=4), layout,
                                     "linux-zen5-9950x")
            with self.assertRaisesRegex(w5box.Refusal, "isolation none"):  # never a second partition root
                w5box.check_pins(dict(subset, isolation="partition-root"), "c1", dict(spec, box_slot=4), layout,
                                 "linux-zen5-9950x")
            binary.write_bytes(b"y")
            with self.assertRaises(w5box.Refusal):
                w5box.check_pins(plan, "c1", spec, layout, "linux-zen5-9950x")

    def test_plan_schema(self):
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp) / "plan.json"
            path.write_text(json.dumps({"schema": "other"}))
            with self.assertRaises(w5box.Refusal):
                w5box.load_plan(path)
            relative = {"schema": w5box.PLAN_SCHEMA, "host_class": "x", "layout": {}, "cgroup_root": "/sys/fs/cgroup/w5",
                        "state_root": "state", "isolation": "none", "chains": {}, "filler": {}}
            path.write_text(json.dumps(relative))
            with self.assertRaises(w5box.Refusal):  # the trainer's ledger source path must not depend on its cwd
                w5box.load_plan(path)


class NodeStateTests(unittest.TestCase):
    @unittest.skipUnless(sys.platform.startswith("linux"), "the launcher uses Linux no-follow file descriptors")
    def test_read_requires_plain_parent_and_leaf(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            records = root / "records"
            records.mkdir()
            original = records / "sample"
            original.write_bytes(b"sample")
            self.assertEqual(w5box.read_state(original), b"sample")
            (root / "file-alias").symlink_to(original)
            (root / "directory-alias").symlink_to(records, target_is_directory=True)
            for path in (root / "file-alias", root / "directory-alias" / "sample"):
                with self.subTest(path=path), self.assertRaises(w5box.Refusal):
                    w5box.read_state(path)
            self.assertEqual(original.read_bytes(), b"sample")

    @unittest.skipUnless(sys.platform.startswith("linux"), "the supervisor uses Linux flock")
    def test_each_poll_opens_the_node_lock_without_following_links_or_truncating(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            spec = dict(box_slot=0, arm="C", argv=[], binary={}, config={}, memory_max_bytes=1, seed_root="test")
            plan = dict(state_root=str(root / "state"), cgroup_root=str(root / "cgroups"), chains={"c1": spec})
            sup = w5box.Supervisor(plan, "plan", "c1", None, None, {"boxes": [{"slot": 0}]}, "host", None)
            sup.node.lock_path.parent.mkdir()
            sup.node.lock_path.write_bytes(b"existing lock contents")
            sup.follow_node()
            self.assertEqual(sup.node.lock_path.read_bytes(), b"existing lock contents")
            real_open = os.open

            def refuse_link(name, flags, *args, **kwargs):
                if name == "occupancy.lock":
                    self.assertTrue(flags & os.O_NOFOLLOW)
                    self.assertTrue(flags & os.O_RDWR)
                    self.assertFalse(flags & os.O_TRUNC)
                    raise OSError(errno.ELOOP, "link refused by kernel")
                return real_open(name, flags, *args, **kwargs)

            with patch.object(w5box.os, "open", side_effect=refuse_link):
                with self.assertRaisesRegex(w5box.Refusal, "linked state file"):
                    sup.follow_node()
            self.assertEqual(sup.node.lock_path.read_bytes(), b"existing lock contents")

    @unittest.skipUnless(sys.platform.startswith("linux"), "the supervisor uses Linux flock")
    def test_supervisor_poll_refuses_real_lock_symlink_swap_without_truncating_target(self):
        with tempfile.TemporaryDirectory() as tmp, tempfile.TemporaryDirectory() as outside_tmp:
            root = Path(tmp).resolve()
            outside = Path(outside_tmp).resolve()
            kept_checkpoint = outside / "kept-checkpoint.bin"
            kept_payload = b"kept checkpoint bytes from another chain"
            kept_checkpoint.write_bytes(kept_payload)

            spec = dict(box_slot=0, arm="C", argv=[], binary={}, config={}, memory_max_bytes=1, seed_root="test")
            plan = dict(state_root=str(root / "state"), cgroup_root=str(root / "cgroups"), chains={"c1": spec})
            sup = w5box.Supervisor(plan, "plan", "c1", None, None, {"boxes": [{"slot": 0}]}, "host", None)
            sup.node.lock_path.parent.mkdir()
            sup.node.lock_path.write_bytes(b"existing lock contents")

            # First real poll succeeds without truncating occupancy.lock.
            sup.follow_node()
            self.assertEqual(sup.node.lock_path.read_bytes(), b"existing lock contents")

            # Between polls, replace state/occupancy.lock with a real symlink to a file outside the root.
            sup.node.lock_path.unlink()
            sup.node.lock_path.symlink_to(kept_checkpoint)
            with self.assertRaisesRegex(w5box.Refusal, "linked state file"):
                sup.follow_node()
            self.assertEqual(kept_checkpoint.read_bytes(), kept_payload)

            # Replacing the state directory itself with a symlink to an outside directory is also refused.
            outside_state = outside / "other-state"
            outside_state.mkdir()
            outside_lock = outside_state / "occupancy.lock"
            outside_lock.write_bytes(kept_payload)
            state_dir = sup.node.lock_path.parent
            state_dir.rename(root / "state-original")
            state_dir.symlink_to(outside_state, target_is_directory=True)
            with self.assertRaisesRegex(w5box.Refusal, "state directory requires plain directories"):
                sup.follow_node()
            self.assertEqual(outside_lock.read_bytes(), kept_payload)

    @unittest.skipUnless(sys.platform.startswith("linux"), "the supervisor uses Linux flock")
    def test_nonblocking_box_lock_keeps_its_contents_and_exclusivity(self):
        with tempfile.TemporaryDirectory() as tmp:
            lock = Path(tmp) / "box0.lock"
            lock.write_bytes(b"box 0")
            with w5box.flock(lock, "box"):
                with self.assertRaisesRegex(w5box.Refusal, "held by another supervisor"):
                    w5box.flock(lock, "box")
            with w5box.flock(lock, "box"):
                self.assertEqual(lock.read_bytes(), b"box 0")

    def test_failed_atomic_publish_retains_state_and_cleans_temporary(self):
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp) / "state" / "owner.json"
            w5box.write_json_atomic(path, {"owner": 1}, durable=True)
            with patch.object(w5box.os, "replace", side_effect=OSError(errno.ENOSPC, "full")):
                with self.assertRaises(OSError):
                    w5box.write_json_atomic(path, {"owner": 2}, durable=True)
            self.assertEqual(path.read_bytes(), b'{\n  "owner": 1\n}\n')
            self.assertEqual(list(path.parent.iterdir()), [path])

    def test_enforcement_skips_cgroup_removed_during_kernfs_read(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            state_root, cgroup_root = root / "state", root / "cgroups"
            chain = cgroup_root / "box0" / "chain"
            chain.mkdir(parents=True)
            (chain / "cgroup.procs").touch()
            node = w5box.NodeLog(state_root)
            node.append({"event": "node-freeze", "reason": "operator hold"})
            plan = {"state_root": state_root, "cgroup_root": cgroup_root}

            # The path was found, but Linux invalidated the open kernfs node.
            with patch.object(node, "locked", nullcontext), patch.object(
                    w5box.Cgroup, "read", side_effect=OSError(errno.ENODEV, "No such device")):
                state = w5box.enforce_node(plan, node, "test")

            self.assertTrue(state["frozen"])
            records, _ = node.read()
            self.assertEqual(records[-1]["event"], "enforced")
            self.assertTrue(records[-1]["frozen"])
            self.assertEqual(records[-1]["changed"], [])

    def test_box_subset_plan_enforces_only_its_own_boxes(self):
        """A plan with box_slots never freezes a chain in a box it does not own (another plan's)."""
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            state_root, cgroup_root = root / "state", root / "cgroups"
            for k in (0, 3):
                chain = cgroup_root / f"box{k}" / "chain"
                chain.mkdir(parents=True)
                (chain / "cgroup.procs").touch()
                (chain / "cgroup.events").write_text("populated 1\nfrozen 0\n")
            node = w5box.NodeLog(state_root)
            node.append({"event": "node-freeze", "reason": "operator hold"})
            layout = {"boxes": [{"slot": k, "cpus": [k]} for k in range(6)]}
            frozen = []

            def freeze(cg, on, timeout=None):
                frozen.append((cg.path.parent.name, on))
            with patch.object(node, "locked", nullcontext), patch.object(w5box.Cgroup, "freeze", freeze):
                w5box.enforce_node({"state_root": state_root, "cgroup_root": cgroup_root, "layout": layout,
                                    "box_slots": [3, 4, 5], "isolation": "none"}, node, "test")
                self.assertEqual(frozen, [("box3", True)])
                frozen.clear()
                w5box.enforce_node({"state_root": state_root, "cgroup_root": cgroup_root, "layout": layout},
                                   node, "test")  # without box_slots: every box, as before
                self.assertEqual(frozen, [("box0", True), ("box3", True)])

    def test_a_nested_plan_root_is_outside_the_parent_plans_enforcement(self):
        """The running plan (root w5, no box_slots) never sees chains of a plan rooted at w5/forks."""
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            state_root, cgroup_root = root / "state", root / "w5"
            chain = cgroup_root / "forks" / "box3" / "chain"
            chain.mkdir(parents=True)
            (chain / "cgroup.procs").write_text("123\n")
            (chain / "cgroup.events").write_text("populated 1\nfrozen 0\n")
            node = w5box.NodeLog(state_root)
            node.append({"event": "node-freeze", "reason": "operator hold"})
            frozen = []
            with patch.object(node, "locked", nullcontext), \
                    patch.object(w5box.Cgroup, "freeze", lambda cg, on, timeout=None: frozen.append(cg.path)):
                w5box.enforce_node({"state_root": state_root, "cgroup_root": cgroup_root}, node, "test")
            self.assertEqual(frozen, [])

    def test_a_box_used_by_another_plan_is_refused(self):
        with tempfile.TemporaryDirectory() as tmp:
            w5 = Path(tmp) / "w5"
            for path, procs, cpus in (("box3/chain", "123\n", "10-11,26-27"), ("box4/chain", "", "12-13,28-29"),
                                      ("box0/chain", "9\n", "2-3,18-19"), ("forks/box3/chain", "77\n", "10-11,26-27")):
                (w5 / path).mkdir(parents=True)
                (w5 / path / "cgroup.procs").write_text(procs)
                (w5 / path / "cpuset.cpus.effective").write_text(cpus + "\n")
            root = w5box.Cgroup(w5 / "forks")
            self.assertEqual(w5box.foreign_cpu_users(root, [10, 11, 26, 27]), [str(w5 / "box3" / "chain")])
            self.assertEqual(w5box.foreign_cpu_users(root, [12, 13, 28, 29]), [])  # an empty old box is free
            plan = {"layout": {"boxes": [{"slot": k} for k in range(6)]}, "box_slots": [3, 4], "isolation": "none"}
            with self.assertRaisesRegex(w5box.Refusal, "in use outside this plan"):
                w5box.require_box_free(plan, root, {"slot": 3, "cpus": [10, 11, 26, 27]})
            w5box.require_box_free(plan, root, {"slot": 4, "cpus": [12, 13, 28, 29]})
            w5box.require_box_free({}, root, {"slot": 3, "cpus": [10, 11, 26, 27]})  # whole-layout plans: unchanged

    def test_populated_propagates_other_io_errors(self):
        cgroup = w5box.Cgroup("unused-cgroup")
        for code in (errno.EACCES, errno.EIO):
            with self.subTest(errno=code):
                failure = OSError(code, "read failed")
                with patch.object(cgroup, "read", side_effect=failure):
                    with self.assertRaises(OSError) as raised:
                        cgroup.populated()
                self.assertIs(raised.exception, failure)

    def test_enforcement_skips_chain_that_vanishes_after_exists(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            state_root, cgroup_root = root / "state", root / "cgroups"
            vanished = cgroup_root / "box0" / "chain"
            vanished.mkdir(parents=True)
            procs, events = vanished / "cgroup.procs", vanished / "cgroup.events"
            procs.touch()
            events.write_text("populated 0\nfrozen 0\n")
            node = w5box.NodeLog(state_root)
            plan = {"state_root": state_root, "cgroup_root": cgroup_root}
            exists = w5box.Cgroup.exists

            def remove_after_exists(cgroup):
                present = exists(cgroup)
                if cgroup.path == vanished and present:
                    procs.unlink()
                    events.unlink()
                    vanished.rmdir()
                return present

            with patch.object(node, "locked", nullcontext), patch.object(w5box.Cgroup, "exists", remove_after_exists):
                w5box.enforce_node(plan, node, "test")

            self.assertFalse(vanished.exists())
            records, _ = node.read()
            self.assertEqual(records[-1]["event"], "enforced")
            self.assertEqual(records[-1]["changed"], [])

    def test_outages_faults_restorations_and_operator_freeze(self):
        state = w5box.NodeLog.state
        log = [{"event": "outage-start", "id": "o1", "box_slot": 1, "unix": 1}]
        self.assertTrue(state(log)["frozen"])  # frozen from the first loss of occupancy, before any fault
        log += [{"event": "fault", "outage_id": "o1", "box_slot": 1}, {"event": "escalate", "outage_id": "o1"},
                {"event": "refill-failed", "outage_id": "o1", "box_slot": 1}]
        self.assertTrue(state(log)["frozen"])
        log += [{"event": "restored", "outage_id": "o1", "box_slot": 1}]
        st = state(log)
        self.assertFalse(st["frozen"])
        self.assertEqual(st["escalated"], ["o1"])
        log += [{"event": "outage-start", "id": "o2", "box_slot": 1, "unix": 2},
                {"event": "outage-start", "id": "o3", "box_slot": 3, "unix": 3},
                {"event": "restored", "outage_id": "o2", "box_slot": 1}]
        self.assertEqual(sorted(state(log)["open_outages"]), [3])
        log += [{"event": "restored", "outage_id": "o3", "box_slot": 3}, {"event": "node-freeze", "reason": "x"}]
        self.assertTrue(state(log)["frozen"])
        log += [{"event": "node-thaw", "reason": "x"}]
        self.assertFalse(state(log)["frozen"])
        self.assertTrue(state(log, torn=True)["frozen"])  # a torn tail keeps the node frozen
        log += [{"event": "torn-tail-repaired", "bytes": 12}]
        self.assertTrue(state(log)["frozen"])  # the lost event may have been a fault: held until an operator thaw
        log += [{"event": "node-thaw", "reason": "checked"}]
        self.assertFalse(state(log)["frozen"])


if __name__ == "__main__":
    unittest.main()
