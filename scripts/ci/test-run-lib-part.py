"""Every library's unit tests are built and run in exactly one part of a pull request's `lib-tests` job."""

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
WRAPPER = ROOT / "scripts/ci/build-lib-part.sh"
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
            "          RUSTC_WORKSPACE_WRAPPER: ${{ github.workspace }}/scripts/ci/build-lib-part.sh",
            f"          {RUNNER_VARIABLE}: ${{{{ github.workspace }}}}/scripts/ci/run-lib-part.sh",
            "        run: cargo test --workspace --lib --locked --no-fail-fast",
        ])
        # And nowhere else. In a job's `env:` or in $GITHUB_ENV either variable would change
        # the key rust-cache computes, and no pull request would find main's cache.
        for name in (r"CARGO_TARGET_\w+_RUNNER", "RUSTC_WORKSPACE_WRAPPER", "LIB_PART"):
            self.assertEqual(len(re.findall(name, workflow)), 1, name)


class BuildLibPart(unittest.TestCase):
    """What the rustc wrapper does with each crate. A stand-in rustc and flock record their arguments."""

    def build(self, part, arguments, status=0):
        with tempfile.TemporaryDirectory() as folder:
            for name in ("rustc", "flock"):
                tool = Path(folder) / name
                tool.write_text(
                    f'#!/bin/bash\nprintf "%s\\n" "$@" > "{folder}/{name}.ran"\nexit "$STATUS"\n',
                    encoding="utf-8",
                )
                tool.chmod(0o755)
            env = {"PATH": f"{folder}:{os.environ['PATH']}", "STATUS": str(status)}
            if part is not None:
                env["LIB_PART"] = part
            rustc = f"{folder}/rustc"
            result = subprocess.run([WRAPPER, rustc, *arguments], env=env, capture_output=True, text=True, timeout=10)
            self.assertEqual(result.returncode, status, result.stderr)
            [ran] = Path(folder).glob("*.ran")
            given = ran.read_text(encoding="utf-8").splitlines()
            if ran.name == "rustc.ran":
                return None, given, result.stderr
            # flock [--shared] FILE RUSTC ARGS...: every wait is on the same file.
            lock = "shared" if given[0] == "--shared" else "alone"
            file, tool, *rest = given[1:] if lock == "shared" else given
            self.assertEqual((file, tool), (str(WRAPPER), rustc))
            return lock, rest, result.stderr

    @staticmethod
    def rustc(crate, kind, uses_biorouter):
        arguments = ["--crate-name", crate.replace("-", "_"), "--edition=2021", f"crates/{crate}/src/lib.rs"]
        arguments += ["--test"] if kind == "test" else ["--crate-type", "lib"]
        arguments += ["--cfg", 'feature="a b.rs"', "-C", "metadata=0f", "--extern", "biorouter_mcp=/t/libbiorouter_mcp.rlib"]
        if uses_biorouter:
            arguments += ["--extern", "biorouter=/t/libbiorouter.rmeta"]
        return arguments

    def built(self, part, crate, kind, uses_biorouter=False):
        """Whether a crate is compiled from its own source, and the lock it is compiled under."""
        arguments = self.rustc(crate, kind, uses_biorouter)
        lock, given, said = self.build(part, arguments)
        if given == arguments:
            self.assertNotIn("not built here", said)
            return True, lock
        # Left out: an empty source, and nothing else about the call is changed.
        self.assertEqual(given, ["/dev/null" if a == f"crates/{crate}/src/lib.rs" else a for a in arguments])
        self.assertIn(f"not built here: {crate.replace('-', '_')} ({kind}),", said)
        return False, lock

    def test_a_part_builds_the_tests_it_runs_and_no_others(self):
        run = RunLibPart()
        for part in parts()[0] + parts()[1]:
            for crate in libraries() + ["biorouter-not-written-yet"]:
                for uses in (False, True):
                    with self.subTest(part=part, crate=crate, uses=uses):
                        self.assertEqual(self.built(part, crate, "test", uses)[0], run.ran(part, crate))

    def test_the_other_part_builds_every_library(self):
        for crate in libraries():
            for uses in (False, True):
                with self.subTest(crate=crate, uses=uses):
                    self.assertEqual(self.built("others", crate, "lib", uses), (True, None))

    def test_the_biorouter_part_leaves_out_what_uses_biorouter(self):
        self.assertEqual(self.built("biorouter", "biorouter", "lib"), (False, None))
        self.assertEqual(self.built("biorouter", "biorouter-acp", "lib", True), (False, None))
        # The `biorouter` tests link this one.
        self.assertEqual(self.built("biorouter", "biorouter-mcp", "lib"), (True, None))

    def test_one_job_builds_the_biorouter_tests_and_what_uses_biorouter_in_turns(self):
        self.assertEqual(self.built("all", "biorouter", "test"), (True, "alone"))
        self.assertEqual(self.built("all", "biorouter-server", "test", True), (True, "shared"))
        self.assertEqual(self.built("all", "biorouter-acp", "lib", True), (True, "shared"))
        self.assertEqual(self.built("all", "biorouter-mcp", "test"), (True, None))
        self.assertEqual(self.built("all", "biorouter", "lib"), (True, "shared"))

    def test_a_part_nobody_knows_builds_everything(self):
        for part in ("other", "biorouter-mcp", "Biorouter"):
            for crate, kind, uses in (("biorouter", "test", False), ("biorouter-server", "test", True)):
                with self.subTest(part=part, crate=crate):
                    self.assertEqual(self.built(part, crate, kind, uses), (True, None))

    def test_a_question_about_rustc_is_passed_on(self):
        for part in ("biorouter", "others", "all"):
            for question in (["-vV"], ["-", "--crate-name", "___", "--print=cfg"]):
                with self.subTest(part=part, question=question):
                    self.assertEqual(self.build(part, question), (None, question, ""))

    def test_a_failing_compile_fails(self):
        for part in ("biorouter", "others", "all"):
            with self.subTest(part=part):
                self.build(part, self.rustc("biorouter", "test", False), status=101)


if __name__ == "__main__":
    unittest.main()
