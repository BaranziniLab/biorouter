"""Kit 1.2.1 (PD3): every redirect hop goes through the checks of the first request.

A redirect target is held to what the first request is held to, before
anything is sent to it:

* the scheme, host and port: a read follows a hop only on its target's own
  origin, and a download only to a declared download host over https;
* no user name or password;
* the address floor: a read's hop goes to the address the first request vetted
  (the host is never resolved a second time, so a changed answer cannot move
  it), and a download's hop to a new host goes there only once that host's own
  addresses pass;
* the path rules: under the base path, no dot segment, no backslash, no
  control character, at most MAX_PATH_LENGTH characters;
* the query rules: at most MAX_QUERY_ITEMS parameters, none holding a control
  character, and only those the route accepts.

Each case is offered first as the first request, which is refused before
anything is sent, and then as a redirect, which is not followed. A fragment is
the one difference: a Location may carry one, and it is never sent.
"""

import json
import shutil
import tempfile
import unittest
import urllib.parse
from pathlib import Path

from support import SECRETS, EchoTestCase
from brxt_kit.safe_http import (
    MAX_PATH_LENGTH,
    MAX_QUERY_ITEMS,
    Credential,
    NetworkPolicy,
    RequestRefused,
    SafeHttpClient,
    Target,
)


class CountingResolver:
    """Answers from a table, a different answer for each call when a host lists several."""

    def __init__(self, answers):
        self.answers = {host: list(rounds) for host, rounds in answers.items()}
        self.calls = []

    def __call__(self, host, port):
        self.calls.append((host, port))
        rounds = self.answers.get(host) or [[]]
        return list(rounds[0] if len(rounds) == 1 else rounds.pop(0))


class ReadHops(EchoTestCase):
    """A read's redirect target goes through the first request's checks."""

    def target(self):
        # One segment under /data, so a backslash that a server reads as "/" leaves the route.
        return Target(
            name="t",
            base_url=self.origin("a") + "/api",
            credential=Credential(env="A_TOKEN", scheme="bearer"),
            get_routes=("/data/*",),
        )

    def refused_targets(self):
        a = self.origin("a")
        port = self.fleet["a"].port
        many = "&".join(f"p{i}=1" for i in range(MAX_QUERY_ITEMS + 1))
        return {
            "plain http on the same host and port": f"http://127.0.0.1:{port}/api/data/y",
            "the same address under another host name": f"https://localhost:{port}/api/data/y",
            "another port on the same host": f"{self.origin('c')}/api/data/y",
            "a user name and password": f"https://someone:pw@127.0.0.1:{port}/api/data/y",
            "outside the base path": f"{a}/admin/data/y",
            "a dot segment": f"{a}/api/data/%2e%2e",
            "a backslash": f"{a}/api/data/a\\b",
            "a control character in the query": f"{a}/api/data/y?q=%0d%0a",
            "more query parameters than the limit": f"{a}/api/data/y?{many}",
            "a path longer than the limit": f"{a}/api/data/" + "a" * MAX_PATH_LENGTH,
        }

    def hop(self, http, location, code="302"):
        return http.read("t", "/data/x", query={"__redirect_to": location, "__redirect_code": code})

    def test_a_hop_that_passes_every_check_is_followed(self):
        http = self.client([self.target()])
        result = self.hop(http, f"{self.origin('a')}/api/data/y?q=ok")
        self.assertNotIn("redirect_refused", result, result)
        self.assertEqual([r.path for r in self.sent("a")], ["/api/data/x", "/api/data/y"])

    def test_every_check_refuses_the_first_request_and_the_hop_alike(self):
        http = self.client([self.target()])
        for what, location in self.refused_targets().items():
            with self.subTest(what):
                self.assertRefused(http.read, "t", location)
                for code in ("302", "307"):
                    self.fleet.log.clear()
                    result = self.hop(http, location, code)
                    self.assertIn("redirect_refused", result, (code, result))
                    self.assertEqual([(r.server, r.path) for r in self.sent()], [("a", "/api/data/x")], code)
                    self.assertNotIn("__redirect_to", json.dumps(result["redirect_refused"]))

    def test_the_limits_themselves_are_followed(self):
        http = self.client([self.target()])
        at_limit = "&".join(f"p{i}=1" for i in range(MAX_QUERY_ITEMS))
        long_path = "/data/" + "a" * (MAX_PATH_LENGTH - len("/data/"))
        for what, location in {
            "exactly the query limit": f"{self.origin('a')}/api/data/y?{at_limit}",
            "a path of exactly the limit under the base path": f"{self.origin('a')}/api{long_path}",
        }.items():
            with self.subTest(what):
                self.fleet.log.clear()
                result = self.hop(http, location)
                self.assertNotIn("redirect_refused", result, result)
                self.assertEqual(len(self.sent("a")), 2)

    def test_a_hop_reaches_only_the_address_the_first_request_vetted(self):
        # The second answer would be cloud metadata: the hop never asks again, so it never sees it.
        resolver = CountingResolver({"localhost": [["127.0.0.1"], ["169.254.169.254"]]})
        port = self.fleet["b"].port
        http = SafeHttpClient(
            [Target(name="t", base_url=f"https://localhost:{port}/api", get_routes=("/data/*",))],
            user_agent="hop-tests/1",
            environ=dict(SECRETS),
            verify=self.fleet.ca.client_context(),
            network=NetworkPolicy(allow_loopback=True, resolver=resolver),
        )
        second = f"https://localhost:{port}/api/data/z"
        first = f"https://localhost:{port}/api/data/y?" + urllib.parse.urlencode({"__redirect_to": second, "__redirect_code": "302"})
        result = self.hop(http, first)
        self.assertNotIn("redirect_refused", result, result)
        self.assertEqual(len(result["redirects"]), 2)
        self.assertEqual([r.path for r in self.sent("b")], ["/api/data/x", "/api/data/y", "/api/data/z"])
        self.assertEqual(len(resolver.calls), 1)


class DownloadHops(EchoTestCase):
    """A download's redirect target goes through the first request's checks."""

    def setUp(self):
        super().setUp()
        self.dest = Path(tempfile.mkdtemp(prefix="brxt-hop-dl-", dir=self.workdir))

    def tearDown(self):
        shutil.rmtree(self.dest, ignore_errors=True)

    def http(self, localhost):
        # Server c (127.0.0.1) and server b (localhost) are both declared download hosts;
        # the resolver decides what localhost resolves to.
        self.resolver = CountingResolver({"localhost": [[localhost]]})
        target = Target(
            name="files",
            base_url=self.origin("a") + "/api",
            credential=Credential(env="A_TOKEN", scheme="bearer"),
            download_hosts=(f"127.0.0.1:{self.fleet['c'].port}", f"localhost:{self.fleet['b'].port}"),
            download_folder_env="DL_FOLDER",
        )
        return SafeHttpClient(
            [target],
            user_agent="hop-tests/1",
            environ={**SECRETS, "DL_FOLDER": str(self.dest)},
            verify=self.fleet.ca.client_context(),
            network=NetworkPolicy(allow_loopback=True, resolver=self.resolver),
        )

    def start(self, location):
        query = urllib.parse.urlencode({"__redirect_to": location, "__redirect_code": "302"})
        return f"{self.origin('c')}/start.csv?{query}"

    def test_a_hop_to_another_declared_host_that_passes_is_followed(self):
        saved = self.http("127.0.0.1").download("files", self.start(f"{self.origin('b')}/x.csv?__bytes=10"))
        self.assertEqual(saved["bytes"], 10)
        self.assertEqual([r.server for r in self.sent()], ["c", "b"])
        self.assertEqual(self.resolver.calls, [("localhost", self.fleet["b"].port)])

    def test_every_check_refuses_the_first_request_and_the_hop_alike(self):
        c_port = self.fleet["c"].port
        cases = {
            "plain http to a declared host": ("127.0.0.1", f"http://127.0.0.1:{c_port}/x.csv?__bytes=10"),
            "a user name and password": ("127.0.0.1", f"https://u:p@127.0.0.1:{c_port}/x.csv?__bytes=10"),
            "a host that is not declared": ("127.0.0.1", f"https://localhost:{self.fleet['a'].port}/x.csv?__bytes=10"),
            "a backslash": ("127.0.0.1", f"{self.origin('c')}/a\\b.csv?__bytes=10"),
            "a declared host whose address is not public": ("10.0.0.7", f"{self.origin('b')}/x.csv?__bytes=10"),
            "a declared host that is cloud metadata": ("169.254.169.254", f"{self.origin('b')}/x.csv?__bytes=10"),
        }
        for what, (localhost, location) in cases.items():
            with self.subTest(what):
                http = self.http(localhost)
                self.assertRefused(http.download, "files", location)
                self.fleet.log.clear()
                with self.assertRaises(RequestRefused):
                    http.download("files", self.start(location))
                self.assertEqual([r.server for r in self.sent()], ["c"])
                self.assertEqual(list(self.dest.iterdir()), [])


if __name__ == "__main__":
    unittest.main()
