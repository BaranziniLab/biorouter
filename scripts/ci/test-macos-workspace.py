"""Run the macOS workspace step with only shell builtins and stubbed host sizes."""

from pathlib import Path
import subprocess
import unittest


STUBS = """
sysctl() {
  case "$*" in
    "-n hw.memsize") [[ -n $RAM ]] && echo "$RAM" ;;
    "-n hw.logicalcpu") echo "$CPUS" ;;
    *) return 1 ;;
  esac
}
timed() { echo "timed $*"; return "$STATUS"; }
"""


class MacWorkspace(unittest.TestCase):
    def test_workspace_step(self):
        workflow = (Path(__file__).resolve().parents[2] / ".github/workflows/rust.yml").read_text()
        mac = workflow.split("\n  test-macos:\n")[1].split("\n  test-windows:\n")[0]
        step = mac.split("name: cargo test (workspace, lib + bins)")[1].split("\n\n")[0]
        self.assertIn("steps.suite.outputs.full == 'true'", step)
        self.assertIn('BIOROUTER_DISABLE_KEYRING: "true"', step)
        self.assertIn("/usr/bin/time -l ", step)
        script = step.split("run: |")[1].replace("/usr/bin/time -l ", "timed ")
        expected = "timed cargo test --workspace --lib --bins --locked --no-fail-fast --timings"
        for gib, cpus, extra, status in [(7, 3, " --jobs 2", 0), (8, 4, " --jobs 2", 37),
                                         (16, 4, "", 0), (7, 1, "", 0), (None, 3, "", 0)]:
            with self.subTest(gib=gib, cpus=cpus):
                env = {"PATH": "/nonexistent", "RAM": str(gib * 2**30) if gib else "",
                       "CPUS": str(cpus), "STATUS": str(status)}
                result = subprocess.run(["/bin/bash", "-eo", "pipefail", "-c", STUBS + script],
                                        env=env, capture_output=True, text=True, timeout=10)
                self.assertEqual(result.returncode, status, result.stderr)
                calls = [line for line in result.stdout.splitlines() if line.startswith("timed ")]
                self.assertEqual(calls, [expected + extra])


if __name__ == "__main__":
    unittest.main()
