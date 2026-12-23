"""Run the macOS workspace step with only shell builtins: what it runs, and that a failure stays one."""

from pathlib import Path
import subprocess
import unittest


STUBS = """
sysctl() { echo "sysctl $*"; [[ -n $SWAP ]]; }
timed() { echo "timed $*"; return "$STATUS"; }
"""


class MacWorkspace(unittest.TestCase):
    def test_workspace_step(self):
        workflow = (Path(__file__).resolve().parents[2] / ".github/workflows/rust.yml").read_text()
        mac = workflow.split("\n  test-macos:\n")[1].split("\n  test-windows:\n")[0]
        step = mac.split("name: cargo test (workspace, lib + bins)")[1].split("\n\n")[0]
        self.assertIn("steps.suite.outputs.full == 'true'", step)
        self.assertIn('BIOROUTER_DISABLE_KEYRING: "true"', step)
        self.assertIn("shell: bash", step)
        self.assertIn("/usr/bin/time -l ", step)
        script = step.split("run: |")[1].replace("/usr/bin/time -l ", "timed ")
        # No --jobs: fewer compilers at once has not been measured on this runner.
        expected = [
            "sysctl vm.swapusage",
            "timed cargo test --workspace --lib --bins --locked --no-fail-fast --timings",
            "sysctl vm.swapusage",
        ]
        for status, swap in [(0, "yes"), (37, "yes"), (0, ""), (37, "")]:
            with self.subTest(status=status, swap=swap):
                env = {"PATH": "/nonexistent", "STATUS": str(status), "SWAP": swap}
                result = subprocess.run(["/bin/bash", "-eo", "pipefail", "-c", STUBS + script],
                                        env=env, capture_output=True, text=True, timeout=10)
                self.assertEqual(result.returncode, status, result.stderr)
                self.assertEqual(result.stdout.splitlines(), expected)


if __name__ == "__main__":
    unittest.main()
