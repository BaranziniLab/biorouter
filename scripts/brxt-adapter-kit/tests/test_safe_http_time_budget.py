"""Kit 1.2.1 (PD3): one time limit covers the whole call.

A target's ``timeout_s``, or the shorter limit a caller passes, is the budget
for the whole request: every redirect hop, a Retry-After wait and the retry
after it, and the reading of the body, for a read and a download alike.
httpx's own timeout bounds each single wait on the socket, so in kit 1.2.0 a
chain of hops that each answered inside the limit, or a body that arrived a
little at a time, ran well past it.

The servers below answer in steps that each fit inside the limit and together
do not. A call must fail within the limit plus ``SLACK_S`` (the handshakes and
the machine's own delays), and a download must leave no file.
"""

import shutil
import tempfile
import time
import unittest
import urllib.parse
from pathlib import Path

from support import SECRETS, EchoTestCase
from brxt_kit.safe_http import Credential, Target, UpstreamError

SLACK_S = 0.5
TIME_LIMIT_ERROR = r"within \d+ seconds|time limit"


class TimedCalls(EchoTestCase):
    def assertFailsWithin(self, limit, call, *args, **kwargs):
        started = time.monotonic()
        with self.assertRaises(UpstreamError) as caught:
            call(*args, **kwargs)
        elapsed = time.monotonic() - started
        self.assertRegex(str(caught.exception), TIME_LIMIT_ERROR)
        self.assertLess(elapsed, limit + SLACK_S, f"the call took {elapsed:.2f} s against a limit of {limit:g} s")
        return caught.exception


class ReadBudget(TimedCalls):
    def http(self, timeout_s):
        target = Target(
            name="t",
            base_url=self.origin("a") + "/api",
            credential=Credential(env="A_TOKEN", scheme="bearer"),
            timeout_s=timeout_s,
        )
        return self.client([target])

    def test_redirect_hops_share_one_time_limit(self):
        # Three answers of 0.7 s each: every one inside the 1 s limit, together past it.
        end = f"{self.origin('a')}/api/end?__sleep=0.7"
        middle = f"{self.origin('a')}/api/middle?" + urllib.parse.urlencode(
            {"__sleep": "0.7", "__redirect_to": end, "__redirect_code": "302"}
        )
        http = self.http(1.0)
        self.assertFailsWithin(1.0, http.read, "t", "/start", query={"__sleep": "0.7", "__redirect_to": middle, "__redirect_code": "302"})

    def test_a_caller_limit_holds_the_whole_chain_too(self):
        # The target allows 30 s; the caller asks for 2 s, and two answers of 1.5 s pass it.
        end = f"{self.origin('a')}/api/end?__sleep=1.5"
        http = self.http(30.0)
        self.assertFailsWithin(
            2.0, http.read, "t", "/start", query={"__sleep": "1.5", "__redirect_to": end, "__redirect_code": "302"}, timeout_s=2.0
        )

    def test_a_retry_after_and_its_retry_share_the_time_limit(self):
        # 1.5 s to a 503 asking for an immediate retry, then 1.5 s more for the 200, against 2 s.
        key = f"once-{time.monotonic_ns()}"
        http = self.http(2.0)
        self.assertFailsWithin(
            2.0, http.read, "t", "/x", query={"__sleep": "1.5", "__status": "503", "__retry_after": "0", "__once": key}
        )

    def test_a_body_that_arrives_slowly_is_cut_at_the_time_limit(self):
        # Three bytes 1.5 s apart: each wait fits inside the 2 s limit, the body does not.
        http = self.http(2.0)
        self.assertFailsWithin(2.0, http.read, "t", "/slow", query={"__drip": "3", "__drip_gap": "1.5"})

    def test_answers_inside_the_limit_still_arrive(self):
        end = f"{self.origin('a')}/api/end?__drip=3&__drip_gap=0.1"
        http = self.http(2.0)
        result = http.read("t", "/start", query={"__sleep": "0.2", "__redirect_to": end, "__redirect_code": "302"})
        self.assertEqual(result["status_code"], 200, result)
        self.assertEqual(len(result["redirects"]), 1)


class DownloadBudget(TimedCalls):
    def setUp(self):
        super().setUp()
        self.dest = Path(tempfile.mkdtemp(prefix="brxt-budget-dl-", dir=self.workdir))

    def tearDown(self):
        shutil.rmtree(self.dest, ignore_errors=True)

    def http(self, timeout_s):
        target = Target(
            name="files",
            base_url=self.origin("a") + "/api",
            credential=Credential(env="A_TOKEN", scheme="bearer"),
            download_hosts=(f"127.0.0.1:{self.fleet['c'].port}",),
            download_folder_env="DL_FOLDER",
            timeout_s=timeout_s,
        )
        return self.client([target], env={**SECRETS, "DL_FOLDER": str(self.dest)})

    def test_download_hops_share_one_time_limit(self):
        end = f"{self.origin('c')}/end.csv?__sleep=0.7&__bytes=10"
        middle = f"{self.origin('c')}/middle.csv?" + urllib.parse.urlencode(
            {"__sleep": "0.7", "__redirect_to": end, "__redirect_code": "302"}
        )
        start = f"{self.origin('c')}/start.csv?" + urllib.parse.urlencode(
            {"__sleep": "0.7", "__redirect_to": middle, "__redirect_code": "302"}
        )
        self.assertFailsWithin(1.0, self.http(1.0).download, "files", start)
        self.assertEqual(list(self.dest.iterdir()), [])

    def test_a_download_that_arrives_slowly_is_cut_and_leaves_no_file(self):
        url = f"{self.origin('c')}/slow.csv?__drip=3&__drip_gap=1.5"
        self.assertFailsWithin(2.0, self.http(2.0).download, "files", url)
        self.assertEqual(list(self.dest.iterdir()), [])

    def test_a_download_inside_the_limit_is_saved(self):
        url = f"{self.origin('c')}/quick.csv?__drip=3&__drip_gap=0.1"
        saved = self.http(2.0).download("files", url)
        self.assertEqual(saved["bytes"], 3)


if __name__ == "__main__":
    unittest.main()
