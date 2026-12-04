"""The run check (OP-P0-07): a kit tool runs only for a Biorouter that states a version at the floor.

Biorouter sends its own version on every tools/call as the _meta key
``biorouter-host-version``. A kit adapter or sunset release refuses every tool,
status included, when the key is missing, unreadable or older than the floor
adapter.json declares, with "Update Biorouter to X or later". Older Biorouter
builds send no key, so they fail closed. A tombstone runs no service and is not
gated.
"""

import asyncio
import json
import shutil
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

    def test_adapter_and_sunset_must_declare_a_valid_floor(self):
        for fixture in ("single-adapter.json", "sunset-adapter.json"):
            data = adapter_data(fixture)
            data.pop("minimum_biorouter_version")
            with self.assertRaises(SpecError) as caught:
                spec_module.load_adapter_spec(data)
            self.assertIn("minimum_biorouter_version", str(caught.exception))
            for bad in ("1.95", "v1.95.0", "", 195, "1.95.0 "):
                data = adapter_data(fixture)
                data["minimum_biorouter_version"] = bad
                with self.assertRaises(SpecError):
                    spec_module.load_adapter_spec(data)

    def test_the_status_report_names_the_floor(self):
        _, server = build()
        is_error, text = call(server, "single_status", {"biorouter-host-version": FLOOR})
        self.assertFalse(is_error, text)
        self.assertEqual(json.loads(text)["minimum_biorouter_version"], FLOOR)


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

    def test_the_build_refuses_a_manifest_floor_that_differs(self):
        from test_templates import fake_lock, load_script

        tmp = Path(tempfile.mkdtemp(prefix="brxt-floor-"))
        try:
            source = load_source("sample-adapter.json")
            root = tmp / "sampleagent"
            _, files = new_adapter.plan(source)
            new_adapter.write(root, files, force=False)
            fake_lock(root, "sampleagent", "0.2.0")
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


if __name__ == "__main__":
    unittest.main()
