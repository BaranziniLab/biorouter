"""Kit 1.2.0 (OP-P0-10): the network floor safe_http keeps under every request.

* An address floor: a host that resolves to any address that is not public
  (loopback, private, link local, cloud metadata, carrier NAT, multicast,
  reserved, and IPv6 forms that embed one of those) is refused before a
  connection opens. The address that passed is the one the connection uses:
  the host is resolved once per call and never again.
* No environment trust: proxies, SSL_CERT_FILE and netrc in the environment are
  never read, and asking for them is a declaration error.
* Header values are checked before anything is sent.
* A route may name the query parameters it accepts.
* Every redirect hop is held to the rules of the first request.
* Requests to one target are paced, and one short Retry-After is honoured on a read.
* Downloads carry no credential, reach only a declared host and port, need a
  tool registered as a change, and are written by a safe file writer inside the
  one folder the target's setting names.
* The runtime honours no test hook: what a test needs it passes in, or patches
  from the testing half, which no bundle carries.
"""

import hashlib
import inspect
import ipaddress
import json
import os
import socket
import stat
import subprocess
import sys
import tempfile
import threading
import time
import types
import unittest
import urllib.parse
from pathlib import Path
from unittest import mock

from support import LOOPBACK, SECRETS, EchoTestCase, adapter_data
from brxt_kit import safe_files, safe_http
from brxt_kit import spec as spec_module
from brxt_kit.safe_http import (
    Credential,
    NetworkPolicy,
    NotConfigured,
    RequestRefused,
    SafeHttpClient,
    SpecError,
    Target,
    UpstreamError,
    WriteRoute,
)

NOT_PUBLIC = (
    "127.0.0.1", "127.1.2.3", "::1", "10.0.0.1", "172.16.5.4", "192.168.1.1", "169.254.169.254",
    "169.254.170.2", "100.64.0.1", "100.100.100.200", "0.0.0.0", "255.255.255.255", "224.0.0.1",
    "239.255.255.250", "198.18.0.1", "240.0.0.1", "192.0.0.1", "192.0.2.1", "::ffff:127.0.0.1",
    "::ffff:10.0.0.1", "::ffff:169.254.169.254", "2002:7f00:1::1", "2002:a9fe:a9fe::1",
    "2001:0:4136:e378:8000:63bf:80ff:fffe", "64:ff9b::7f00:1", "64:ff9b::a9fe:a9fe", "fd00:ec2::254",
    "fe80::1", "fc00::1", "fd12:3456::1", "ff02::1", "::", "::127.0.0.1",
)
PUBLIC = ("93.184.216.34", "8.8.8.8", "1.1.1.1", "2606:2800:220:1:248:1893:25c8:1946", "2001:4860:4860::8888")
PRIVATE_ONLY = ("10.0.0.1", "172.16.5.4", "192.168.1.1", "fd12:3456::1")
NEVER = ("127.0.0.1", "::1", "169.254.169.254", "100.100.100.200", "fd00:ec2::254", "fe80::1", "::ffff:127.0.0.1", "0.0.0.0")


class AddressFloor(unittest.TestCase):
    def test_every_address_that_is_not_public_is_refused(self):
        for address in NOT_PUBLIC:
            with self.subTest(address=address):
                self.assertIsNotNone(safe_http.address_refusal(address))
        for address in PUBLIC:
            with self.subTest(address=address):
                self.assertIsNone(safe_http.address_refusal(address))

    def test_a_private_network_target_still_refuses_loopback_link_local_and_metadata(self):
        for address in PRIVATE_ONLY:
            with self.subTest(address=address):
                self.assertIsNone(safe_http.address_refusal(address, allow_private=True))
        for address in NEVER:
            with self.subTest(address=address):
                self.assertIsNotNone(safe_http.address_refusal(address, allow_private=True))

    def test_the_loopback_allowance_is_loopback_only(self):
        self.assertIsNone(safe_http.address_refusal("127.0.0.1", allow_loopback=True))
        self.assertIsNone(safe_http.address_refusal("::1", allow_loopback=True))
        for address in ("169.254.169.254", "10.0.0.1", "100.100.100.200", "fd00:ec2::254"):
            self.assertIsNotNone(safe_http.address_refusal(address, allow_loopback=True))

    def test_an_unreadable_address_is_refused(self):
        for bad in ("", "localhost", "999.1.1.1", "1.2.3"):
            self.assertIsNotNone(safe_http.address_refusal(bad))

    def test_a_private_network_target_is_declared_in_adapter_json(self):
        data = adapter_data("single-adapter.json")
        data["targets"][0]["allow_private_network"] = True
        spec = spec_module.load_adapter_spec(data)
        self.assertTrue(spec.targets[0].allow_private_network)
        data["targets"][0]["allow_private_network"] = "yes"
        with self.assertRaises(SpecError):
            spec_module.load_adapter_spec(data)


class CountingResolver:
    def __init__(self, answers):
        self.answers = answers
        self.calls = []

    def __call__(self, host, port):
        self.calls.append((host, port))
        return list(self.answers.get(host, []))


class PinnedResolution(EchoTestCase):
    def target(self, **extra):
        port = self.fleet["b"].port
        return Target(name="t", base_url=f"https://localhost:{port}/api", credential=Credential(env="A_TOKEN", scheme="bearer"), **extra)

    def http(self, resolver, target=None, allow_loopback=True):
        return SafeHttpClient(
            [target or self.target()],
            user_agent="floor-tests/1",
            environ=dict(SECRETS),
            verify=self.fleet.ca.client_context(),
            network=NetworkPolicy(allow_loopback=allow_loopback, resolver=resolver),
        )

    def test_the_host_is_resolved_once_and_the_vetted_address_is_the_one_used(self):
        resolver = CountingResolver({"localhost": ["127.0.0.1"]})
        http = self.http(resolver)
        origin = self.origin("b")
        location = f"{origin}/api/second"
        with mock.patch("socket.getaddrinfo", side_effect=AssertionError("a second resolution")):
            result = http.read("t", "/first", query={"__redirect_to": location, "__redirect_code": "302"})
        self.assertEqual(result["status_code"], 200, result)
        self.assertEqual(len(result["redirects"]), 1)
        self.assertEqual(len(resolver.calls), 1)
        self.assertEqual([r.path for r in self.sent("b")], ["/api/first", "/api/second"])

    def test_one_address_that_is_not_public_refuses_the_whole_host(self):
        for answers in (["127.0.0.1", "10.0.0.5"], ["169.254.169.254"], ["127.0.0.1", "::ffff:169.254.169.254"]):
            with self.subTest(answers=answers):
                http = self.http(CountingResolver({"localhost": answers}))
                error = self.assertRefused(http.read, "t", "/x")
                self.assertIsInstance(error, RequestRefused)
                self.assertIn("localhost", str(error))

    def test_a_host_that_resolves_to_nothing_is_refused(self):
        http = self.http(CountingResolver({}))
        self.assertRefused(http.read, "t", "/x")

    def test_the_default_policy_refuses_loopback(self):
        target = Target(name="t", base_url=self.origin("a"), credential=Credential(env="A_TOKEN", scheme="bearer"))
        http = SafeHttpClient([target], user_agent="floor-tests/1", environ=dict(SECRETS), verify=self.fleet.ca.client_context())
        error = self.assertRefused(http.read, "t", "/x")
        self.assertIn("not a public address", str(error))

    def test_a_resolver_answer_is_never_taken_from_the_model(self):
        # A full URL on the target's own host reuses the same vetted address; it never names one.
        resolver = CountingResolver({"localhost": ["127.0.0.1"]})
        http = self.http(resolver)
        http.read("t", f"{self.origin('b')}/api/x")
        self.assertEqual(resolver.calls, [("localhost", self.fleet["b"].port)])


class NoEnvironmentTrust(EchoTestCase):
    def test_trust_env_cannot_be_turned_on(self):
        target = Target(name="t", base_url="https://api.example.org")
        with self.assertRaises(SpecError):
            SafeHttpClient([target], user_agent="t/1", environ={}, trust_env=True)

    def test_a_proxy_in_the_environment_is_not_used(self):
        outsider = self.origin("out").replace("https://", "http://")
        target = Target(name="t", base_url=self.origin("a"), credential=Credential(env="A_TOKEN", scheme="bearer"))
        env = {"HTTPS_PROXY": outsider, "https_proxy": outsider, "ALL_PROXY": outsider, "NO_PROXY": ""}
        with mock.patch.dict(os.environ, env):
            self.client([target]).read("t", "/x")
        self.assertEqual([r.server for r in self.sent()], ["a"])

    def test_a_certificate_file_in_the_environment_is_not_trusted(self):
        target = Target(name="t", base_url=self.origin("a"))
        http = SafeHttpClient([target], user_agent="t/1", environ={}, network=LOOPBACK)
        with mock.patch.dict(os.environ, {"SSL_CERT_FILE": str(self.fleet.ca.ca_file), "SSL_CERT_DIR": str(self.fleet.ca.ca_file.parent)}):
            with self.assertRaises(UpstreamError):
                http.read("t", "/x")


class NoTestHookInTheRuntime(EchoTestCase):
    """A released adapter honours no test hook.

    Kit 1.2.0 first read a module a test planted in sys.modules and, when a
    client was built with neither a network policy nor a certificate context,
    trusted that module's certificate file and allowed loopback. Anything that
    could plant the module in an adapter's process turned both floors off. The
    runtime now reads nothing of the kind: a test passes ``network`` and
    ``verify``, or the child process it starts loads the patch that
    ``brxt_kit_testing.echo_server.write_network_hook`` writes, which lives in
    the testing half and never in a bundle.
    """

    def test_a_planted_hook_module_leaves_the_floor_and_the_certificates_alone(self):
        hook = types.ModuleType("brxt_kit_test_network")
        hook.ca_file = str(self.fleet.ca.ca_file)
        hook.allow_loopback = True
        target = Target(name="t", base_url=self.origin("a"))
        with mock.patch.dict(sys.modules, {"brxt_kit_test_network": hook}):
            http = SafeHttpClient([target], user_agent="t/1", environ={})
            error = self.assertRefused(http.read, "t", "/x")
        self.assertIn("loopback", str(error))

    def test_no_runtime_module_reads_a_hook(self):
        self.assertFalse(hasattr(safe_http, "TEST_NETWORK_HOOK"))
        runtime = Path(safe_http.__file__).parent
        for path in sorted(runtime.glob("*.py")):
            text = path.read_text(encoding="utf-8")
            with self.subTest(module=path.name):
                self.assertNotIn("sys.modules", text)
                self.assertNotIn("brxt_kit_test_network", text)
                self.assertNotIn("sitecustomize", text)


class HeaderEncoding(EchoTestCase):
    def test_a_user_agent_outside_ascii_is_a_declaration_error(self):
        with self.assertRaises(SpecError):
            SafeHttpClient([Target(name="t", base_url="https://api.example.org")], user_agent="Biorouter-café/1", environ={})

    def test_a_header_value_is_checked_and_never_echoed(self):
        for value in ("a\x00b", "a\rb", "a\nb", "café", "x" * 9000):
            with self.subTest(value=value[:10]), self.assertRaises(RequestRefused) as caught:
                safe_http.check_header_value("X-Key", value)
            self.assertIn("X-Key", str(caught.exception))
            self.assertNotIn(value, str(caught.exception))
        safe_http.check_header_value("X-Key", "plain-value 1")

    def test_a_basic_user_name_with_a_colon_is_refused(self):
        target = Target(name="t", base_url=self.origin("a"),
                        credential=Credential(env="E_PASSWORD", scheme="basic", username_env="E_USER"))
        http = self.client([target], env={**SECRETS, "E_USER": "lab:admin"})
        error = self.assertRefused(http.read, "t", "/x")
        self.assertIsInstance(error, NotConfigured)
        self.assertIn("E_USER", str(error))

    def test_a_credential_too_long_for_a_header_is_refused(self):
        target = Target(name="t", base_url=self.origin("a"), credential=Credential(env="K", scheme="header", header_name="X-Key"))
        http = self.client([target], env={"K": "k" * 9000})
        error = self.assertRefused(http.read, "t", "/x")
        self.assertNotIn("k" * 100, str(error))


class QueryAllowlists(EchoTestCase):
    def target(self):
        return Target(
            name="t",
            base_url=self.origin("a") + "/api",
            credential=Credential(env="C_KEY", scheme="query", query_param="api_key"),
            get_routes=("/search", "/items/*"),
            query_allowlist=(("/search", ("q", "limit")),),
            env_query=(("email", "CONTACT"),),
            write_routes=(WriteRoute("POST", "/items", query=("dry_run",)), WriteRoute("DELETE", "/items/*")),
        )

    def test_a_listed_parameter_passes_and_the_kit_adds_its_own(self):
        http = self.client([self.target()], env={**SECRETS, "CONTACT": "lab@example.org"})
        http.read("t", "/search", query={"q": "tp53", "limit": 5})
        http.read("t", "/search?q=brca1")
        sent = self.sent("a")
        self.assertEqual(len(sent), 2)
        self.assertIn(("email", "lab@example.org"), sent[0].query)
        self.assertIn(("api_key", SECRETS["C_KEY"]), sent[0].query)

    def test_an_unlisted_parameter_is_refused_before_anything_is_sent(self):
        http = self.client([self.target()])
        for call in (
            lambda: http.read("t", "/search", query={"q": "x", "callback": "evil"}),
            lambda: http.read("t", "/search?q=x&format=xml"),
            lambda: http.read("t", f"{self.origin('a')}/api/search?q=x&debug=1"),
            lambda: http.write("t", "POST", "/items", query={"notify": "all"}),
        ):
            error = self.assertRefused(call)
            self.assertIn("not one this route accepts", str(error))

    def test_a_route_without_a_list_accepts_any_parameter(self):
        http = self.client([self.target()])
        http.read("t", "/items/5", query={"expand": "all"})
        http.write("t", "DELETE", "/items/5", query={"cascade": "true"})
        http.write("t", "POST", "/items", query={"dry_run": "1"}, json_body={})
        self.assertEqual(len(self.sent("a")), 3)

    def test_an_allowlist_names_a_declared_route_and_holds_parameter_names(self):
        with self.assertRaises(SpecError):
            Target(name="t", base_url="https://api.example.org", get_routes=("/a",), query_allowlist=(("/b", ("q",)),))
        with self.assertRaises(SpecError):
            Target(name="t", base_url="https://api.example.org", get_routes=("/a",), query_allowlist=(("/a", ("bad name",)),))
        with self.assertRaises(SpecError):
            WriteRoute("POST", "/a", query=("ok", "no space"))

    def test_adapter_json_routes_can_carry_a_query_list(self):
        data = adapter_data("single-adapter.json")
        target = data["targets"][0]
        target["get_routes"] = [{"path": "/search", "query": ["q", "limit"]}, "/items/*"]
        target["write_routes"] = [{"method": "POST", "path": "/items", "query": ["dry_run"]}]
        spec = spec_module.load_adapter_spec(data)
        parsed = spec.targets[0]
        self.assertEqual(parsed.get_routes, ("/search", "/items/*"))
        self.assertEqual(dict(parsed.query_allowlist), {"/search": ("q", "limit")})
        self.assertEqual(parsed.write_routes[0].query, ("dry_run",))
        for bad in ({"path": "/search", "query": "q"}, {"path": "/search", "extra": 1}, {"query": ["q"]}):
            target["get_routes"] = [bad]
            with self.subTest(bad=bad), self.assertRaises(SpecError):
                spec_module.load_adapter_spec(data)


class RedirectHops(EchoTestCase):
    def target(self):
        return Target(
            name="t",
            base_url=self.origin("a") + "/api",
            credential=Credential(env="A_TOKEN", scheme="bearer"),
            get_routes=("/data/**",),
            query_allowlist=(("/data/**", ("__redirect_to", "__redirect_code", "page")),),
            write_routes=(WriteRoute("POST", "/actions/run"), WriteRoute("POST", "/jobs")),
        )

    def hop(self, location, *, code="302", method="read"):
        http = self.client([self.target()])
        query = {"__redirect_to": location, "__redirect_code": code}
        if method == "read":
            return http.read("t", "/data/x", query=query)
        return http.write("t", "POST", "/jobs", query=query, json_body={})

    def assertNotFollowed(self, result):
        self.assertIn("redirect_refused", result, result)
        self.assertEqual(len(self.sent("a")), 1)
        self.assertNotIn("__redirect_to", json.dumps(result.get("redirect_refused")))

    def test_a_hop_within_the_read_routes_is_followed(self):
        result = self.hop(f"{self.origin('a')}/api/data/y?page=2")
        self.assertNotIn("redirect_refused", result)
        self.assertEqual([r.path for r in self.sent("a")], ["/api/data/x", "/api/data/y"])

    def test_a_hop_outside_the_base_path_is_not_followed(self):
        self.assertNotFollowed(self.hop(f"{self.origin('a')}/admin/data/y"))

    def test_a_hop_to_a_path_no_read_route_names_is_not_followed(self):
        self.assertNotFollowed(self.hop(f"{self.origin('a')}/api/other"))

    def test_a_read_hop_onto_a_write_route_is_not_followed(self):
        for code in ("301", "302", "303", "307", "308"):
            with self.subTest(code=code):
                self.fleet.log.clear()
                self.assertNotFollowed(self.hop(f"{self.origin('a')}/api/actions/run", code=code))

    def test_a_hop_with_a_dot_segment_is_not_followed(self):
        self.assertNotFollowed(self.hop(f"{self.origin('a')}/api/data/%2e%2e/%2e%2e/actions/run"))

    def test_a_hop_with_an_unlisted_parameter_is_not_followed(self):
        self.assertNotFollowed(self.hop(f"{self.origin('a')}/api/data/y?debug=1"))

    def test_a_write_that_keeps_its_method_must_land_on_a_declared_write_route(self):
        for code in ("307", "308"):
            with self.subTest(code=code):
                self.fleet.log.clear()
                self.assertNotFollowed(self.hop(f"{self.origin('a')}/api/data/y", code=code, method="write"))
                self.fleet.log.clear()
                result = self.hop(f"{self.origin('a')}/api/actions/run", code=code, method="write")
                self.assertNotIn("redirect_refused", result)
                self.assertEqual([r.method for r in self.sent("a")], ["POST", "POST"])

    def test_a_write_that_becomes_a_get_must_land_on_a_read_route(self):
        result = self.hop(f"{self.origin('a')}/api/data/done", code="303", method="write")
        self.assertNotIn("redirect_refused", result)
        self.assertEqual([r.method for r in self.sent("a")], ["POST", "GET"])
        self.fleet.log.clear()
        self.assertNotFollowed(self.hop(f"{self.origin('a')}/api/other", code="303", method="write"))


class Pacing(EchoTestCase):
    def target(self, **extra):
        return Target(name="t", base_url=self.origin("a"), credential=Credential(env="A_TOKEN", scheme="bearer"),
                      write_routes=(WriteRoute("POST", "/items"),), **extra)

    def test_requests_to_one_target_are_spaced(self):
        http = self.client([self.target(min_interval_s=0.4)])
        http.read("t", "/one")
        http.read("t", "/two")
        first, second = self.sent("a")
        self.assertGreaterEqual(second.received_at - first.received_at, 0.35)

    def test_threads_share_the_pace(self):
        http = self.client([self.target(min_interval_s=0.3)])
        threads = [threading.Thread(target=http.read, args=("t", f"/p{i}")) for i in range(3)]
        for thread in threads:
            thread.start()
        for thread in threads:
            thread.join()
        times = sorted(r.received_at for r in self.sent("a"))
        self.assertEqual(len(times), 3)
        self.assertGreaterEqual(times[2] - times[0], 0.55)

    def test_an_interval_is_bounded_when_declared(self):
        for bad in (-1, 61, float("nan")):
            with self.assertRaises(SpecError):
                self.target(min_interval_s=bad)

    def test_a_short_retry_after_is_honoured_once_on_a_read(self):
        http = self.client([self.target()])
        key = f"once-{time.monotonic_ns()}"
        result = http.read("t", "/x", query={"__status": "429", "__retry_after": "1", "__once": key})
        self.assertEqual(result["status_code"], 200, result)
        first, second = self.sent("a")
        self.assertGreaterEqual(second.received_at - first.received_at, 0.9)

    def test_a_retry_after_date_is_read(self):
        when = time.strftime("%a, %d %b %Y %H:%M:%S GMT", time.gmtime(time.time() + 2))
        http = self.client([self.target()])
        key = f"once-{time.monotonic_ns()}"
        result = http.read("t", "/x", query={"__status": "503", "__retry_after": when, "__once": key})
        self.assertEqual(result["status_code"], 200, result)
        self.assertEqual(len(self.sent("a")), 2)

    def test_only_one_retry_and_never_a_long_wait(self):
        http = self.client([self.target()])
        result = http.read("t", "/x", query={"__status": "429", "__retry_after": "1"})
        self.assertEqual(result["status_code"], 429)
        self.assertEqual(len(self.sent("a")), 2)
        self.fleet.log.clear()
        started = time.monotonic()
        result = http.read("t", "/x", query={"__status": "429", "__retry_after": "30"})
        self.assertEqual(result["status_code"], 429)
        self.assertEqual(len(self.sent("a")), 1)
        self.assertLess(time.monotonic() - started, 5)

    def test_a_write_is_never_retried(self):
        http = self.client([self.target()])
        key = f"once-{time.monotonic_ns()}"
        result = http.write("t", "POST", "/items", query={"__status": "429", "__retry_after": "1", "__once": key}, json_body={})
        self.assertEqual(result["status_code"], 429)
        self.assertEqual(len(self.sent("a")), 1)


class Downloads(EchoTestCase):
    def setUp(self):
        super().setUp()
        self.dest = Path(tempfile.mkdtemp(prefix="brxt-dl-", dir=self.workdir))
        self.outside = Path(tempfile.mkdtemp(prefix="brxt-outside-", dir=self.workdir))

    def http(self, *hosts, folder=None):
        # Server c is the download host; a, on the same address, is another port.
        # DL_FOLDER is the setting that names the one folder downloads go into.
        target = Target(
            name="files",
            base_url=self.origin("a") + "/api",
            credential=Credential(env="A_TOKEN", scheme="bearer"),
            download_hosts=hosts or (f"127.0.0.1:{self.fleet['c'].port}",),
            download_folder_env="DL_FOLDER",
        )
        env = dict(SECRETS)
        if folder is not False:
            env["DL_FOLDER"] = str(self.dest if folder is None else folder)
        return self.client([target], env=env)

    def assertNothingWritten(self):
        self.assertEqual(list(self.dest.iterdir()), [])
        self.assertEqual(list(self.outside.iterdir()), [])

    def test_a_download_carries_no_credential_and_is_written_safely(self):
        url = f"{self.origin('c')}/files/report.csv?__bytes=100&sig=abc123"
        saved = self.http().download("files", url)
        path = Path(saved["path"])
        self.assertEqual(path.parent, self.dest)
        self.assertEqual(saved["name"], "report.csv")
        self.assertEqual(saved["bytes"], 100)
        self.assertEqual(saved["sha256"], hashlib.sha256(path.read_bytes()).hexdigest())
        self.assertNotIn("sig=abc123", json.dumps(saved))
        if os.name == "posix":
            self.assertEqual(stat.S_IMODE(path.stat().st_mode), 0o600)
        (request,) = self.sent()
        self.assertIsNone(request.header("authorization"))
        self.assertIsNone(request.header("cookie"))
        for value in SECRETS.values():
            self.assertNotIn(value, request.raw_text())

    @unittest.skipUnless(sys.platform == "darwin", "macOS quarantine attribute")
    def test_a_download_is_quarantined_on_macos(self):
        saved = self.http().download("files", f"{self.origin('c')}/x.bin?__bytes=10")
        self.assertTrue(saved["quarantined"])
        found = subprocess.run(["/usr/bin/xattr", "-p", "com.apple.quarantine", saved["path"]], capture_output=True, text=True)
        self.assertEqual(found.returncode, 0, found.stderr)

    def test_a_host_that_is_not_declared_is_refused(self):
        self.assertRefused(self.http().download, "files", f"https://localhost:{self.fleet['b'].port}/x.csv")
        self.assertRefused(self.http().download, "files", f"http://127.0.0.1:{self.fleet['c'].port}/x.csv")
        self.assertRefused(self.http().download, "files", f"https://u:p@127.0.0.1:{self.fleet['c'].port}/x.csv")
        self.assertEqual(list(self.dest.iterdir()), [])

    def test_a_redirect_off_the_declared_hosts_is_not_followed(self):
        location = f"https://localhost:{self.fleet['b'].port}/x.csv"
        query = urllib.parse.urlencode({"__redirect_to": location, "__redirect_code": "302"})
        with self.assertRaises(RequestRefused):
            self.http().download("files", f"{self.origin('c')}/x.csv?{query}")
        self.assertEqual([r.server for r in self.sent()], ["c"])
        self.assertEqual(list(self.dest.iterdir()), [])

    def test_a_plain_host_entry_admits_the_https_port_only(self):
        # "127.0.0.1" means port 443; server c listens elsewhere, so nothing is sent.
        error = self.assertRefused(self.http("127.0.0.1").download, "files", f"{self.origin('c')}/x.csv?__bytes=10")
        self.assertIn(f"127.0.0.1:{self.fleet['c'].port}", str(error))
        self.assertEqual(list(self.dest.iterdir()), [])

    def test_a_host_and_port_entry_admits_that_port_only(self):
        self.assertRefused(self.http().download, "files", f"{self.origin('a')}/x.csv?__bytes=10")
        self.assertEqual(list(self.dest.iterdir()), [])
        saved = self.http().download("files", f"{self.origin('c')}/x.csv?__bytes=10")
        self.assertEqual(saved["bytes"], 10)

    def test_a_redirect_to_another_port_of_the_same_host_is_not_followed(self):
        query = urllib.parse.urlencode({"__redirect_to": f"{self.origin('a')}/x.csv", "__redirect_code": "302"})
        with self.assertRaises(RequestRefused):
            self.http().download("files", f"{self.origin('c')}/x.csv?{query}")
        self.assertEqual([r.server for r in self.sent()], ["c"])
        self.assertEqual(list(self.dest.iterdir()), [])

    def test_a_download_over_its_cap_leaves_no_file(self):
        with self.assertRaises(safe_http.KitError):
            self.http().download("files", f"{self.origin('c')}/big.bin?__bytes=5000", max_bytes=1000)
        self.assertEqual(list(self.dest.iterdir()), [])

    def test_an_existing_file_or_link_is_never_overwritten_or_followed(self):
        (self.dest / "report.csv").write_text("mine", encoding="utf-8")
        outside = self.outside / "victim.txt"
        outside.write_text("keep", encoding="utf-8")
        if os.name == "posix":
            os.symlink(outside, self.dest / "report (1).csv")
        saved = self.http().download("files", f"{self.origin('c')}/report.csv?__bytes=10")
        self.assertEqual((self.dest / "report.csv").read_text(encoding="utf-8"), "mine")
        self.assertEqual(outside.read_text(encoding="utf-8"), "keep")
        self.assertNotIn(saved["name"], {"report.csv", "report (1).csv"} if os.name == "posix" else {"report.csv"})

    @unittest.skipUnless(os.name == "posix", "symbolic links")
    def test_a_declared_folder_that_is_a_link_is_refused(self):
        link = Path(self.workdir) / f"link-{time.monotonic_ns()}"
        os.symlink(self.dest, link)
        self.assertRefused(self.http(folder=link).download, "files", f"{self.origin('c')}/x.csv?__bytes=10")
        self.assertNothingWritten()

    def test_a_download_needs_a_tool_registered_as_a_change(self):
        # Saving a file is a change, so a tool registered as a read
        # (writes=False) cannot download, and nothing is fetched or written.
        url = f"{self.origin('c')}/x.csv?__bytes=10"
        with safe_http._tool_scope("read", "files_lookup"):
            error = self.assertRefused(self.http().download, "files", url)
        self.assertIn("files_lookup", str(error))
        self.assertIn("registered as a read", str(error))
        self.assertNothingWritten()
        with safe_http._tool_scope("write", "files_fetch"):
            saved = self.http().download("files", url)
        self.assertEqual(Path(saved["path"]).parent, self.dest)

    def test_a_download_is_saved_inside_the_declared_folder(self):
        saved = self.http().download("files", f"{self.origin('c')}/report.csv?__bytes=10", "reports/2026")
        path = Path(saved["path"])
        self.assertEqual(path.parent, self.dest / "reports" / "2026")
        self.assertEqual(saved["bytes"], 10)
        self.assertEqual(saved["sha256"], hashlib.sha256(path.read_bytes()).hexdigest())
        self.assertEqual(list(self.outside.iterdir()), [])

    def test_a_folder_outside_the_declared_folder_is_refused(self):
        url = f"{self.origin('c')}/x.csv?__bytes=10"
        for folder in (
            str(self.outside), "/", "../" + self.outside.name, "a/../..", "a/../b", "..", ".", "./a", "a/./b",
            "a//b", "a/", "/a", "a\\b", "..\\x", "C:/x", "C:x", "a\x00b", "a\nb", " ", "a/ ", ".hidden/x",
        ):
            with self.subTest(folder=folder):
                error = self.assertRefused(self.http().download, "files", url, folder)
                self.assertIn("files", str(error))
                self.assertNothingWritten()

    def test_a_folder_that_is_not_text_is_refused(self):
        for folder in (None, 3, b"reports", ["reports"]):
            with self.subTest(folder=folder):
                self.assertRefused(self.http().download, "files", f"{self.origin('c')}/x.csv?__bytes=10", folder)
                self.assertNothingWritten()

    @unittest.skipUnless(os.name == "posix", "symbolic links")
    def test_a_link_inside_the_declared_folder_is_never_followed(self):
        url = f"{self.origin('c')}/x.csv?__bytes=10"
        os.symlink(self.outside, self.dest / "escape")
        (self.dest / "real").mkdir()
        os.symlink(self.outside, self.dest / "real" / "escape")
        for folder in ("escape", "escape/deeper", "real/escape", "real/escape/deeper"):
            with self.subTest(folder=folder):
                self.assertRefused(self.http().download, "files", url, folder)
                self.assertEqual(list(self.outside.iterdir()), [])
        self.assertEqual(sorted(p.name for p in self.dest.iterdir()), ["escape", "real"])

    def test_an_unset_or_relative_folder_setting_refuses_the_download(self):
        url = f"{self.origin('c')}/x.csv?__bytes=10"
        error = self.assertRefused(self.http(folder=False).download, "files", url)
        self.assertIn("DL_FOLDER", str(error))
        for value in ("", "   ", "relative/folder"):
            with self.subTest(value=value):
                error = self.assertRefused(self.http(folder=value).download, "files", url)
                self.assertIn("DL_FOLDER", str(error))
        self.assertNothingWritten()

    def test_a_target_that_downloads_declares_its_folder_setting(self):
        with self.assertRaises(SpecError) as caught:
            Target(name="t", base_url="https://api.example.org", download_hosts=("files.example.org",))
        self.assertIn("download_folder_env", str(caught.exception))
        for bad in ("dl_folder", "1DL", "DL-FOLDER", ""):
            with self.subTest(bad=bad), self.assertRaises(SpecError):
                Target(
                    name="t", base_url="https://api.example.org", download_hosts=("files.example.org",),
                    download_folder_env=bad,
                )
        target = Target(
            name="t", base_url="https://api.example.org", download_hosts=("files.example.org",),
            download_folder_env="DL_FOLDER",
        )
        self.assertIn("DL_FOLDER", target.environment_names())
        # The adapter.json key reaches the target, and its setting is one the
        # spec reads, so the build check requires the manifest to declare it.
        data = adapter_data("single-adapter.json")
        data["targets"][0]["download_hosts"] = ["files.example.org"]
        data["targets"][0]["download_folder_env"] = "DL_FOLDER"
        parsed = spec_module.load_adapter_spec(data)
        self.assertEqual(parsed.targets[0].download_folder_env, "DL_FOLDER")
        self.assertIn("DL_FOLDER", parsed.environment_names())
        del data["targets"][0]["download_folder_env"]
        with self.assertRaises(SpecError):
            spec_module.load_adapter_spec(data)

    def test_download_hosts_are_host_names_with_an_optional_port(self):
        for bad in (
            "https://example.org", "example.org/x", "*.example.org", "", "EXAMPLE.ORG:443", "example.org:",
            "example.org:0", "example.org:65536", "example.org:08443", "example.org:+443", ":443",
            "example.org:443:1", "example.org: 443", "example.org:٣",
        ):
            with self.subTest(bad=bad), self.assertRaises(SpecError):
                Target(name="t", base_url="https://api.example.org", download_hosts=(bad,), download_folder_env="DL_FOLDER")
        target = Target(
            name="t", base_url="https://api.example.org", download_hosts=("files.example.org", "dl.example.org:8443"),
            download_folder_env="DL_FOLDER",
        )
        self.assertEqual(target.download_hosts, ("files.example.org", "dl.example.org:8443"))


class SafeFileNames(unittest.TestCase):
    def test_names_are_reduced_to_a_safe_base_name(self):
        cases = {
            "../../etc/passwd": "passwd",
            "a/b\\c.txt": "c.txt",
            ".bashrc": "bashrc",
            "CON.txt": "_CON.txt",
            "nul": "_nul",
            "": "download",
            "..": "download",
            "rep\x00ort\n.csv": "report.csv",
            "ｆｕｌｌ.txt": "full.txt",
            "report‮gpj.exe": "reportgpj.exe",
            "trailing. ": "trailing",
        }
        for raw, expected in cases.items():
            with self.subTest(raw=raw):
                self.assertEqual(safe_files.sanitize_filename(raw), expected)

    def test_a_long_name_keeps_its_extension(self):
        name = safe_files.sanitize_filename("x" * 300 + ".csv")
        self.assertLessEqual(len(name), 120)
        self.assertTrue(name.endswith(".csv"))


class LogLevels(unittest.TestCase):
    def test_the_http_libraries_log_at_warning(self):
        import logging

        for name in ("httpx", "httpcore"):
            self.assertEqual(logging.getLogger(name).level, logging.WARNING)

    def test_a_rendered_server_logs_at_warning_by_default(self):
        import new_adapter
        from support import load_source

        _, files = new_adapter.plan(load_source("sample-adapter.json"))
        server = files["src/sampleagent/server.py"]
        self.assertIn('"WARNING"', server)
        self.assertNotIn('"INFO"', server)


if __name__ == "__main__":
    unittest.main()
