"""Exercise both Windows GNU checks with a fake Cargo and no cross toolchain."""

from pathlib import Path
import re
import subprocess
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[2]
WRAPPER = "scripts/ci/check-windows-gnu.sh"
TARGET = "x86_64-pc-windows-gnu"


class WindowsGnuChecks(unittest.TestCase):
    def test_one_setup_in_the_cross_check_job(self):
        workflow = (ROOT / ".github/workflows/rust.yml").read_text(encoding="utf-8")
        job = workflow.split("\n  cross-check:\n", 1)[1].split("\n  socket-gate:\n", 1)[0]
        calls = [line.strip() for line in job.splitlines() if line.strip().startswith("cross_windows ")]
        self.assertEqual(len(calls), 1, calls)
        self.assertRegex(
            job,
            rf'{TARGET}\)\s+cross_windows "bash \./{re.escape(WRAPPER)}" /cross-target\s*;;',
        )

    def run_checks(self, args, check=0, hostname=0):
        with tempfile.TemporaryDirectory() as folder:
            root = Path(folder)
            # Only the stub is on PATH, even on a runner with Rust installed.
            cargo = root / "cargo"
            cargo.write_text(
                r"""#!/bin/bash
printf '[%s]' "$@" >> calls
printf '\n' >> calls
case "$1" in
  check) exit "$CHECK_STATUS" ;;
  clippy) exit "$HOSTNAME_STATUS" ;;
  *) exit 127 ;;
esac
""",
                encoding="utf-8",
            )
            cargo.chmod(0o755)
            log = root / "calls"
            log.touch()
            result = subprocess.run(
                ["/bin/bash", ROOT / WRAPPER, *args],
                cwd=root,
                env={"PATH": folder, "CHECK_STATUS": str(check), "HOSTNAME_STATUS": str(hostname)},
                stdout=subprocess.PIPE,
                stderr=subprocess.STDOUT,
                text=True,
                timeout=10,
            )
            return result, log.read_text(encoding="utf-8").splitlines()

    def test_both_commands_run_and_report_their_own_exit_status(self):
        for check, hostname in [(0, 0), (37, 0), (0, 43), (37, 43)]:
            with self.subTest(check=check, hostname=hostname):
                result, calls = self.run_checks(["--target", TARGET], check, hostname)
                self.assertEqual(result.returncode, check or hostname, result.stdout)
                self.assertEqual(calls, [
                    f"[check][--workspace][--all-targets][--locked][--target][{TARGET}]",
                    f"[clippy][--workspace][--lib][--bins][--locked][--target][{TARGET}]"
                    "[--][-D][clippy::disallowed_methods]",
                ])
                self.assertIn(f"cargo check={check}, hostname clippy={hostname}", result.stdout)
                self.assertEqual(result.stdout.count("::error::"), bool(check) + bool(hostname))

    def test_an_unexpected_target_never_runs_cargo(self):
        for args in ([], ["--target"], ["--target", "x86_64-unknown-linux-gnu"],
                     ["--target", TARGET, "--release"]):
            with self.subTest(args=args):
                result, calls = self.run_checks(args)
                self.assertEqual(result.returncode, 2, result.stdout)
                self.assertEqual(calls, [])


if __name__ == "__main__":
    unittest.main()
