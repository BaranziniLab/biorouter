"""The run check (OP-P0-07): a kit tool with a floor runs only for a Biorouter that states a version at it.

Biorouter sends its own version on every tools/call as the _meta key
``biorouter-host-version``. A kit adapter or sunset release that declares
``minimum_biorouter_version`` refuses every tool, status included, when the key
is missing, unreadable or older than that floor, with "Update Biorouter to X or
later". Older Biorouter builds send no key, so they fail closed. A tombstone
runs no service and is not gated.

Kit 1.2.1 (PD3) makes the floor optional. No released Biorouter sends the key
yet, so an adapter that declares no floor loads, and its tools run whatever the
host states, as they did before kit 1.2.0.

Kit 1.2.2 holds the release to that: build_brxt.py refuses a spec that declares
a floor while the kit names no Biorouter release that sends the key
(HOST_VERSION_RELEASE, unset in this kit). A later kit names that release, and
then a floor at or above it builds and one below it is refused.
"""

import asyncio
import hashlib
import itertools
import json
import shutil
import sys
import tempfile
import unittest
from pathlib import Path

from support import HOST_VERSION, adapter_data, load_source
import new_adapter
from brxt_kit import spec as spec_module
from brxt_kit import tools
from brxt_kit.safe_http import SafeHttpClient, SpecError

FLOOR = "1.95.0"
REFUSAL = f"Update Biorouter to {FLOOR} or later"
# What build_brxt.py says to a floor while the kit names no Biorouter release that sends the host version.
NO_FLOOR_YET = "Declare no floor until a released Biorouter sends the host version"
# The line of brxt_kit/__init__.py that names no such release (kit 1.2.2).
UNSET_RELEASE = "HOST_VERSION_RELEASE = None"


async def _calls(server, calls):
    from fastmcp import Client

    out = []
    async with Client(server, mode="legacy") as client:
        for name, arguments, meta in calls:
            result = await client.call_tool(name, arguments, raise_on_error=False, meta=meta)
            out.append((bool(result.is_error), "\n".join(getattr(b, "text", "") for b in result.content)))
    return out


def call(server, name, meta=None, arguments=None):
    return asyncio.run(_calls(server, [(name, arguments or {}, meta)]))[0]


def build(fixture="single-adapter.json", data=None):
    spec = spec_module.load_adapter_spec(data or adapter_data(fixture))
    client = SafeHttpClient(spec.targets, user_agent="gate-tests/1", environ={}) if spec.targets else None
    return spec, tools.build_server(spec, version="0.2.0", client=client)


class HostGate(unittest.TestCase):
    def test_the_fixtures_declare_the_floor(self):
        spec, _ = build()
        self.assertEqual(spec.minimum_biorouter_version, FLOOR)
        self.assertEqual(FLOOR, HOST_VERSION)

    def test_no_host_version_is_refused(self):
        _, server = build()
        for meta in (None, {}, {"other": "1.95.0"}, {"biorouter-version": "1.95.0"}):
            is_error, text = call(server, "single_status", meta)
            self.assertTrue(is_error, (meta, text))
            self.assertIn(REFUSAL, text)

    def test_an_older_host_is_refused_and_named(self):
        _, server = build()
        for old in ("1.94.7", "1.95.0-rc.1", "0.0.1", "1.9.99"):
            is_error, text = call(server, "single_status", {"biorouter-host-version": old})
            self.assertTrue(is_error, (old, text))
            self.assertIn(REFUSAL, text)
            self.assertIn(old, text)

    def test_an_unreadable_host_version_is_refused(self):
        _, server = build()
        for bad in ("", "1.95", "v1.95.0", "latest", "1.95.0\n", "01.95.0", " 1.95.0", 195, 1.95, None, ["1.95.0"], {"v": "1.95.0"}):
            is_error, text = call(server, "single_status", {"biorouter-host-version": bad})
            self.assertTrue(is_error, (bad, text))
            self.assertIn(REFUSAL, text)
            # An unreadable value is never echoed back as if it were a version.
            self.assertNotIn("You are running", text)

    def test_the_floor_and_later_run(self):
        _, server = build()
        for ok in ("1.95.0", "1.95.0+build.7", "1.95.1", "1.96.0-rc.1", "2.0.0"):
            is_error, text = call(server, "single_status", {"biorouter-host-version": ok})
            self.assertFalse(is_error, (ok, text))
            self.assertEqual(json.loads(text)["extension"], "singleagent")

    def test_every_tool_of_an_adapter_is_gated(self):
        spec, server = build("sample-adapter.json")
        for name, arguments in (
            ("sample_status", {}),
            ("sample_get", {"target": "open", "path": "/genes/BRCA1"}),
            ("sample_write", {"target": "alpha", "method": "POST", "path": "/items", "json_body": {"x": 1}}),
        ):
            is_error, text = call(server, name, None, arguments)
            self.assertTrue(is_error, (name, text))
            self.assertIn(REFUSAL, text)
            self.assertIn(spec.display_name, text)

    def test_a_typed_tool_added_later_is_gated_too(self):
        spec, server = build()

        def single_lookup() -> str:
            return "ran"

        tools.typed_tool(server, spec, single_lookup, name="single_lookup", description="A typed read.")
        is_error, text = call(server, "single_lookup")
        self.assertTrue(is_error, text)
        self.assertIn(REFUSAL, text)
        is_error, text = call(server, "single_lookup", {"biorouter-host-version": FLOOR})
        self.assertFalse(is_error, text)

    def test_a_sunset_is_gated_and_a_tombstone_is_not(self):
        _, sunset = build("sunset-adapter.json")
        is_error, text = call(sunset, "oldsearch_status")
        self.assertTrue(is_error)
        self.assertIn(REFUSAL, text)
        _, tombstone = build("tombstone-adapter.json")
        is_error, text = call(tombstone, "retired_status")
        self.assertFalse(is_error, text)
        self.assertIn("was retired", text)

    def test_a_declared_floor_must_be_a_version(self):
        for fixture in ("single-adapter.json", "sunset-adapter.json", "tombstone-adapter.json"):
            for bad in ("1.95", "v1.95.0", "", 195, "1.95.0 "):
                data = adapter_data(fixture)
                data["minimum_biorouter_version"] = bad
                with self.assertRaises(SpecError) as caught:
                    spec_module.load_adapter_spec(data)
                self.assertIn("minimum_biorouter_version", str(caught.exception))

    def test_the_status_report_names_the_floor(self):
        _, server = build()
        is_error, text = call(server, "single_status", {"biorouter-host-version": FLOOR})
        self.assertFalse(is_error, text)
        self.assertEqual(json.loads(text)["minimum_biorouter_version"], FLOOR)


def without_floor(fixture):
    data = adapter_data(fixture)
    data.pop("minimum_biorouter_version", None)
    return data


# What a host may state in _meta: nothing at all, other keys, an older or a
# released version, or something that is not a version.
NO_HOST_VERSION = (None, {}, {"other": FLOOR}, {"biorouter-version": FLOOR})
ANY_HOST_VERSION = NO_HOST_VERSION + tuple(
    {"biorouter-host-version": v} for v in ("1.94.9", "0.0.1", FLOOR, "latest", "", 195)
)


class NoFloor(unittest.TestCase):
    """Kit 1.2.1: a spec with no minimum_biorouter_version runs on any Biorouter."""

    def test_an_adapter_or_sunset_with_no_floor_loads(self):
        for fixture in ("single-adapter.json", "sample-adapter.json", "sunset-adapter.json"):
            with self.subTest(fixture):
                spec = spec_module.load_adapter_spec(without_floor(fixture))
                self.assertIsNone(spec.minimum_biorouter_version)

    def test_its_tools_run_whatever_the_host_states(self):
        _, server = build(data=without_floor("single-adapter.json"))
        for meta in ANY_HOST_VERSION:
            with self.subTest(meta=meta):
                is_error, text = call(server, "single_status", meta)
                self.assertFalse(is_error, (meta, text))
                self.assertNotIn("Update Biorouter", text)
                payload = json.loads(text)
                self.assertEqual(payload["extension"], "singleagent")
                self.assertNotIn("minimum_biorouter_version", payload)

    def test_every_tool_of_an_adapter_with_no_floor_runs(self):
        spec, server = build(data=without_floor("sample-adapter.json"))

        def sample_lookup() -> str:
            return "ran"

        tools.typed_tool(server, spec, sample_lookup, name="sample_lookup", description="A typed read.")
        for meta in NO_HOST_VERSION:
            with self.subTest(meta=meta):
                is_error, text = call(server, "sample_status", meta)
                self.assertFalse(is_error, (meta, text))
                is_error, text = call(server, "sample_lookup", meta)
                self.assertFalse(is_error, (meta, text))
                self.assertIn("ran", text)

    def test_a_sunset_with_no_floor_runs_and_keeps_its_notice(self):
        _, server = build(data=without_floor("sunset-adapter.json"))
        is_error, text = call(server, "oldsearch_status")
        self.assertFalse(is_error, text)
        self.assertIn("notice", json.loads(text))

    def test_the_status_report_still_names_the_tool_variant(self):
        _, server = build(data=without_floor("single-adapter.json"))
        is_error, text = call(server, "single_status")
        self.assertFalse(is_error, text)
        self.assertEqual(json.loads(text)["tool_variant"], "generic")

    def test_a_declared_floor_still_refuses_a_missing_or_older_version(self):
        # The same adapter, once with its floor and once without.
        _, gated = build()
        _, open_ = build(data=without_floor("single-adapter.json"))
        for meta in (None, {}, {"biorouter-host-version": "1.94.9"}):
            with self.subTest(meta=meta):
                is_error, text = call(gated, "single_status", meta)
                self.assertTrue(is_error, (meta, text))
                self.assertIn(REFUSAL, text)
                is_error, text = call(open_, "single_status", meta)
                self.assertFalse(is_error, (meta, text))

    def test_a_tombstone_is_not_gated_with_a_floor_or_without(self):
        with_floor = adapter_data("tombstone-adapter.json")
        with_floor["minimum_biorouter_version"] = FLOOR
        for data in (without_floor("tombstone-adapter.json"), with_floor):
            _, server = build(data=data)
            for meta in (None, {"biorouter-host-version": "1.94.9"}):
                with self.subTest(floor=data.get("minimum_biorouter_version"), meta=meta):
                    is_error, text = call(server, "retired_status", meta)
                    self.assertFalse(is_error, text)
                    self.assertIn("was retired", text)


class ManifestFloor(unittest.TestCase):
    def test_the_generator_writes_the_floor_into_the_manifest(self):
        _, files = new_adapter.plan(load_source("sample-adapter.json"))
        manifest = json.loads(files["manifest.json"])
        self.assertEqual(manifest["minimum_biorouter_version"], FLOOR)

    def test_a_manifest_floor_that_differs_is_refused(self):
        source = load_source("sample-adapter.json")
        source["manifest"]["minimum_biorouter_version"] = "1.94.0"
        with self.assertRaises(SystemExit) as caught:
            new_adapter.plan(source)
        self.assertIn("minimum_biorouter_version", str(caught.exception))

    def test_a_source_with_no_floor_generates_and_builds_with_none(self):
        from test_templates import fake_lock, load_script

        tmp = Path(tempfile.mkdtemp(prefix="brxt-nofloor-"))
        try:
            source = load_source("sample-adapter.json")
            source["adapter"].pop("minimum_biorouter_version")
            _, files = new_adapter.plan(source)
            manifest = json.loads(files["manifest.json"])
            self.assertNotIn("minimum_biorouter_version", manifest)
            root = tmp / "sampleagent"
            new_adapter.write(root, files, force=False)
            fake_lock(root, "sampleagent", "0.2.0")
            load_script(root, "build_brxt").check(root)
        finally:
            shutil.rmtree(tmp, ignore_errors=True)
            import sys

            for name in [m for m in sys.modules if m.split(".")[0] == "sampleagent"]:
                del sys.modules[name]

    def test_a_manifest_floor_without_an_adapter_floor_is_refused(self):
        # The app would refuse to install below a floor the adapter does not keep.
        source = load_source("sample-adapter.json")
        source["adapter"].pop("minimum_biorouter_version")
        source["manifest"]["minimum_biorouter_version"] = FLOOR
        with self.assertRaises(SystemExit) as caught:
            new_adapter.plan(source)
        self.assertIn("minimum_biorouter_version", str(caught.exception))

    def test_the_build_refuses_a_manifest_floor_that_differs(self):
        from test_templates import fake_lock, load_script

        tmp = Path(tempfile.mkdtemp(prefix="brxt-floor-"))
        try:
            source = load_source("sample-adapter.json")
            root = tmp / "sampleagent"
            _, files = new_adapter.plan(source)
            new_adapter.write(root, files, force=False)
            fake_lock(root, "sampleagent", "0.2.0")
            # A floor builds only once the kit names a release that sends the host version.
            name_a_release(root, "sampleagent", FLOOR)
            build_script = load_script(root, "build_brxt")
            build_script.check(root)
            manifest = json.loads((root / "manifest.json").read_text(encoding="utf-8"))
            for change in (lambda m: m.update(minimum_biorouter_version="1.94.0"), lambda m: m.pop("minimum_biorouter_version")):
                edited = dict(manifest)
                change(edited)
                (root / "manifest.json").write_text(json.dumps(edited, indent=2) + "\n", encoding="utf-8")
                with self.assertRaises(SystemExit) as caught:
                    build_script.check(root)
                self.assertIn("minimum_biorouter_version", str(caught.exception))
        finally:
            shutil.rmtree(tmp, ignore_errors=True)
            import sys

            for name in [m for m in sys.modules if m.split(".")[0] == "sampleagent"]:
                del sys.modules[name]


def name_a_release(root, package, release):
    """Make the adapter's vendored kit a later kit's, one that names `release`.

    `release` is what that kit's HOST_VERSION_RELEASE says: the first Biorouter
    release that sends biorouter-host-version. The digest in vendored.json moves
    with the file, as vendoring that kit would write it.
    """

    init = root / "src" / package / "_kit" / "__init__.py"
    text = init.read_text(encoding="utf-8")
    if text.count(UNSET_RELEASE) != 1:
        raise AssertionError(f"the vendored kit has no line {UNSET_RELEASE!r}")
    init.write_text(text.replace(UNSET_RELEASE, f"HOST_VERSION_RELEASE = {release!r}", 1), encoding="utf-8")
    record_path = root / "src" / package / "_kit" / "vendored.json"
    record = json.loads(record_path.read_text(encoding="utf-8"))
    record["files"][f"src/{package}/_kit/__init__.py"] = hashlib.sha256(init.read_bytes()).hexdigest()
    record_path.write_text(json.dumps(record, indent=2) + "\n", encoding="utf-8")


# The fixtures a release build renders: an adapter, a sunset and a tombstone.
BUILT_FIXTURES = ("sample-adapter.json", "sunset-adapter.json", "tombstone-adapter.json")


class ReleaseBuildFloor(unittest.TestCase):
    """Kit 1.2.2: the release build refuses a floor until the kit names a Biorouter release that sends the host version."""

    def setUp(self):
        self.tmp = Path(tempfile.mkdtemp(prefix="brxt-release-floor-"))
        self.renders = itertools.count()

    def tearDown(self):
        shutil.rmtree(self.tmp, ignore_errors=True)
        for name in [m for m in sys.modules if m.split(".")[0] in {"sampleagent", "oldsearchagent", "retiredagent"}]:
            del sys.modules[name]

    def render(self, fixture, floor):
        """Render `fixture` with `floor` as its spec's floor (None: none) and return the root, package and build script."""

        from test_templates import fake_lock, load_script

        source = load_source(fixture)
        source["adapter"].pop("minimum_biorouter_version", None)
        source["manifest"].pop("minimum_biorouter_version", None)
        if floor is not None:
            source["adapter"]["minimum_biorouter_version"] = floor
        name = source["manifest"]["name"]
        root = self.tmp / str(next(self.renders)) / name
        _, files = new_adapter.plan(source)
        new_adapter.write(root, files, force=False)
        manifest = json.loads((root / "manifest.json").read_text(encoding="utf-8"))
        self.assertEqual(manifest.get("minimum_biorouter_version"), floor)
        fake_lock(root, name, manifest["version"])
        return root, name.replace("-", "_"), load_script(root, "build_brxt")

    def refusal(self, build_script, root):
        with self.assertRaises(SystemExit) as caught:
            build_script.check(root, warn=[].append)
        return str(caught.exception)

    def test_this_kit_names_no_release_that_sends_the_host_version(self):
        import brxt_kit

        self.assertIsNone(brxt_kit.HOST_VERSION_RELEASE)
        self.assertIn("HOST_VERSION_RELEASE", brxt_kit.__all__)
        source = (Path(brxt_kit.__file__).parent / "__init__.py").read_text(encoding="utf-8")
        self.assertEqual(source.count(UNSET_RELEASE), 1)

    def test_a_floor_is_refused_while_the_kit_names_no_release(self):
        for fixture in BUILT_FIXTURES:
            for floor in (FLOOR, "0.0.1", "99.0.0"):
                with self.subTest(fixture=fixture, floor=floor):
                    root, _, build_script = self.render(fixture, floor)
                    message = self.refusal(build_script, root)
                    self.assertIn(NO_FLOOR_YET, message)
                    self.assertIn(f"minimum_biorouter_version {floor}", message)

    def test_a_spec_with_no_floor_builds_with_this_kit_and_a_later_one(self):
        for fixture in BUILT_FIXTURES:
            with self.subTest(fixture=fixture):
                root, package, build_script = self.render(fixture, None)
                manifest, _ = build_script.check(root, warn=[].append)
                self.assertNotIn("minimum_biorouter_version", manifest)
                name_a_release(root, package, FLOOR)
                manifest, _ = build_script.check(root, warn=[].append)
                self.assertNotIn("minimum_biorouter_version", manifest)

    def test_a_later_kit_builds_a_floor_at_or_above_its_release(self):
        cases = (
            ("sample-adapter.json", "1.95.0", "1.95.0"),
            ("sample-adapter.json", "1.95.0", "1.95.1"),
            ("sample-adapter.json", "1.95.0", "1.96.0"),
            ("sample-adapter.json", "1.95.0", "2.0.0"),
            ("sunset-adapter.json", "1.95.0", "1.95.0"),
            ("tombstone-adapter.json", "1.95.0", "1.96.0"),
        )
        for fixture, release, floor in cases:
            with self.subTest(fixture=fixture, release=release, floor=floor):
                root, package, build_script = self.render(fixture, floor)
                name_a_release(root, package, release)
                manifest, _ = build_script.check(root, warn=[].append)
                self.assertEqual(manifest["minimum_biorouter_version"], floor)

    def test_a_later_kit_refuses_a_floor_below_its_release(self):
        cases = (
            ("sample-adapter.json", "1.95.0", "1.94.9"),
            ("sample-adapter.json", "1.95.0", "1.9.99"),
            ("sample-adapter.json", "1.95.0", "0.0.1"),
            ("sample-adapter.json", "1.95.0", "1.95.0-rc.1"),
            ("sample-adapter.json", "2.0.0", "1.99.99"),
            ("sunset-adapter.json", "1.95.0", "1.94.0"),
            ("tombstone-adapter.json", "1.95.0", "1.0.0"),
        )
        for fixture, release, floor in cases:
            with self.subTest(fixture=fixture, release=release, floor=floor):
                root, package, build_script = self.render(fixture, floor)
                name_a_release(root, package, release)
                message = self.refusal(build_script, root)
                self.assertIn(f"minimum_biorouter_version {floor} is below {release}", message)
                self.assertNotIn(NO_FLOOR_YET, message)

    def test_a_later_kit_whose_release_is_not_a_version_refuses_a_floor(self):
        for release in ("1.95", "v1.95.0", "", "latest", " 1.95.0", 195, ["1.95.0"]):
            with self.subTest(release=release):
                root, package, build_script = self.render("sample-adapter.json", FLOOR)
                name_a_release(root, package, release)
                message = self.refusal(build_script, root)
                self.assertIn("HOST_VERSION_RELEASE", message)
                self.assertIn("is not a version", message)

    def test_the_command_line_refuses_a_floor_with_the_sentence(self):
        root, _, build_script = self.render("sample-adapter.json", FLOOR)
        build_script.ROOT = root
        with self.assertRaises(SystemExit) as caught:
            build_script.main(["--check"])
        self.assertIn("build_brxt: refused: ", str(caught.exception))
        self.assertIn(NO_FLOOR_YET, str(caught.exception))
        self.assertFalse((root / "dist").exists())


if __name__ == "__main__":
    unittest.main()
