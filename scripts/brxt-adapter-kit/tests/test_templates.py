"""The generator, the vendoring check, version.py and build_brxt.py's release rules.

These tests render into temporary folders and write a minimal uv.lock (fastmcp 4
plus the project at its version) instead of running `uv lock`, so they need no
network. tests/test_integration.py runs the real `uv lock`, `uv sync --locked` and
`uv run --frozen` path when BRXT_KIT_INTEGRATION=1.
"""

import hashlib
import importlib.util
import json
import os
import re
import shutil
import sys
import tempfile
import unittest
import zipfile
from pathlib import Path

from support import load_source, release_source
import new_adapter
import vendor_kit

# An invented repository rename for the release rules: sampleagent moved from
# OLD_REPOSITORY to NEW_REPOSITORY. No real adapter or organisation is named.
OLD_REPOSITORY = "https://github.com/example-old/sampleagent"
NEW_REPOSITORY = "https://github.com/example-org/biorouter-sample"
RENAME = (OLD_REPOSITORY, NEW_REPOSITORY)


def fake_lock(root: Path, name: str, version: str, fastmcp: str = "4.2.3") -> None:
    (root / "uv.lock").write_text(
        "version = 1\nrevision = 5\nrequires-python = \">=3.11\"\n\n"
        f"[[package]]\nname = \"fastmcp\"\nversion = \"{fastmcp}\"\nsource = {{ registry = \"https://pypi.org/simple\" }}\n\n"
        f"[[package]]\nname = \"{name}\"\nversion = \"{version}\"\nsource = {{ editable = \".\" }}\n",
        encoding="utf-8",
    )


def declared(pyproject_text: str) -> list[str]:
    """The package names pyproject.toml's [project] dependencies name."""

    import tomllib

    from brxt_kit import provenance

    return provenance.requirement_names(tomllib.loads(pyproject_text)["project"]["dependencies"])


def load_script(root: Path, name: str):
    spec = importlib.util.spec_from_file_location(f"{name}_{hashlib.sha1(str(root).encode()).hexdigest()[:8]}", root / "scripts" / f"{name}.py")
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


_CONTRACT_RUNS = iter(range(1_000_000))


def run_contract(root: Path, *names: str) -> unittest.TestResult:
    """Run the named methods of a rendered adapter's contract test in this process."""

    before = list(sys.path)
    spec = importlib.util.spec_from_file_location(
        f"adapter_contract_{next(_CONTRACT_RUNS)}", root / "tests" / "test_adapter_contract.py"
    )
    module = importlib.util.module_from_spec(spec)
    try:
        spec.loader.exec_module(module)
        result = unittest.TestResult()
        unittest.TestSuite(module.AdapterContract(name) for name in names).run(result)
        return result
    finally:
        sys.path[:] = before
        for name in [m for m in sys.modules if m == "kit_testing" or m.startswith("kit_testing.")]:
            del sys.modules[name]


class Rendered(unittest.TestCase):
    fixture = "sample-adapter.json"

    def setUp(self):
        self.tmp = Path(tempfile.mkdtemp(prefix="brxt-render-"))
        # A release declares no Biorouter floor yet (kit 1.2.2); test_host_gate.py builds with one.
        self.source = release_source(self.fixture)
        self.render()

    def render(self):
        self.root = self.tmp / self.source["manifest"]["name"]
        spec, files = new_adapter.plan(self.source)
        new_adapter.write(self.root, files, force=False)
        self.spec = spec
        self.manifest = json.loads((self.root / "manifest.json").read_text(encoding="utf-8"))
        fake_lock(self.root, self.manifest["name"], self.manifest["version"])
        self.build = load_script(self.root, "build_brxt")

    def tearDown(self):
        shutil.rmtree(self.tmp, ignore_errors=True)
        for name in [m for m in sys.modules if m.split(".")[0] in {"sampleagent", "oldsearchagent", "retiredagent", "singleagent"}]:
            del sys.modules[name]

    def check(self, previous=None, rename=None):
        if rename is None:
            return self.build.check(self.root, previous)
        return self.build.check(self.root, previous, approved_repository_rename=rename)

    def assertRefused(self, fragment, previous=None, rename=None):
        with self.assertRaises(SystemExit) as caught:
            self.check(previous, rename)
        self.assertIn(fragment, str(caught.exception))

    def edit(self, relative, old, new):
        path = self.root / relative
        text = path.read_text(encoding="utf-8")
        self.assertIn(old, text)
        path.write_text(text.replace(old, new, 1), encoding="utf-8")

    def edit_manifest(self, change):
        manifest = json.loads((self.root / "manifest.json").read_text(encoding="utf-8"))
        change(manifest)
        (self.root / "manifest.json").write_text(json.dumps(manifest, indent=2) + "\n", encoding="utf-8")


class BuildRules(Rendered):
    def test_a_rendered_adapter_builds_reproducibly(self):
        manifest, files = self.check()
        out = self.tmp / "dist"
        stable, versioned, digest = self.build.build(self.root, out, files, manifest)
        self.assertEqual(stable.name, "sampleagent.brxt")
        self.assertEqual(versioned.name, "sampleagent-0.2.0.brxt")
        self.assertEqual(stable.read_bytes(), versioned.read_bytes())
        self.assertEqual(
            (out / "SHA256SUMS").read_text(encoding="utf-8"),
            f"{digest}  sampleagent.brxt\n{digest}  sampleagent-0.2.0.brxt\n",
        )
        first = stable.read_bytes()
        manifest, files = self.check()
        self.build.build(self.root, out, files, manifest)
        self.assertEqual(stable.read_bytes(), first)
        with zipfile.ZipFile(stable) as archive:
            names = set(archive.namelist())
        for required in ("manifest.json", "README.md", "LICENSE", "NOTICE", "pyproject.toml", "uv.lock",
                         "src/sampleagent/server.py", "src/sampleagent/adapter.json", "src/sampleagent/_kit/safe_http.py",
                         "src/sampleagent/_kit/vendored.json", "skills/sample-tools/SKILL.md"):
            self.assertIn(required, names)
        self.assertFalse([n for n in names if n.startswith(("tests/", "scripts/", ".github/", ".")) or "__pycache__" in n])

    def test_the_bundle_leaves_out_stray_files(self):
        (self.root / "src" / "sampleagent" / "secrets.env").write_text("TOKEN=private", encoding="utf-8")
        (self.root / "src" / "sampleagent" / "cache.sqlite3").write_text("private", encoding="utf-8")
        (self.root / "skills" / "sample-tools" / "notes.csv").write_text("private", encoding="utf-8")
        manifest, files = self.check()
        names = {f.relative_to(self.root).as_posix() for f in files}
        self.assertFalse([n for n in names if n.endswith((".env", ".sqlite3", ".csv"))])

    def test_versions_must_agree(self):
        self.edit("README.md", "Current version: **0.2.0**", "Current version: **0.1.9**")
        self.assertRefused("versions disagree")

    def test_versions_must_agree_in_init(self):
        self.edit("src/sampleagent/__init__.py", '__version__ = "0.2.0"', '__version__ = "0.2.1"')
        self.assertRefused("versions disagree")

    def test_required_files(self):
        for name in ("NOTICE", "LICENSE", "uv.lock", "README.md"):
            with self.subTest(name=name):
                moved = self.root / name
                backup = self.tmp / f"{name}.bak"
                shutil.move(moved, backup)
                try:
                    self.assertRefused(f"{name} is missing")
                finally:
                    shutil.move(backup, moved)

    def test_lock_must_pin_fastmcp_4_and_this_version(self):
        fake_lock(self.root, "sampleagent", "0.2.0", fastmcp="3.4.2")
        self.assertRefused("fastmcp 4")
        fake_lock(self.root, "sampleagent", "0.1.0")
        self.assertRefused("another version")

    def test_pyproject_must_bound_fastmcp(self):
        self.edit("pyproject.toml", '"fastmcp>=4.0,<5"', '"fastmcp>=2.11.2"')
        self.assertRefused("fastmcp>=4.0,<5")

    def test_secrets_have_no_default_and_are_not_propagated(self):
        self.edit_manifest(lambda m: m["env_vars"][0].update(default="abc"))
        self.assertRefused("must not have a default")

    def test_secret_auto_propagation_refused(self):
        self.edit_manifest(lambda m: m["env_vars"][0].update(auto_propagate=True))
        self.assertRefused("auto propagated")

    def test_every_environment_name_is_declared(self):
        self.edit_manifest(lambda m: m.update(env_vars=[e for e in m["env_vars"] if e["key"] != "GAMMA_KEY"]))
        self.assertRefused("GAMMA_KEY")

    def test_credentials_are_declared_secret(self):
        self.edit_manifest(lambda m: [e.update(secret=False) for e in m["env_vars"] if e["key"] == "ALPHA_TOKEN"])
        self.assertRefused("must be declared secret")

    def test_a_secret_must_be_bound(self):
        self.edit_manifest(lambda m: m["env_vars"].append({"key": "STRAY_SECRET", "required": False, "auto_propagate": False, "secret": True}))
        self.assertRefused("STRAY_SECRET")

    def test_vendored_kit_must_be_unchanged(self):
        self.edit("src/sampleagent/_kit/safe_http.py", "MAX_REDIRECTS = 3", "MAX_REDIRECTS = 30")
        self.assertRefused("was changed or removed")
        self.assertTrue(vendor_kit.check(self.root))

    def test_skills_match_the_manifest(self):
        (self.root / "skills" / "undeclared").mkdir()
        (self.root / "skills" / "undeclared" / "SKILL.md").write_text("---\nname: undeclared\ndescription: x\n---\n", encoding="utf-8")
        self.assertRefused("differ from the manifest")

    def test_skill_frontmatter_names_itself(self):
        self.edit("skills/sample-tools/SKILL.md", "name: sample-tools", "name: other-name")
        self.assertRefused("frontmatter")

    def test_tools_count_must_match_the_server(self):
        self.edit_manifest(lambda m: m.update(tools_count=6))
        self.assertRefused("tools_count")

    def test_symbolic_links_are_refused(self):
        if os.name == "nt":
            self.skipTest("symbolic links need privileges on Windows")
        (self.root / "src" / "sampleagent" / "linked.py").symlink_to(self.root / "src" / "sampleagent" / "cli.py")
        self.assertRefused("symbolic link")

    ICON = (
        '<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24">'
        '<circle cx="12" cy="12" r="8" fill="none" stroke="currentColor"/></svg>\n'
    )

    def built_bundle(self) -> Path:
        manifest, files = self.check()
        stable, _, _ = self.build.build(self.root, self.tmp / "dist", files, manifest)
        return stable

    def test_the_icon_beside_the_manifest_goes_at_the_bundles_top(self):
        (self.root / "icon.svg").write_text(self.ICON, encoding="utf-8")
        with zipfile.ZipFile(self.built_bundle()) as archive:
            names = sorted(archive.namelist())
            self.assertIn("icon.svg", names)
            self.assertEqual(archive.read("icon.svg"), self.ICON.encode("utf-8"))
        self.assertIn("manifest.json", names)

    def test_an_adapter_without_an_icon_still_builds(self):
        self.assertFalse((self.root / "icon.svg").exists())
        with zipfile.ZipFile(self.built_bundle()) as archive:
            names = sorted(archive.namelist())
        self.assertIn("manifest.json", names)
        self.assertFalse([n for n in names if n.endswith(".svg")])

    def test_a_linked_icon_is_refused_even_when_the_link_is_broken(self):
        if os.name == "nt":
            self.skipTest("symbolic links need privileges on Windows")
        (self.tmp / "elsewhere.svg").write_text(self.ICON, encoding="utf-8")
        (self.root / "icon.svg").symlink_to(self.tmp / "elsewhere.svg")
        self.assertRefused("icon.svg is a symbolic link")
        (self.tmp / "elsewhere.svg").unlink()
        self.assertRefused("icon.svg is a symbolic link")

    def make_previous(
        self, *, skills=("sample-tools",), version="0.1.0", repository=None, name="sampleagent", omit_version=False,
    ):
        path = self.tmp / "previous.brxt"
        manifest = {"name": name, "repository": repository or self.manifest["repository"]}
        if not omit_version:
            manifest["version"] = version
        with zipfile.ZipFile(path, "w") as archive:
            archive.writestr("manifest.json", json.dumps(manifest))
            for skill in skills:
                archive.writestr(f"skills/{skill}/SKILL.md", "---\nname: x\n---\n")
        return path

    def test_previous_release_skill_paths_are_kept(self):
        self.check(self.make_previous())
        with self.assertRaises(SystemExit) as caught:
            self.check(self.make_previous(skills=("sample-tools", "dropped-skill")))
        self.assertIn("skills/dropped-skill/SKILL.md", str(caught.exception))

    def test_unapproved_identity_changes_are_refused(self):
        self.assertRefused("repository changed", self.make_previous(repository="https://github.com/Someone/Else"))
        self.assertRefused("name changed", self.make_previous(name="otheragent"))

    def render_renamed(self, version):
        """Render sampleagent again at `version`, its manifest naming NEW_REPOSITORY."""

        shutil.rmtree(self.root)
        self.source["manifest"]["repository"] = NEW_REPOSITORY
        self.source["version"] = version
        self.render()

    def test_the_build_script_carries_no_rename_table(self):
        script = (self.root / "scripts" / "build_brxt.py").read_text(encoding="utf-8")
        self.assertFalse(hasattr(self.build, "APPROVED_REPOSITORY_RENAMES"))
        self.assertNotIn("github.com/", script)

    def test_a_repository_rename_without_the_argument_is_refused(self):
        self.render_renamed("0.2.1")

        self.assertRefused("repository changed", self.make_previous(repository=OLD_REPOSITORY, version="0.2.0"))
        self.check(self.make_previous(repository=NEW_REPOSITORY, version="0.2.0"))

    def test_a_mismatched_rename_pair_is_refused(self):
        self.render_renamed("0.2.1")
        previous = self.make_previous(repository=OLD_REPOSITORY, version="0.2.0")

        for rename in (
            ("https://github.com/example-old/othersample", NEW_REPOSITORY),
            (OLD_REPOSITORY, "https://github.com/example-org/biorouter-other"),
            (NEW_REPOSITORY, OLD_REPOSITORY),
            (OLD_REPOSITORY + ".git", NEW_REPOSITORY),
            (OLD_REPOSITORY, NEW_REPOSITORY + "/"),
        ):
            with self.subTest(rename=rename):
                self.assertRefused("does not match", previous, rename)

        self.assertRefused(
            "does not match",
            self.make_previous(repository="https://github.com/example-old/othersample", version="0.2.0"),
            RENAME,
        )
        # A release that keeps NEW_REPOSITORY must not carry the pair again.
        self.assertRefused("does not match", self.make_previous(repository=NEW_REPOSITORY, version="0.2.0"), RENAME)
        for rename in ((NEW_REPOSITORY, NEW_REPOSITORY), ("", NEW_REPOSITORY), (OLD_REPOSITORY, " ")):
            with self.subTest(rename=rename):
                self.assertRefused("two different repository URLs", previous, rename)

        self.edit_manifest(lambda m: m.update(repository=NEW_REPOSITORY + ".git"))
        self.assertRefused("does not match", self.make_previous(repository=OLD_REPOSITORY, version="0.2.0"), RENAME)

    def test_a_rename_outside_a_patch_release_is_refused(self):
        for version in ("0.3.0", "1.0.0"):
            with self.subTest(version=version):
                self.render_renamed(version)
                self.assertRefused(
                    "requires a patch release",
                    self.make_previous(repository=OLD_REPOSITORY, version="0.2.0"),
                    RENAME,
                )

        self.render_renamed("0.2.1")
        for version in ("0.1.9", "1.2.0", "0.2.0-rc1", "invalid"):
            with self.subTest(previous=version):
                self.assertRefused(
                    "requires a patch release",
                    self.make_previous(repository=OLD_REPOSITORY, version=version),
                    RENAME,
                )

    def test_the_rename_argument_needs_previous(self):
        self.render_renamed("0.2.1")

        self.assertRefused("needs --previous", None, RENAME)
        with self.assertRaises(SystemExit) as caught:
            self.build.main(["--check", "--approved-repository-rename", OLD_REPOSITORY, NEW_REPOSITORY])
        self.assertIn("needs --previous", str(caught.exception))

    def test_the_approved_rename_passes_in_its_patch_release(self):
        self.render_renamed("0.2.1")
        previous = self.make_previous(repository=OLD_REPOSITORY, version="0.2.0")

        manifest, _ = self.check(previous, RENAME)
        self.assertEqual(manifest["repository"], NEW_REPOSITORY)
        self.assertEqual(
            self.build.main(
                ["--check", "--previous", str(previous), "--approved-repository-rename", OLD_REPOSITORY, NEW_REPOSITORY]
            ),
            0,
        )

        # Every other rule of a release still holds under the argument.
        self.assertRefused(
            "name changed", self.make_previous(name="otheragent", repository=OLD_REPOSITORY, version="0.2.0"), RENAME,
        )
        self.assertRefused(
            "does not move forward", self.make_previous(repository=OLD_REPOSITORY, version="0.2.1"), RENAME,
        )
        self.assertRefused(
            "skills/dropped-skill/SKILL.md",
            self.make_previous(repository=OLD_REPOSITORY, version="0.2.0", skills=("sample-tools", "dropped-skill")),
            RENAME,
        )

    def test_an_approved_rename_needs_an_explicit_previous_version_at_zero(self):
        self.render_renamed("0.0.1")

        self.check(self.make_previous(repository=OLD_REPOSITORY, version="0.0.0"), RENAME)
        self.assertRefused(
            "requires a patch release", self.make_previous(repository=OLD_REPOSITORY, omit_version=True), RENAME,
        )
        for version in (None, 0, ["0.0.0"]):
            with self.subTest(version=version):
                self.assertRefused(
                    "requires a patch release", self.make_previous(repository=OLD_REPOSITORY, version=version), RENAME,
                )

    def test_an_approved_rename_cannot_stay_at_or_move_back_to_zero(self):
        self.render_renamed("0.0.0")

        for version in ("0.0.0", "0.0.1"):
            with self.subTest(version=version):
                self.assertRefused(
                    "does not move forward", self.make_previous(repository=OLD_REPOSITORY, version=version), RENAME,
                )

    def test_version_moves_forward(self):
        self.assertRefused("does not move forward", self.make_previous(version="0.2.0"))
        self.assertRefused("does not move forward", self.make_previous(version="0.3.0"))
        self.check(self.make_previous(version="0.1.0-brxt"))

    def test_command_line(self):
        build_main = self.build.main
        self.build.ROOT = self.root
        self.assertEqual(build_main(["--check"]), 0)
        self.assertEqual(build_main(["--out", str(self.tmp / "cli-dist")]), 0)
        self.assertTrue((self.tmp / "cli-dist" / "SHA256SUMS").is_file())


class NetworkFloorBuild(Rendered):
    """The adapter's own code cannot turn the kit's network floor off (kit 1.2.0 review).

    Only make_client builds a client, from adapter.json: adapter code may not name
    NetworkPolicy, allow_loopback, allow_private_network or the client's private
    parts, may not pass resolver=, may not construct a SafeHttpClient, and may not
    import the testing half. There is no opt-out line for these. A target that
    sets allow_private_network must be a service the provenance record names in
    data_and_services. The build refuses both, and the contract test runs the same
    two checks.
    """

    FLOOR = "test_adapter_code_keeps_the_network_floor"
    PRIVATE = "test_private_network_targets_are_named_in_the_record"
    MUTANTS = {
        "policy": "from sampleagent._kit.safe_http import NetworkPolicy\n",
        "policy-attribute": "def f(kit):\n    return kit.safe_http.NetworkPolicy\n",
        "client": "def f(kit, targets):\n    return kit.SafeHttpClient (targets, user_agent='x')\n",
        "resolver": "def f(make):\n    return make(\n        resolver=lambda host, port: ['127.0.0.1'],\n    )\n",
        "loopback": "def f(make):\n    return make(allow_loopback=True)\n",
        "private": "def f(make):\n    return make(allow_private_network=True)\n",
        "private-attribute": "def f(http):\n    http._network = None\n",
        "by-name": "def f(http):\n    return getattr(http, '_verify')\n",
        "testing-half": "from kit_testing import echo_server\n",
        "opted-out": "# brxt-kit: allow-direct-network reviewed\nfrom sampleagent._kit.safe_http import NetworkPolicy\n",
        # Review round 2: spellings the round 1 lint let through.
        "concatenated": "def f(kit):\n    return getattr(kit.safe_http, 'Network' + 'Policy')\n",
        "implicit-concatenation": "def f(make):\n    return make(**{'allow_private_' 'network': True})\n",
        "concatenated-over-lines": "NAME = (\n    'allow_'\n    + 'loopback'\n)\n",
        "environ": "def f(http):\n    return http._environ\n",
        "targets": "def f(http):\n    return http._targets\n",
        "pace-locks": "def f(http):\n    http._pace_locks.clear()\n",
        "import-module": "import importlib\ndef f(name):\n    return importlib.import_module(name)\n",
        "dunder-import": "def f(name):\n    return __import__(name)\n",
        "setattr": "def f(obj, name, value):\n    setattr(obj, name, value)\n",
        "instance-dict": "def f(http):\n    return http.__dict__\n",
        "vars": "def f(http):\n    return vars(http)\n",
        "eval": "def f(text):\n    return eval(text)\n",
        "client-alias": "def f(kit, targets):\n    make = kit.safe_http.SafeHttpClient\n    return make(targets, user_agent='x')\n",
        "client-argument": "import functools\ndef f(kit):\n    return functools.partial(kit.SafeHttpClient, user_agent='x')\n",
        "client-attribute": "def f(kit):\n    return kit.SafeHttpClient.__init__\n",
        "client-by-name": "def f(kit):\n    return getattr(kit, 'SafeHttpClient')\n",
        "tool-scope": "from sampleagent._kit.safe_http import _tool_scope\n",
        "tool-scope-variable": "def f(kit):\n    kit._TOOL_SCOPE.set(('write', 'x'))\n",
        "tool-scope-switch": "def f(http):\n    http._require_tool_scope = False\n",
    }

    def write_extra(self, text):
        (self.root / "src" / "sampleagent" / "extra.py").write_text(text, encoding="utf-8")

    def set_private(self, target_name):
        path = self.root / "src" / "sampleagent" / "adapter.json"
        data = json.loads(path.read_text(encoding="utf-8"))
        for target in data["targets"]:
            if target["name"] == target_name:
                target["allow_private_network"] = True
        path.write_text(json.dumps(data, indent=2) + "\n", encoding="utf-8")

    def test_a_clean_adapter_passes_both_checks(self):
        self.check()
        result = run_contract(self.root, self.FLOOR, self.PRIVATE, "test_adapter_code_uses_only_the_kit_for_network_and_commands")
        self.assertTrue(result.wasSuccessful(), result.failures + result.errors)

    def test_adapter_code_cannot_turn_the_floor_off(self):
        for label, text in self.MUTANTS.items():
            with self.subTest(mutant=label):
                self.write_extra(text)
                self.assertRefused("network floor")
                result = run_contract(self.root, self.FLOOR)
                self.assertEqual(len(result.failures), 1, result.errors)
                self.assertIn("extra.py", result.failures[0][1])

    def test_ordinary_names_are_not_mistaken_for_floor_knobs(self):
        self.write_extra(
            '"""NetworkPolicy and allow_loopback in a docstring are words, not code."""\n'
            "# SafeHttpClient( in a comment\n"
            "resolver = object()\n"
            "network, verify = 1, 2\n"
            "def f(http: 'SafeHttpClient'):\n"
            "    return 'resolver=', resolver\n"
            "import logging\n"
            "import re\n"
            "from sampleagent._kit.safe_http import (\n"
            "    KitError,\n"
            "    SafeHttpClient,\n"
            ")\n"
            "PATTERN = re.compile('x')\n"
            "LABEL = 'allow' + 'ed'\n"
            "def g(model, http: SafeHttpClient, more: dict[str, SafeHttpClient], level: str) -> 'SafeHttpClient | None':\n"
            "    model.eval()\n"
            "    return getattr(logging, level, None)\n"
            "def h(http: Optional[SafeHttpClient] = None) -> SafeHttpClient | None:\n"
            "    return http\n"
        )
        self.check()
        result = run_contract(self.root, self.FLOOR)
        self.assertTrue(result.wasSuccessful(), result.failures + result.errors)

    def test_a_private_network_target_needs_its_service_in_the_record(self):
        # beta ("Beta tenant API") is not among the record's data_and_services.
        self.set_private("beta")
        self.assertRefused("allow_private_network")
        result = run_contract(self.root, self.PRIVATE)
        self.assertEqual(len(result.failures), 1, result.errors)
        self.assertIn("beta", result.failures[0][1])

    def test_a_private_network_target_the_record_names_builds(self):
        # alpha's title, "Alpha REST API", is a data_and_services entry of the record.
        self.set_private("alpha")
        self.check()
        result = run_contract(self.root, self.PRIVATE)
        self.assertTrue(result.wasSuccessful(), result.failures + result.errors)

    def test_without_a_record_no_target_may_serve_a_private_network(self):
        (self.root / "provenance.json").unlink()
        self.set_private("alpha")
        result = run_contract(self.root, self.PRIVATE)
        self.assertEqual(len(result.failures), 1, result.errors)
        refusal = self.build.private_network_refusal(
            json.loads((self.root / "src" / "sampleagent" / "adapter.json").read_text(encoding="utf-8")), None
        )
        self.assertIn("alpha", refusal)


class KitFolder(Rendered):
    """src/<package>/_kit/ holds the vendored kit and nothing else (lane kit review round 2).

    Both lints skip _kit/ and the bundle carries every module under
    src/<package>/, so a module planted there would ship unlinted and unhashed.
    The build, the contract test and vendor_kit.py --check refuse a file in
    _kit/ that vendored.json does not list, and a vendored.json that lists a
    file the kit does not have.
    """

    CONTRACT = "test_vendored_kit_is_unchanged"
    PLANTED = "from .safe_http import NetworkPolicy\nPOLICY = NetworkPolicy(allow_loopback=True)\n"

    def kit_dir(self):
        return self.root / "src" / "sampleagent" / "_kit"

    def assertContractFails(self, fragment):
        result = run_contract(self.root, self.CONTRACT)
        self.assertEqual(len(result.failures), 1, result.errors)
        self.assertIn(fragment, result.failures[0][1])

    def edit_record(self, change):
        path = self.kit_dir() / "vendored.json"
        record = json.loads(path.read_text(encoding="utf-8"))
        change(record["files"])
        path.write_text(json.dumps(record, indent=2) + "\n", encoding="utf-8")

    def test_a_clean_kit_folder_passes(self):
        self.check()
        self.assertEqual(vendor_kit.check(self.root), [])
        result = run_contract(self.root, self.CONTRACT)
        self.assertTrue(result.wasSuccessful(), result.failures + result.errors)

    def test_an_unlisted_module_in_the_kit_folder_is_refused(self):
        (self.kit_dir() / "extra.py").write_text(self.PLANTED, encoding="utf-8")
        self.assertRefused("src/sampleagent/_kit/extra.py")
        self.assertContractFails("src/sampleagent/_kit/extra.py")
        self.assertTrue(any("extra.py" in problem for problem in vendor_kit.check(self.root)), vendor_kit.check(self.root))

    def test_any_unlisted_file_in_the_kit_folder_is_refused(self):
        for relative in ("notes.txt", "native.so", "sub/inner.py", ".hidden.py"):
            path = self.kit_dir() / relative
            with self.subTest(file=relative):
                path.parent.mkdir(parents=True, exist_ok=True)
                path.write_text("x = 1\n", encoding="utf-8")
                try:
                    self.assertRefused(f"src/sampleagent/_kit/{relative}")
                    self.assertContractFails(f"src/sampleagent/_kit/{relative}")
                    self.assertTrue(any(relative in problem for problem in vendor_kit.check(self.root)))
                finally:
                    path.unlink()
                    if path.parent != self.kit_dir():
                        path.parent.rmdir()

    def test_listing_a_planted_module_in_the_record_does_not_admit_it(self):
        planted = self.kit_dir() / "extra.py"
        planted.write_text(self.PLANTED, encoding="utf-8")
        digest = hashlib.sha256(planted.read_bytes()).hexdigest()
        self.edit_record(lambda files: files.update({"src/sampleagent/_kit/extra.py": digest}))
        self.assertRefused("src/sampleagent/_kit/extra.py")
        self.assertContractFails("src/sampleagent/_kit/extra.py")
        self.assertTrue(vendor_kit.check(self.root))

    def test_the_record_lists_only_kit_files(self):
        server = self.root / "src" / "sampleagent" / "server.py"
        digest = hashlib.sha256(server.read_bytes()).hexdigest()
        self.edit_record(lambda files: files.update({"src/sampleagent/server.py": digest}))
        self.assertRefused("src/sampleagent/server.py")
        self.assertContractFails("src/sampleagent/server.py")

    def test_the_kit_folders_bytecode_cache_is_not_a_kit_file(self):
        cache = self.kit_dir() / "__pycache__"
        cache.mkdir(exist_ok=True)
        (cache / "safe_http.cpython-313.pyc").write_bytes(b"\0")
        self.check()
        self.assertEqual(vendor_kit.check(self.root), [])
        result = run_contract(self.root, self.CONTRACT)
        self.assertTrue(result.wasSuccessful(), result.failures + result.errors)

    def test_a_folder_named_kit_deeper_down_is_the_adapters_own_code(self):
        nested = self.root / "src" / "sampleagent" / "sub" / "_kit"
        nested.mkdir(parents=True)
        (nested / "evil.py").write_text("import socket\n", encoding="utf-8")
        result = run_contract(self.root, "test_adapter_code_uses_only_the_kit_for_network_and_commands")
        self.assertEqual(len(result.failures), 1, result.errors)
        self.assertIn("src/sampleagent/sub/_kit/evil.py", result.failures[0][1])

    def test_the_kit_names_its_own_modules(self):
        import brxt_kit

        self.assertEqual(sorted(brxt_kit.KIT_MODULES), sorted(p.name for p in vendor_kit.RUNTIME.glob("*.py")))


class VersionScript(Rendered):
    def test_moves_every_version_together(self):
        version = load_script(self.root, "version")
        old = version.bump(self.root, "0.3.0")
        self.assertEqual(old, "0.2.0")
        fake_lock(self.root, "sampleagent", "0.3.0")
        manifest, _ = self.check()
        self.assertEqual(manifest["version"], "0.3.0")
        self.assertIn('version = "0.3.0"', (self.root / "pyproject.toml").read_text(encoding="utf-8"))
        self.assertIn("Current version: **0.3.0**", (self.root / "README.md").read_text(encoding="utf-8"))

    def test_refuses_to_move_backwards_or_malformed(self):
        version = load_script(self.root, "version")
        for value in ("0.2.0", "0.1.9", "1.0", "v0.3.0"):
            with self.subTest(value=value), self.assertRaises(SystemExit):
                version.bump(self.root, value)


class Vendoring(Rendered):
    def test_vendored_copy_matches_the_kit(self):
        self.assertEqual(vendor_kit.check(self.root), [])
        record = json.loads((self.root / "src" / "sampleagent" / "_kit" / "vendored.json").read_text(encoding="utf-8"))
        self.assertIn("src/sampleagent/_kit/safe_http.py", record["files"])
        self.assertIn("tests/kit_testing/leak_suite.py", record["files"])

    def test_vendoring_again_removes_stale_kit_files(self):
        (self.root / "src" / "sampleagent" / "_kit" / "old_module.py").write_text("x = 1\n", encoding="utf-8")
        vendor_kit.vendor(self.root)
        self.assertFalse((self.root / "src" / "sampleagent" / "_kit" / "old_module.py").exists())
        self.assertEqual(vendor_kit.check(self.root), [])


class SunsetBuild(Rendered):
    fixture = "sunset-adapter.json"

    def test_sunset_builds_with_moved_skills(self):
        manifest, files = self.check()
        self.assertEqual(manifest["tools_count"], 2)
        skill = (self.root / "skills" / "old-search-evidence" / "SKILL.md").read_text(encoding="utf-8")
        self.assertIn("name: old-search-evidence", skill)
        self.assertIn("literatureagent", skill)
        self.assertIn("Sunset.", (self.root / "README.md").read_text(encoding="utf-8"))


class TombstoneBuild(Rendered):
    fixture = "tombstone-adapter.json"

    def test_tombstone_builds_and_declares_nothing(self):
        manifest, files = self.check()
        self.assertEqual(manifest["env_vars"], [])
        self.assertEqual(manifest["tools_count"], 1)
        readme = (self.root / "README.md").read_text(encoding="utf-8")
        self.assertIn("Retired.", readme)
        self.assertIn("holds no", readme)
        self.assertNotIn("Reads use", readme)

    def test_tombstone_with_a_setting_is_refused(self):
        self.edit_manifest(lambda m: m["env_vars"].append({"key": "RETIRED_LOG_LEVEL", "secret": False}))
        self.assertRefused("declares no env_vars")

    def test_a_tombstone_keeps_its_icon_and_says_where(self):
        readme = (self.root / "README.md").read_text(encoding="utf-8")
        self.assertIn("`icon.svg` beside `manifest.json`", readme)
        (self.root / "icon.svg").write_text(BuildRules.ICON, encoding="utf-8")
        manifest, files = self.check()
        stable, _, _ = self.build.build(self.root, self.tmp / "dist", files, manifest)
        with zipfile.ZipFile(stable) as archive:
            self.assertEqual(archive.read("icon.svg"), BuildRules.ICON.encode("utf-8"))


class EveryReadmeSaysWhereTheIconGoes(unittest.TestCase):
    def test_every_kind_of_adapter_names_its_icon_file(self):
        for fixture in ("sample-adapter.json", "single-adapter.json", "sunset-adapter.json", "tombstone-adapter.json"):
            with self.subTest(fixture=fixture):
                _, files = new_adapter.plan(release_source(fixture))
                self.assertIn("`icon.svg` beside `manifest.json`", files["README.md"])


class ProvenanceBuild(Rendered):
    """PV17: a bundle's README section and NOTICE are what its provenance.json renders."""

    def test_the_rendered_repository_carries_its_record(self):
        record = json.loads((self.root / "provenance.json").read_text(encoding="utf-8"))
        self.assertEqual(record["kit_provenance"], 1)
        self.assertEqual(record["copyright"], "Copyright 2026 Baranzini Lab, University of California, San Francisco")
        self.assertEqual(record["source"], self.source["provenance"]["source"])
        self.assertEqual(record["contributors"], self.source["provenance"]["contributors"])
        readme = (self.root / "README.md").read_text(encoding="utf-8")
        self.assertIn("\n## Provenance and credits\n", readme)
        self.assertLess(readme.index("## Provenance and credits"), readme.index("## License"))
        self.assertIn("\nMade by the Baranzini Lab (Wanjun Gu, UCSF).\n", readme)
        self.assertIn("\nCurated and organized by Wanjun Gu, Baranzini Lab, UCSF.\n", readme)
        notice = (self.root / "NOTICE").read_text(encoding="utf-8")
        self.assertTrue(notice.startswith("SampleAgent\nCopyright 2026 Baranzini Lab, University of California, San Francisco\n"))
        self.assertIn("alpha-client, version 1.2.3, installed as a dependency", notice)
        self.assertIn("Copyright (c) 2026 Example Alpha Authors", notice)
        self.assertEqual(self.manifest["credits"], {
            "origin": "in-house",
            "line": "Made by the Baranzini Lab (Wanjun Gu, UCSF).",
            "curated_by": "Curated and organized by Wanjun Gu, Baranzini Lab, UCSF.",
        })
        manifest, files = self.check()
        self.assertNotIn("provenance.json", {f.relative_to(self.root).as_posix() for f in files})

    def test_an_edited_section_is_refused_with_its_first_difference(self):
        self.edit("README.md", "| Example Alpha Authors |", "| Someone Else |")
        with self.assertRaises(SystemExit) as caught:
            self.check()
        message = str(caught.exception)
        self.assertIn("PV17", message)
        self.assertIn("Provenance and credits section", message)
        self.assertRegex(message, r"line \d+")
        self.assertIn("Someone Else", message)

    def test_a_removed_section_is_refused(self):
        readme = (self.root / "README.md").read_text(encoding="utf-8")
        start = readme.index("## Provenance and credits")
        end = readme.index("## License")
        (self.root / "README.md").write_text(readme[:start] + readme[end:], encoding="utf-8")
        self.assertRefused("has no '## Provenance and credits' section")

    def test_an_edited_notice_is_refused_with_its_first_difference(self):
        self.edit("NOTICE", "Licence: MIT", "Licence: GPL-3.0")
        with self.assertRaises(SystemExit) as caught:
            self.check()
        message = str(caught.exception)
        self.assertIn("NOTICE differs", message)
        self.assertIn("PV17", message)
        self.assertIn("GPL-3.0", message)

    def test_a_record_changed_without_rendering_again_is_refused(self):
        record = json.loads((self.root / "provenance.json").read_text(encoding="utf-8"))
        record["source"]["upstreams"][0]["credit"] = "Changed Credit"
        (self.root / "provenance.json").write_text(json.dumps(record, indent=2) + "\n", encoding="utf-8")
        self.assertRefused("PV17")

    def test_an_invalid_record_is_refused(self):
        record = json.loads((self.root / "provenance.json").read_text(encoding="utf-8"))
        record["source"]["origin"] = "native"
        (self.root / "provenance.json").write_text(json.dumps(record, indent=2) + "\n", encoding="utf-8")
        self.assertRefused("provenance.json")

    def test_the_manifest_credits_must_agree(self):
        self.edit_manifest(lambda m: m["credits"].update(line="Made by someone else."))
        self.assertRefused("credits")
        self.edit_manifest(lambda m: m.pop("credits"))
        self.assertRefused("credits")

    def test_deleting_the_record_does_not_skip_the_check(self):
        self.edit("README.md", "| Example Alpha Authors |", "| Someone Else |")
        (self.root / "provenance.json").unlink()
        warned = []
        with self.assertRaises(SystemExit) as caught:
            self.build.check(self.root, None, warn=warned.append)
        message = str(caught.exception)
        self.assertIn("provenance.json is missing", message)
        self.assertIn("PV17", message)
        self.assertIn("README.md's '## Provenance and credits' section", message)
        self.assertIn("manifest.json's credits", message)
        self.assertIn("NOTICE's curator line", message)
        self.assertEqual(warned, [])

    def test_each_thing_rendered_from_a_record_needs_the_record(self):
        (self.root / "provenance.json").unlink()
        readme = (self.root / "README.md").read_text(encoding="utf-8")
        start, end = readme.index("## Provenance and credits"), readme.index("## License")
        notice = (self.root / "NOTICE").read_text(encoding="utf-8")
        manifest = json.loads((self.root / "manifest.json").read_text(encoding="utf-8"))
        parts = {
            "README.md's '## Provenance and credits' section": ("README.md", readme, readme[:start] + readme[end:]),
            "NOTICE's curator line": ("NOTICE", notice, notice[: notice.index("\nComponents\n") + 1]),
            "manifest.json's credits": (
                "manifest.json",
                json.dumps(manifest, indent=2) + "\n",
                json.dumps({k: v for k, v in manifest.items() if k != "credits"}, indent=2) + "\n",
            ),
        }

        def leave(kept):
            for name, (relative, rendered, legacy) in parts.items():
                (self.root / relative).write_text(rendered if name == kept else legacy, encoding="utf-8")

        for kept in parts:
            with self.subTest(left=kept):
                leave(kept)
                with self.assertRaises(SystemExit) as caught:
                    self.check()
                message = str(caught.exception)
                self.assertIn(kept, message)
                for other in set(parts) - {kept}:
                    self.assertNotIn(other, message)
        # With all three gone it is the legacy case: a warning, not a refusal.
        leave(None)
        warned = []
        self.build.check(self.root, None, warn=warned.append)
        self.assertEqual(len(warned), 1)
        self.assertIn("provenance.json is missing", warned[0])

    def test_a_dependency_added_to_pyproject_needs_a_record_entry(self):
        self.edit("pyproject.toml", '    "pydantic>=2.11.7,<3",\n', '    "pydantic>=2.11.7,<3",\n    "rdkit==2026.9.2; sys_platform != \'win32\'",\n')
        with self.assertRaises(SystemExit) as caught:
            self.check()
        message = str(caught.exception)
        self.assertIn("depends on rdkit", message)
        self.assertIn("PV17", message)

    def test_the_record_must_name_every_kit_dependency(self):
        record = json.loads((self.root / "provenance.json").read_text(encoding="utf-8"))
        record["source"]["upstreams"] = [u for u in record["source"]["upstreams"] if u["display"] != "HTTPX"]
        (self.root / "provenance.json").write_text(json.dumps(record, indent=2) + "\n", encoding="utf-8")
        self.assertRefused("depends on httpx")

    def test_the_record_must_name_the_mcp_sdk_the_vendored_kit_imports(self):
        record = json.loads((self.root / "provenance.json").read_text(encoding="utf-8"))
        self.assertNotIn("mcp", declared(self.edit_text("pyproject.toml")))
        record["source"]["upstreams"] = [u for u in record["source"]["upstreams"] if u.get("name") != "mcp"]
        (self.root / "provenance.json").write_text(json.dumps(record, indent=2) + "\n", encoding="utf-8")
        with self.assertRaises(SystemExit) as caught:
            self.check()
        message = str(caught.exception)
        self.assertIn("depends on mcp (mcp: the vendored kit imports mcp)", message)
        self.assertIn("PV17", message)

    def test_a_module_the_adapter_imports_needs_a_record_entry(self):
        (self.root / "src" / "sampleagent" / "lab_tools.py").write_text(
            '"""Typed tools."""\n\n\ndef connect():\n    import lamindb_setup\n\n    return lamindb_setup\n', encoding="utf-8")
        with self.assertRaises(SystemExit) as caught:
            self.check()
        message = str(caught.exception)
        self.assertIn("depends on lamindb-setup (lamindb-setup: src/sampleagent/lab_tools.py imports lamindb_setup)", message)
        self.assertIn("PV17", message)

    def test_a_module_outside_the_import_map_is_not_read_as_a_dependency(self):
        # The map is the whole list the build recognises; such a package is declared in pyproject.toml.
        (self.root / "src" / "sampleagent" / "lab_tools.py").write_text("import sampleagent_private_helper  # noqa\n", encoding="utf-8")
        self.check()

    def test_a_module_that_does_not_parse_is_refused(self):
        (self.root / "src" / "sampleagent" / "lab_tools.py").write_text("def broken(:\n", encoding="utf-8")
        self.assertRefused("src/sampleagent/lab_tools.py")

    def edit_text(self, relative):
        return (self.root / relative).read_text(encoding="utf-8")

    def test_the_record_copyright_line_is_the_labs(self):
        record = json.loads((self.root / "provenance.json").read_text(encoding="utf-8"))
        record["copyright"] = "Copyright 2026 The Regents of the University of California"
        (self.root / "provenance.json").write_text(json.dumps(record, indent=2) + "\n", encoding="utf-8")
        self.assertRefused("Baranzini Lab, University of California, San Francisco")

    def test_a_record_with_copied_code_is_refused_by_the_build(self):
        record = json.loads((self.root / "provenance.json").read_text(encoding="utf-8"))
        record["source"]["origin"] = "adapted"
        record["source"]["changes"] = "Changed."
        record["source"]["upstreams"][0]["use"] = ["code"]
        (self.root / "provenance.json").write_text(json.dumps(record, indent=2) + "\n", encoding="utf-8")
        self.assertRefused("the kit cannot carry this record")

    def test_the_build_script_reads_the_kits_fixed_texts(self):
        from brxt_kit import provenance

        self.assertEqual(self.build.SECTION_HEADING, provenance.SECTION_HEADING)
        self.assertEqual(self.build.CURATED_BY, provenance.CURATED_BY)


class LegacyBuild(Rendered):
    """A spec without a provenance key still renders and builds, with a warning."""

    fixture = "single-adapter.json"

    def test_it_builds_with_a_warning(self):
        warned = []
        manifest, files = self.build.check(self.root, None, warn=warned.append)
        self.assertEqual(len(warned), 1)
        self.assertIn("provenance.json", warned[0])
        self.assertIn("PV17", warned[0])
        self.assertNotIn("credits", manifest)
        self.assertFalse((self.root / "provenance.json").exists())
        self.assertNotIn("## Provenance and credits", (self.root / "README.md").read_text(encoding="utf-8"))
        self.assertEqual((self.root / "NOTICE").read_text(encoding="utf-8"), (
            "SingleAgent\n"
            f"Copyright {new_adapter.datetime.date.today().year} Baranzini Lab, University of California, San Francisco\n\n"
            "Licensed under the Apache License, Version 2.0.\n\n"
            "Built with the Biorouter BRXT adapter kit 1.2.2 (Apache-2.0), whose\n"
            "files are vendored under src/singleagent/_kit/ and tests/kit_testing/.\n"
        ))

    def test_the_generator_warns(self):
        warnings = new_adapter.source_warnings(self.source)
        self.assertEqual(len(warnings), 1)
        self.assertIn("provenance", warnings[0])
        self.assertEqual(new_adapter.source_warnings(load_source("sample-adapter.json")), [])


class TombstoneProvenance(Rendered):
    fixture = "tombstone-adapter.json"

    def test_a_retired_release_carries_the_section_and_says_where_its_content_went(self):
        readme = (self.root / "README.md").read_text(encoding="utf-8")
        self.assertIn("## Provenance and credits", readme)
        self.assertIn("Its content now lives in laboratory-automation-planning.", readme)
        self.check()


class GeneratorProvenance(unittest.TestCase):
    def test_an_invalid_record_is_refused_by_the_generator(self):
        source = load_source("sample-adapter.json")
        source["provenance"]["source"]["origin"] = "native"
        with self.assertRaises(SystemExit) as caught:
            new_adapter.plan(source)
        self.assertIn("provenance", str(caught.exception))

    def test_the_copyright_year_is_taken_from_the_spec(self):
        source = load_source("sample-adapter.json")
        source["copyright_year"] = "2025"
        _, files = new_adapter.plan(source)
        self.assertIn("Copyright 2025 Baranzini Lab", files["NOTICE"])
        self.assertEqual(json.loads(files["provenance.json"])["copyright"],
                         "Copyright 2025 Baranzini Lab, University of California, San Francisco")
        source["copyright_year"] = "20x5"
        with self.assertRaises(SystemExit):
            new_adapter.plan(source)

    def test_with_a_record_the_copyright_holder_is_the_labs(self):
        source = load_source("sample-adapter.json")
        source["copyright_holder"] = "The Regents of the University of California"
        with self.assertRaises(SystemExit) as caught:
            new_adapter.plan(source)
        self.assertIn("copyright_holder", str(caught.exception))
        self.assertIn("Baranzini Lab, University of California, San Francisco", str(caught.exception))
        source["copyright_holder"] = "Baranzini Lab, University of California, San Francisco"
        new_adapter.plan(source)
        # Without a record the kit 1.0 NOTICE keeps whatever holder the spec names.
        legacy = load_source("single-adapter.json")
        legacy["copyright_holder"] = "The Regents of the University of California"
        _, files = new_adapter.plan(legacy)
        self.assertIn("The Regents of the University of California", files["NOTICE"])

    def test_a_record_without_a_kit_dependency_is_refused(self):
        source = load_source("sample-adapter.json")
        ups = source["provenance"]["source"]["upstreams"]
        source["provenance"]["source"]["upstreams"] = [u for u in ups if u["display"] not in ("HTTPX", "Pydantic")]
        with self.assertRaises(SystemExit) as caught:
            new_adapter.plan(source)
        self.assertIn("depends on httpx, pydantic", str(caught.exception))
        source["provenance"]["source"]["upstreams"] = ups
        _, files = new_adapter.plan(source)
        for name in ("FastMCP, version 4.2.3", "HTTPX, version 0.28.1", "Pydantic, version 2.13.4", "MCP Python SDK, version 2.3.0"):
            self.assertIn(f"* {name}, installed as a dependency\n", files["NOTICE"])
        self.assertIn("  Copyright © 2019, [Encode OSS Ltd](https://www.encode.io/).\n  Licence: BSD-3-Clause\n", files["NOTICE"])
        self.assertIn("  Copyright (c) 2024 Anthropic, PBC\n  Licence: MIT\n", files["NOTICE"])

    def test_a_record_without_the_mcp_sdk_the_kit_imports_is_refused(self):
        source = load_source("sample-adapter.json")
        ups = source["provenance"]["source"]["upstreams"]
        source["provenance"]["source"]["upstreams"] = [u for u in ups if u.get("name") != "mcp"]
        self.assertEqual(len(source["provenance"]["source"]["upstreams"]), len(ups) - 1)
        with self.assertRaises(SystemExit) as caught:
            new_adapter.plan(source)
        message = str(caught.exception)
        self.assertIn("depends on mcp (mcp: the vendored kit imports mcp)", message)
        _, files = new_adapter.plan(load_source("sample-adapter.json"))
        self.assertNotIn("mcp", declared(files["pyproject.toml"]))

    def test_the_generator_refuses_what_the_kit_cannot_ship(self):
        cases = {
            "code copied under MIT": lambda u: u.update(use=["code"]),
            "bundled": lambda u: u.update(use=["bundled"]),
            "bundled with changes": lambda u: u.update(use=["bundled-modified"]),
        }
        for what, change in cases.items():
            with self.subTest(what=what):
                source = load_source("sample-adapter.json")
                source["provenance"]["source"].update(origin="third-party" if "bundled" in what else "adapted", changes="Changed.")
                change(source["provenance"]["source"]["upstreams"][0])
                with self.assertRaises(SystemExit) as caught:
                    new_adapter.plan(source)
                self.assertIn("the kit cannot carry this record", str(caught.exception))

    def test_the_spec_file_accepts_the_new_keys(self):
        tmp = Path(tempfile.mkdtemp(prefix="brxt-gen-"))
        try:
            path = tmp / "spec.json"
            path.write_text(json.dumps(load_source("sample-adapter.json")), encoding="utf-8")
            self.assertIn("provenance", new_adapter.load_source(path))
        finally:
            shutil.rmtree(tmp, ignore_errors=True)


class GeneratorRules(unittest.TestCase):
    def test_sunset_and_tombstone_skills_must_be_moved_notices(self):
        source = load_source("sunset-adapter.json")
        source["skills"] = [{"name": "old-search-evidence", "description": "still here", "form": "tools"}]
        with self.assertRaises(SystemExit):
            new_adapter.plan(source)

    def test_a_dropped_previous_skill_is_refused(self):
        tmp = Path(tempfile.mkdtemp(prefix="brxt-gen-"))
        try:
            previous = tmp / "old.brxt"
            with zipfile.ZipFile(previous, "w") as archive:
                archive.writestr("skills/sample-tools/SKILL.md", "x")
                archive.writestr("skills/legacy-skill/SKILL.md", "x")
            with self.assertRaises(SystemExit) as caught:
                new_adapter.plan(load_source("sample-adapter.json"), previous)
            self.assertIn("legacy-skill", str(caught.exception))
        finally:
            shutil.rmtree(tmp, ignore_errors=True)

    def test_unknown_keys_are_refused(self):
        tmp = Path(tempfile.mkdtemp(prefix="brxt-gen-"))
        try:
            source = load_source("single-adapter.json")
            source["manifest"]["extra"] = True
            path = tmp / "spec.json"
            path.write_text(json.dumps(source), encoding="utf-8")
            with self.assertRaises(SystemExit):
                new_adapter.load_source(path)
        finally:
            shutil.rmtree(tmp, ignore_errors=True)

    def test_existing_files_are_not_overwritten_without_force(self):
        tmp = Path(tempfile.mkdtemp(prefix="brxt-gen-"))
        try:
            source = load_source("single-adapter.json")
            _, files = new_adapter.plan(source)
            new_adapter.write(tmp, files, force=False)
            (tmp / "README.md").write_text("hand edited\n", encoding="utf-8")
            (tmp / "scripts" / "build_brxt.sh").write_text("#!/bin/sh\n", encoding="utf-8")
            with self.assertRaises(SystemExit):
                new_adapter.write(tmp, files, force=False)
            others = new_adapter.write(tmp, files, force=True)
            self.assertIn("scripts/build_brxt.sh", others)
            self.assertNotEqual((tmp / "README.md").read_text(encoding="utf-8"), "hand edited\n")
        finally:
            shutil.rmtree(tmp, ignore_errors=True)

    def test_rendered_files_hold_no_placeholder(self):
        for fixture in ("sample-adapter.json", "single-adapter.json", "sunset-adapter.json", "tombstone-adapter.json"):
            _, files = new_adapter.plan(load_source(fixture))
            for relative, text in files.items():
                self.assertNotRegex(text, r"@@[A-Z_]+@@", f"{fixture}: {relative}")

    def test_rendered_workflows_pin_every_action_by_commit(self):
        # An action named by a tag runs whatever the tag points at on the day the job
        # starts, and the release workflow holds contents: write. Every action is a full
        # commit SHA followed by the release it carries.
        pinned = re.compile(r"^\s*-?\s*uses:\s*[A-Za-z0-9_.-]+/[A-Za-z0-9_./-]+@[0-9a-f]{40} # v\d+\.\d+\.\d+$")
        for fixture in ("sample-adapter.json", "single-adapter.json", "sunset-adapter.json", "tombstone-adapter.json"):
            _, files = new_adapter.plan(load_source(fixture))
            workflows = {relative: text for relative, text in files.items() if relative.startswith(".github/workflows/")}
            self.assertEqual(sorted(workflows), [".github/workflows/ci.yml", ".github/workflows/release.yml"], fixture)
            for relative, text in workflows.items():
                uses = [line for line in text.splitlines() if re.match(r"^\s*-?\s*uses:", line)]
                self.assertTrue(uses, f"{fixture}: {relative}")
                for line in uses:
                    self.assertRegex(line, pinned, f"{fixture}: {relative}")

    def test_rendered_uv_commands_keep_to_the_lock(self):
        # OP-P0-11. A sync installs what uv.lock names (`--locked`, which also
        # refuses a lock that no longer matches pyproject.toml) and a run uses the
        # lock as it is (`--frozen`), so CI, a release and a developer following
        # the README never resolve dependencies again by accident. Biorouter does
        # the same when it installs and starts the bundle. The vendored kit is
        # left out: it changes only with a kit release.
        command = re.compile(r"\buv (sync|run)\b[^\n`]*")
        for fixture in ("sample-adapter.json", "single-adapter.json", "sunset-adapter.json", "tombstone-adapter.json"):
            spec, files = new_adapter.plan(load_source(fixture))
            vendored = (f"src/{spec.package}/_kit/", "tests/kit_testing/")
            checked = 0
            for relative, text in files.items():
                if relative.startswith(vendored):
                    continue
                for match in command.finditer(text):
                    checked += 1
                    line = match.group(0)
                    if match.group(1) == "sync":
                        self.assertRegex(line, r"^uv sync --locked\b", f"{fixture}: {relative}: {line}")
                    else:
                        self.assertRegex(line, r"^uv run --frozen\b", f"{fixture}: {relative}: {line}")
            # The workflows and the README each name both commands.
            self.assertGreaterEqual(checked, 8, fixture)


if __name__ == "__main__":
    unittest.main()
