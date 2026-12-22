"""Every integration binary runs in exactly one shard, and the shards balance."""

from pathlib import Path
import re
import runpy
import subprocess
import sys
import unittest

ROOT = Path(__file__).resolve().parents[2]
DEALER = ROOT / "scripts/ci/deal-integration-shards.py"
# Every file Cargo turns into a target, plus one that nobody has timed.
NAMES = sorted({path.stem for path in ROOT.glob("crates/*/tests/*.rs")} | {"nobody_timed_this"})


def run(names, *args):
    return subprocess.run(
        [sys.executable, "-IB", str(DEALER), *map(str, args)],
        input="".join(f"{name}\n" for name in names), capture_output=True, text=True, timeout=30,
    )


def deal(names, shards):
    hands = []
    for shard in range(1, shards + 1):
        result = run(names, shard, shards)
        if result.returncode:
            raise AssertionError(result.stderr)
        hands.append(result.stdout.split())
    return hands


class DealIntegrationShards(unittest.TestCase):
    def setUp(self):
        self.table = runpy.run_path(str(DEALER))
        self.assertGreater(len(NAMES), 300)

    def test_the_shards_hold_every_binary_once(self):
        for shards in (1, 2, 3, 4):
            with self.subTest(shards=shards):
                hands = deal(NAMES, shards)
                self.assertEqual(sorted(sum(hands, [])), NAMES)
                self.assertTrue(all(hands), "an empty shard would run every test in the workspace")

    def test_main_runs_everything_in_one_job(self):
        self.assertEqual(deal(NAMES, 1), [NAMES])

    def test_the_deal_does_not_depend_on_the_order_read(self):
        self.assertEqual(deal(NAMES, 3), deal(NAMES[::-1], 3))

    def test_an_unknown_binary_costs_the_default(self):
        seconds = self.table["seconds"]
        self.assertEqual(seconds("nobody_timed_this"), self.table["LINK"] + self.table["DEFAULT"])
        # And a line in the table is read: each says more than the default would.
        for name, recorded in self.table["SECONDS"].items():
            self.assertEqual(seconds(name), self.table["LINK"] + recorded)
            self.assertGreater(recorded, self.table["DEFAULT"], name)
        # New binaries spread over the shards instead of piling onto one.
        fresh = [f"new_{i:03}" for i in range(90)]
        counts = [sum(name in fresh for name in hand) for hand in deal(NAMES + fresh, 3)]
        self.assertGreater(min(counts), 15, counts)

    def test_no_shard_carries_much_more_than_another(self):
        loads = [start + sum(map(self.table["seconds"], hand))
                 for start, hand in zip(self.table["STARTS"], deal(NAMES, 3), strict=True)]
        self.assertLess(max(loads) - min(loads), 10, loads)
        self.assertEqual(len(self.table["STARTS"]), 3)

    def test_a_weighted_binary_still_exists(self):
        self.assertEqual(sorted(set(self.table["SECONDS"]) - set(NAMES)), [], "delete these lines")

    def test_a_deal_that_cannot_be_right_is_refused(self):
        for names, args in ((NAMES, (0, 3)), (NAMES, (4, 3)), (NAMES, (1,)), (NAMES, ("one", 3)),
                            ([], (1, 1)), (["a"], (1, 3)), (["a", "a"], (1, 1)), (["a b"], (1, 1))):
            with self.subTest(names=names[:2], args=args):
                result = run(names, *args)
                self.assertNotEqual(result.returncode, 0)
                self.assertEqual(result.stdout, "")

    def test_the_workflow_deals_with_this_script(self):
        workflow = (ROOT / ".github/workflows/rust.yml").read_text(encoding="utf-8")
        step = workflow.split("- name: cargo test (integration binaries, no network)\n", 1)[1]
        step = step.split("\n      - name:", 1)[0]
        # An assignment, so a refusal stops the step under `set -e`; a process
        # substitution would hand Cargo an empty list, and it would run it all.
        self.assertRegex(step, r'(?m)^ +mine=\$\(printf .*\| python3 -IB scripts/ci/deal-integration-shards\.py "\$SHARD" "\$SHARDS"\)$')
        self.assertNotRegex(step, re.escape("% SHARDS"))


if __name__ == "__main__":
    unittest.main()
