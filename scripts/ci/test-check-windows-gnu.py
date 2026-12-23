"""Exercise the single Windows GNU check with a fake Cargo and no cross toolchain, and
hold the socket gate to the part of the hostname gate that check cannot compile."""

from pathlib import Path
import re
import subprocess
import tempfile
import tomllib
import unittest

ROOT = Path(__file__).resolve().parents[2]
WRAPPER = "scripts/ci/check-windows-gnu.sh"
TARGET = "x86_64-pc-windows-gnu"


class WindowsGnuCheck(unittest.TestCase):
    def test_one_setup_in_the_cross_check_job(self):
        workflow = (ROOT / ".github/workflows/rust.yml").read_text(encoding="utf-8")
        job = workflow.split("\n  cross-check:\n", 1)[1].split("\n  socket-gate:\n", 1)[0]
        calls = [line.strip() for line in job.splitlines() if line.strip().startswith("cross_windows ")]
        self.assertEqual(len(calls), 1, calls)
        self.assertRegex(
            job,
            rf'{TARGET}\)\s+cross_windows "bash \./{re.escape(WRAPPER)}" /cross-target\s*;;',
        )

    def run_check(self, args, status=0):
        with tempfile.TemporaryDirectory() as folder:
            root = Path(folder)
            # Only the stub is on PATH, even on a runner with Rust installed.
            cargo = root / "cargo"
            cargo.write_text(
                r"""#!/bin/bash
printf '[%s]' "$@" >> calls
printf '\n' >> calls
exit "$CARGO_STATUS"
""",
                encoding="utf-8",
            )
            cargo.chmod(0o755)
            log = root / "calls"
            log.touch()
            result = subprocess.run(
                ["/bin/bash", ROOT / WRAPPER, *args],
                cwd=root,
                env={"PATH": folder, "CARGO_STATUS": str(status)},
                stdout=subprocess.PIPE,
                stderr=subprocess.STDOUT,
                text=True,
                timeout=10,
            )
            return result, log.read_text(encoding="utf-8").splitlines()

    def test_one_command_checks_every_target_and_its_exit_status_is_the_answer(self):
        for status in (0, 37, 101):
            with self.subTest(status=status):
                result, calls = self.run_check(["--target", TARGET], status)
                self.assertEqual(result.returncode, status, result.stdout)
                # Every target, so test code is compiled; no lint may be allowed again
                # after the two that are denied, because the last flag wins.
                self.assertEqual(calls, [
                    f"[clippy][--workspace][--all-targets][--keep-going][--locked][--target][{TARGET}]"
                    "[--][-A][clippy::all][-D][clippy::correctness][-D][clippy::disallowed_methods]",
                ])

    def test_the_hostname_method_is_disallowed_in_both_configurations(self):
        # Each check denies what its own clippy.toml lists, so an entry lost from one
        # would pass every call that only that check compiles: test code in the first,
        # and in the second the branches the tests' features turn off.
        for conf in ("clippy.toml", "scripts/clippy-non-inheritable/clippy.toml"):
            with self.subTest(conf=conf):
                listed = tomllib.loads((ROOT / conf).read_text(encoding="utf-8"))["disallowed-methods"]
                self.assertIn("sys_info::hostname", [entry["path"] for entry in listed])

    def test_the_socket_gate_compiles_shipped_code_on_every_pull_request(self):
        workflow = (ROOT / ".github/workflows/rust.yml").read_text(encoding="utf-8")
        job = workflow.split("\n  socket-gate:\n", 1)[1].split("\n  lib-tests:\n", 1)[0]
        self.assertEqual(
            [line.strip() for line in job.splitlines() if line.strip().startswith("if: ")],
            ["if: ${{ !cancelled() && github.event_name != 'schedule' && needs.changes.outputs.website_only != 'true' }}"],
        )
        self.assertIn(
            '\n          cross_windows "./scripts/check-non-inheritable-sockets.sh" /cross-target\n', job)
        # `--lib --bins` and no test target, or Cargo turns on the features of the
        # dev-dependencies and the branches this gate is asked to hold are gone.
        gate = (ROOT / "scripts/clippy-non-inheritable/gate.py").read_text(encoding="utf-8")
        command = gate.split("    cmd = [\n", 1)[1].split("\n    ]\n", 1)[0]
        self.assertEqual(re.sub(r"\s+", " ", command).strip(), (
            '"cargo", "clippy", "--workspace", "--lib", "--bins", "--locked", "--release", '
            '"--keep-going", "--message-format=json", *cargo_args, '
            '"--", "-A", "clippy::all", "-D", "clippy::correctness", "--force-warn", LINT,'
        ))

    def test_an_unexpected_target_never_runs_cargo(self):
        for args in ([], ["--target"], ["--target", "x86_64-unknown-linux-gnu"],
                     ["--target", TARGET, "--release"]):
            with self.subTest(args=args):
                result, calls = self.run_check(args)
                self.assertEqual(result.returncode, 2, result.stdout)
                self.assertEqual(calls, [])


if __name__ == "__main__":
    unittest.main()
