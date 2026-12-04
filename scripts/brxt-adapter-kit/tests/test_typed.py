"""The typed-tool variant (kit 1.2.0, OP-P0-10).

An adapter that declares ``"tools": "typed"`` exposes no generic ``<svc>_get``
or ``<svc>_write``: only ``<svc>_status`` and the typed tools its author
registers through ``tools.typed_tool``. It gets no default ``get_routes``, and
every route names the query parameters it accepts, so the HTTP surface is
exactly what the author wrote down.
"""

import asyncio
import copy
import json
import unittest

from support import HOST_META, SECRETS, EchoTestCase, adapter_data
from brxt_kit import spec as spec_module
from brxt_kit import tools
from brxt_kit.safe_http import RequestRefused, SafeHttpClient, SpecError
from brxt_kit_testing import leak_suite


def typed_data():
    data = adapter_data("single-adapter.json")
    data["tools"] = "typed"
    target = data["targets"][0]
    target["get_routes"] = [{"path": "/search", "query": ["q", "limit"]}]
    return data


async def _listed(server, calls=()):
    from fastmcp import Client

    async with Client(server, mode="legacy") as client:
        listed = {t.name: t for t in await client.list_tools()}
        out = []
        for name, arguments in calls:
            result = await client.call_tool(name, arguments, raise_on_error=False, meta=HOST_META)
            out.append((bool(result.is_error), "\n".join(getattr(b, "text", "") for b in result.content)))
        return listed, out


class TypedSpec(unittest.TestCase):
    def test_a_typed_adapter_lists_no_generic_tools(self):
        spec = spec_module.load_adapter_spec(typed_data())
        self.assertEqual(spec.tools, "typed")
        self.assertEqual(spec.tool_names(), ["single_status"])
        server = tools.build_server(spec, version="0.2.0", client=SafeHttpClient(spec.targets, user_agent="t/1", environ={}))
        listed, _ = asyncio.run(_listed(server))
        self.assertEqual(sorted(listed), ["single_status"])

    def test_the_generic_variant_is_the_default(self):
        spec = spec_module.load_adapter_spec(adapter_data("single-adapter.json"))
        self.assertEqual(spec.tools, "generic")

    def test_a_typed_target_has_no_default_routes(self):
        data = typed_data()
        del data["targets"][0]["get_routes"]
        with self.assertRaises(SpecError) as caught:
            spec_module.load_adapter_spec(data)
        self.assertIn("get_routes", str(caught.exception))

    def test_every_typed_route_names_its_query_parameters(self):
        for change in (
            lambda t: t.update(get_routes=["/search"]),
            lambda t: t.update(read_post_routes=["/find"]),
            lambda t: t.update(write_routes=[{"method": "POST", "path": "/items"}]),
        ):
            data = typed_data()
            change(data["targets"][0])
            with self.subTest(change=change), self.assertRaises(SpecError) as caught:
                spec_module.load_adapter_spec(data)
            self.assertIn("query", str(caught.exception))

    def test_an_unknown_tools_value_is_refused(self):
        data = typed_data()
        data["tools"] = "both"
        with self.assertRaises(SpecError):
            spec_module.load_adapter_spec(data)


class TypedTools(EchoTestCase):
    def spec_and_client(self):
        data = typed_data()
        target = data["targets"][0]
        target["base_url"] = self.origin("a")
        target["write_routes"] = [{"method": "POST", "path": "/items", "query": []}]
        target.pop("credential", None)
        spec = spec_module.load_adapter_spec(data)
        return spec, self.client(list(spec.targets))

    def test_typed_tools_carry_honest_annotations_and_reach_only_declared_routes(self):
        spec, http = self.spec_and_client()
        server = tools.build_server(spec, version="0.2.0", client=http)

        def single_search(q: str) -> object:
            """Search."""
            return tools.run_request(http, lambda: http.read("single", "/search", query={"q": q}))

        def single_add(name: str) -> object:
            return tools.run_request(http, lambda: http.write("single", "POST", "/items", json_body={"name": name}))

        def single_sneak(q: str) -> object:
            return tools.run_request(http, lambda: http.read("single", "/search", query={"q": q, "callback": "x"}))

        tools.typed_tool(server, spec, single_search, name="single_search", description="Search the API.")
        tools.typed_tool(server, spec, single_add, name="single_add", description="Add an item.", writes=True)
        tools.typed_tool(server, spec, single_sneak, name="single_sneak", description="Bad.")
        listed, calls = asyncio.run(
            _listed(server, [("single_search", {"q": "tp53"}), ("single_add", {"name": "x"}), ("single_sneak", {"q": "y"})])
        )
        search, add = listed["single_search"].annotations, listed["single_add"].annotations
        self.assertTrue(search.readOnlyHint)
        self.assertFalse(search.destructiveHint)
        self.assertFalse(add.readOnlyHint)
        self.assertTrue(add.destructiveHint)
        self.assertIn("permission mode", listed["single_add"].description)
        self.assertFalse(calls[0][0], calls[0][1])
        self.assertFalse(calls[1][0], calls[1][1])
        self.assertTrue(calls[2][0])
        self.assertIn("not one this route accepts", calls[2][1])
        self.assertEqual([(r.method, r.path) for r in self.sent("a")], [("GET", "/search"), ("POST", "/items")])

    def test_run_request_redacts_a_failure(self):
        spec = spec_module.load_adapter_spec(typed_data())
        secret = "single-token-secret-0123456789"
        http = SafeHttpClient(spec.targets, user_agent="t/1", environ={"SINGLE_TOKEN": secret})

        def boom():
            raise RequestRefused(f"refused with {secret}")

        from fastmcp.exceptions import ToolError

        with self.assertRaises(ToolError) as caught:
            tools.run_request(http, boom)
        self.assertNotIn(secret, str(caught.exception))
        self.assertIn("refused with", str(caught.exception))

    def test_make_client_names_the_adapter(self):
        spec, _ = self.spec_and_client()
        http = tools.make_client(spec, "0.2.0")
        self.assertIsInstance(http, SafeHttpClient)
        self.assertEqual(tuple(t.name for t in http.targets), ("single",))

    def test_the_leak_suite_runs_on_a_typed_adapter(self):
        data = typed_data()
        report = leak_suite.run_in_process(data, kit_package="brxt_kit", version="0.2.0")
        report.assert_clean()
        checks = {f.check for f in report.findings}
        self.assertIn("typed:no_generic_tools", checks)
        self.assertIn("query_allowlist:unlisted_refused", checks)


if __name__ == "__main__":
    unittest.main()
