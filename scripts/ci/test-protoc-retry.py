"""Keep the Rust build's single protoc retry local to the failed setup step."""

from pathlib import Path
import re
import unittest


class ProtocRetry(unittest.TestCase):
    def test_only_the_first_attempt_can_fail(self):
        path = Path(__file__).resolve().parents[2] / ".github/workflows/rust.yml"
        workflow = path.read_text(encoding="utf-8")
        for job in ("lib-tests", "integration", "test-macos", "test-windows"):
            with self.subTest(job=job):
                body = workflow.split(f"\n  {job}:\n", 1)[1]
                steps = re.split(r"\n  \S", body, maxsplit=1)[0].split("\n      - ")
                indices = [i for i, step in enumerate(steps) if "uses: arduino/setup-protoc@" in step]
                self.assertEqual(len(indices), 2)
                first, retry = indices
                self.assertEqual(retry, first + 1)
                self.assertIn("\n        id: install_protoc\n", steps[first])
                self.assertIn("\n        continue-on-error: true\n", steps[first])
                self.assertIn(
                    "        if: ${{ !cancelled() && steps.install_protoc.outcome == 'failure' }}",
                    steps[retry].splitlines(),
                )
                self.assertNotIn("continue-on-error:", steps[retry])
                self.assertEqual(steps[first].split("uses: ")[1].strip(), steps[retry].split("uses: ")[1].strip())


if __name__ == "__main__":
    unittest.main()
