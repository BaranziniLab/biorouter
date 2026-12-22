"""Every library's unit tests run in exactly one part of a pull request's `lib-tests` job."""

import json
import os
from pathlib import Path
import re
import subprocess
import tempfile
import tomllib
import unittest

ROOT = Path(__file__).resolve().parents[2]
RUNNER = ROOT / "scripts/ci/run-lib-part.sh"
RUNNER_VARIABLE = "CARGO_TARGET_X86_64_UNKNOWN_LINUX_GNU_RUNNER"


def libraries():
    """The name of each workspace member that has a library, as Cargo finds them."""
    workspace = tomllib.loads((ROOT / "Cargo.toml").read_text(encoding="utf-8"))["workspace"]
    names = []
    for pattern in workspace["members"]:
        for folder in sorted(ROOT.glob(pattern)):
            manifest = folder / "Cargo.toml"
            if not manifest.is_file():
                continue
            package = tomllib.loads(manifest.read_text(encoding="utf-8"))
            if "lib" in package or (folder / "src/lib.rs").is_file():
                names.append(package["package"]["name"])
    return names


def job():
    workflow = (ROOT / ".github/workflows/rust.yml").read_text(encoding="utf-8")
    return workflow, workflow.split("\n  lib-tests:\n", 1)[1].split("\n  integration:\n", 1)[0]


def parts():
    """The parts a pull request runs, and those every other event runs."""
    [line] = re.findall(r"(?m)^        part: (.*)$", job()[1])
    pull_request, otherwise = re.fullmatch(
        r"\$\{\{ fromJSON\(github\.event_name == 'pull_request' && '(\[.*?\])' \|\| '(\[.*?\])'\) \}\}", line
    ).groups()
    return json.loads(pull_request), json.loads(otherwise)


class RunLibPart(unittest.TestCase):
    def run_part(self, part, crate, status=0):
        """What the runner does with a crate's test binary: did it start, and what came back."""
        with tempfile.TemporaryDirectory() as folder:
            binary = Path(folder) / "a test binary"
            binary.write_text('#!/bin/bash\nprintf "[%s]" "$@" > "$0.ran"\nexit "$STATUS"\n', encoding="utf-8")
            binary.chmod(0o755)
            env = {"PATH": os.environ["PATH"], "STATUS": str(status)}
            if part is not None:
                env["LIB_PART"] = part
            if crate is not None:
                env["CARGO_PKG_NAME"] = crate
            result = subprocess.run(
                [RUNNER, binary, "--test-threads=2", "a b"],
                env=env, capture_output=True, text=True, timeout=10,
            )
            ran = Path(f"{binary}.ran")
            return ran.read_text(encoding="utf-8") if ran.exists() else None, result

    def ran(self, part, crate):
        arguments, result = self.run_part(part, crate)
        self.assertEqual(result.returncode, 0, result.stderr)
        if arguments is None:
            self.assertIn(f"not run here: {crate},", result.stdout)
        else:
            self.assertEqual(arguments, "[--test-threads=2][a b]")
        return arguments is not None

    def test_every_library_runs_in_exactly_one_part_of_a_pull_request(self):
        # A name nobody has listed stands for a crate still to come.
        crates = libraries() + ["biorouter-not-written-yet"]
        self.assertIn("biorouter", crates)
        self.assertGreater(len(crates), 10)
        pull_request, otherwise = parts()
        ran = {part: [crate for crate in crates if self.ran(part, crate)] for part in pull_request}
        self.assertTrue(all(ran.values()), f"a part that runs nothing: {ran}")
        self.assertEqual(sorted(sum(ran.values(), [])), sorted(crates))
        # Main, the nightly and a dispatch run them all in one job.
        self.assertEqual(len(otherwise), 1)
        self.assertEqual([crate for crate in crates if self.ran(otherwise[0], crate)], crates)

    def test_a_part_nobody_knows_runs_everything(self):
        for part in (None, "", "all", "other", "biorouter-mcp", "Biorouter"):
            for crate in libraries():
                with self.subTest(part=part, crate=crate):
                    self.assertTrue(self.ran(part, crate))

    def test_a_failing_test_binary_fails_its_part(self):
        for part, crate in (("biorouter", "biorouter"), ("others", "biorouter-mcp"), ("all", "biorouter")):
            with self.subTest(part=part):
                self.assertEqual(self.run_part(part, crate, status=101)[1].returncode, 101)

    def test_a_binary_cargo_did_not_name_fails(self):
        for part in ("biorouter", "others", "all"):
            with self.subTest(part=part):
                ran, result = self.run_part(part, None)
                self.assertIsNone(ran)
                self.assertNotEqual(result.returncode, 0)

    def test_the_workflow_runs_each_part_through_this_script(self):
        workflow, lib_tests = job()
        self.assertRegex(lib_tests, r"(?m)^    name: lib tests \(ubuntu, \$\{\{ matrix\.part \}\}\)$")
        # Every part builds every library's tests: a `-p` or an `--exclude` would resolve
        # other features and build crates that main's cache does not hold.
        step = lib_tests.split("- name: cargo test (workspace, every library's unit tests)\n", 1)[1]
        step = step.split("\n      - name:", 1)[0].split("\n\n", 1)[0]
        self.assertEqual(step.splitlines(), [
            "        env:",
            '          BIOROUTER_DISABLE_KEYRING: "true"',
            "          LIB_PART: ${{ matrix.part }}",
            f"          {RUNNER_VARIABLE}: ${{{{ github.workspace }}}}/scripts/ci/run-lib-part.sh",
            "        run: cargo test --workspace --lib --locked --no-fail-fast",
        ])
        # And nowhere else. In a job's `env:` or in $GITHUB_ENV the variable would change
        # the key rust-cache computes, and no pull request would find main's cache.
        for name in (r"CARGO_TARGET_\w+_RUNNER", "LIB_PART"):
            self.assertEqual(len(re.findall(name, workflow)), 1, name)


if __name__ == "__main__":
    unittest.main()
