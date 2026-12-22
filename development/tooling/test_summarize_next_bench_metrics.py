import json
import unittest

from summarize_next_bench_metrics import summarize


def row(kind, **fields):
    return {
        "kind": kind,
        "os": "linux",
        "profile": "S",
        "load": "R0",
        "part_bytes": 65536,
        "variant": "separate",
        "repeat": 1,
        **fields,
    }


def report(*rows):
    return summarize(map(json.dumps, rows))["cells"]


class BenchMetricsTests(unittest.TestCase):
    def test_percentiles_and_throughput_from_samples_and_windows(self):
        cell, = report(
            row("run", window_ns=1_000_000_000),
            row("run", repeat=2, window_ns=3_000_000_000),
            row("op", repeat=2, op="read", status="ok", elapsed_ns=1000),
            *(row("op", op="read", status="ok", elapsed_ns=n) for n in range(1, 100)),
        )
        first, second = [repeat["operations"]["read"] for repeat in cell["repeats"]]
        pooled = cell["pooled"]["operations"]["read"]
        self.assertEqual(first["latency_ns"]["elapsed"]["p99"], 99)
        self.assertTrue(first["latency_ns"]["elapsed"]["p99_under_100"])
        self.assertEqual(second["latency_ns"]["elapsed"]["p99"], 1000)
        self.assertEqual(pooled["latency_ns"]["elapsed"], {
            "n": 100, "max": 1000, "p50": 50, "p95": 95, "p99": 99, "p99_under_100": False,
        })
        self.assertEqual(pooled["successful_per_s"], 25)

    def test_grouping_uses_all_cell_dimensions(self):
        cells = report(
            row("run"), row("run", os="windows"), row("run", profile="M"),
            row("run", load="RP"), row("run", part_bytes=262144), row("run", variant="shared"),
        )
        self.assertEqual(len(cells), 6)
        self.assertTrue(all(len(cell["repeats"]) == 1 for cell in cells))

    def test_failures_stay_visible_and_ack_is_separate_from_delivery(self):
        cell, = report(
            row("run"),
            row("op", op="publish_ack", status="ok", elapsed_ns=30, send_ns=10),
            row("op", op="publish_delivery", status="timeout", elapsed_ns=10_000_000_000),
            row("op", op="publish_delivery", status="lost"),
        )
        operations = cell["pooled"]["operations"]
        delivery = operations["publish_delivery"]
        self.assertEqual(delivery["errors"], 2)
        self.assertEqual(delivery["counts"]["lost"], 1)
        self.assertEqual(delivery["counts"]["timeout"], 1)
        self.assertEqual(delivery["timeout_ns"]["min"], 10_000_000_000)
        self.assertIsNone(delivery["latency_ns"]["elapsed"]["p99"])
        self.assertEqual(operations["publish_ack"]["latency_ns"]["send_to_end"]["p50"], 20)

    def test_memory_is_per_role_and_repeat_and_separates_hwm(self):
        cell, = report(
            row("run"), row("run", repeat=2),
            row("mem", role="router", phase="idle", at_ns=0, rss_bytes=100),
            row("mem", role="router", phase="sample", at_ns=1, rss_bytes=200),
            row("mem", role="router", phase="drain", at_ns=2, rss_bytes=120, hwm_bytes=500),
            row("mem", role="client", phase="idle", at_ns=0, rss_bytes=1000),
            row("mem", repeat=2, role="router", phase="sample", at_ns=1, rss_bytes=300),
        )
        first, second = cell["repeats"]
        self.assertEqual(first["memory"]["router"], {
            "sample_count": 1, "idle_bytes": 100, "sampled_peak_bytes": 200,
            "peak_over_idle_bytes": 100, "drain_bytes": 120, "drain_over_idle_bytes": 20,
            "lifetime_hwm_bytes": 500,
        })
        self.assertIsNone(first["memory"]["client"]["sampled_peak_bytes"])
        self.assertIsNone(second["memory"]["router"]["peak_over_idle_bytes"])
        self.assertNotIn("memory", cell["pooled"])

    def test_deterministic_cases_have_no_percentiles(self):
        for load in ("F", "boundary"):
            with self.subTest(load=load):
                cell, = report(
                    row("run", load=load),
                    row("op", load=load, op="read", status="ok", first_ns=2, elapsed_ns=5),
                )
                latency = cell["pooled"]["operations"]["read"]["latency_ns"]
                self.assertEqual(latency, {
                    "first": {"n": 1, "max": 2}, "elapsed": {"n": 1, "max": 5},
                })

    def test_invalid_timeout_and_offsets(self):
        with self.assertRaisesRegex(ValueError, r"line 2: elapsed_ns"):
            report(row("run"), row("op", op="read", status="timeout", elapsed_ns=5))
        with self.assertRaisesRegex(ValueError, r"line 2: .*chronological order"):
            report(row("run"), row("op", op="read", status="ok", elapsed_ns=5, first_ns=6))


if __name__ == "__main__":
    unittest.main()
