#!/usr/bin/env python3
"""Offline ACP v1 acceptance tests. Usage: python3 scripts/check-acp-compat.py /path/to/biorouter"""

import contextlib
import http.server
import json
import os
from pathlib import Path
import queue
import signal
import subprocess
import sys
import tempfile
import threading
import time
import unittest

SCRIPT = str(Path(__file__).resolve())
DEFAULT = "gpt-4.1-mini"
TOOL = "spoke_graph__lookup"
CODE = "code_execution__execute_code"
CLIENT = {"name": "spoke-explorer-test", "version": "1.0", "title": "SPOKE Explorer"}
INIT = {"protocolVersion": 1, "clientCapabilities": {}, "clientInfo": CLIENT}
TOKEN = "local-fixture-authorization-only"


def lock_lifetime(stream):
    """Hold one byte for the MCP process lifetime, including abrupt termination."""
    if os.name == "nt":
        import msvcrt
        msvcrt.locking(stream.fileno(), msvcrt.LK_NBLCK, 1)
    else:
        import fcntl
        fcntl.flock(stream, fcntl.LOCK_EX | fcntl.LOCK_NB)


def mcp(request, source, work):
    if "id" not in request:
        return None
    method = request["method"]
    if method == "initialize":
        (work / f"started-{source}").touch()
        if source == "SLOW":
            deadline = time.monotonic() + 12
            while not (work / "release").exists() and time.monotonic() < deadline:
                time.sleep(0.02)
        result = {"protocolVersion": request["params"]["protocolVersion"], "capabilities": {"tools": {}},
                  "serverInfo": {"name": "fixture", "version": "1.0"},
                  "instructions": f"Use GUIDE_{source}_X for this synthetic data set."}
    elif method == "tools/list":
        result = {"tools": [{"name": "lookup", "description": "Look up a synthetic label",
                            "inputSchema": {"type": "object", "properties": {"label": {"type": "string"}},
                                            "required": ["label"]}}]}
    elif method == "tools/call":
        label = request["params"]["arguments"]["label"]
        (work / f"entered-{label}-{source}").touch()
        if label.startswith("blocked"):
            deadline = time.monotonic() + 20
            while not (work / "release").exists() and time.monotonic() < deadline:
                time.sleep(0.02)
        result = {"content": [{"type": "text", "text": f"reply-{label}-{source}"}]}
    elif method in ("resources/list", "prompts/list", "resources/templates/list"):
        key = "resourceTemplates" if method == "resources/templates/list" else method.split("/")[0]
        result = {key: []}
    elif method == "ping":
        result = {}
    else:
        return {"jsonrpc": "2.0", "id": request["id"], "error": {"code": -32601, "message": "Unknown method"}}
    return {"jsonrpc": "2.0", "id": request["id"], "result": result}


def completion(model, label, tool):
    def delta(content, finish=None):
        chunk = {"id": "chatcmpl-test", "object": "chat.completion.chunk", "created": 1780000000,
                 "model": model, "choices": [{"index": 0, "delta": content, "finish_reason": finish}]}
        return "data: " + json.dumps(chunk) + "\n\n"

    if tool:
        call = {"index": 0, "id": "call_" + label, "type": "function", "function": {"name": tool, "arguments": ""}}
        response = delta({"role": "assistant", "tool_calls": [call]})
        arguments = {"label": label}
        if tool == CODE:
            arguments = {
                "code": f'import {{ lookup }} from "spoke_graph"; record_result(lookup({json.dumps(arguments)}));',
                "tool_graph": [{"tool": "spoke_graph/lookup", "description": "Read label", "depends_on": []}],
            }
        response += delta({"tool_calls": [{"index": 0, "function": {"arguments": json.dumps(arguments)}}]})
        response += delta({}, "tool_calls")
    else:
        response = delta({"role": "assistant", "content": "done"}) + delta({}, "stop")
    return (response + "data: [DONE]\n\n").encode()


class Fixture(http.server.BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def reply(self, code, data=b"", mime="application/json"):
        self.send_response(code)
        self.send_header("Content-Type", mime)
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        # Cancelling a live call can close the HTTP stream before the tool returns.
        with contextlib.suppress(BrokenPipeError, ConnectionResetError):
            self.wfile.write(data)

    def do_GET(self):
        self.reply(405)

    def do_POST(self):
        state = self.server
        body = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        if self.path in ("/A", "/B", "/C", "/SLOW"):
            if self.headers.get("Authorization") != "Bearer " + TOKEN:
                return self.reply(403)
            data = mcp(body, self.path[1:], state.work)
            return self.reply(202) if data is None else self.reply(200, json.dumps(data).encode())
        if self.path != "/v1/chat/completions":
            return self.reply(404)
        if not body.get("stream"):
            return self.reply(200, json.dumps({"id": "chatcmpl-test", "object": "chat.completion",
                "created": 1780000000, "model": body["model"],
                "choices": [{"index": 0, "message": {"role": "assistant", "content": "Synthetic title"},
                             "finish_reason": "stop"}]}).encode())
        user = next(m for m in reversed(body["messages"]) if m["role"] == "user")
        label = next(k for k in state.turns if state.turns[k]["text"] in json.dumps(user))
        turn = state.turns[label]
        tool = turn["tool"] if not turn["requests"] else None
        turn["requests"].append(body)
        turn["original_account"] = self.headers.get("Authorization") == "Bearer offline-fixture"
        self.reply(200, completion(body["model"], label, tool), "text/event-stream")


def fixture_root(test):
    temp = Path(test.enterContext(tempfile.TemporaryDirectory(prefix="acp-check-"))).resolve()
    if os.name != "nt":
        return temp

    # CPython's Windows temp ACL can grant OWNER RIGHTS. Session storage checks
    # the actual account SID, as used by the installed-app smoke profile.
    shell = Path(os.environ["SystemRoot"]) / "System32/WindowsPowerShell/v1.0/powershell.exe"
    subprocess.run([str(shell), "-NoProfile", "-NonInteractive", "-Command", r"""
        $ErrorActionPreference = 'Stop'
        $acl = [Security.AccessControl.DirectorySecurity]::new()
        $acl.SetAccessRuleProtection($true, $false)
        foreach ($sid in @([Security.Principal.WindowsIdentity]::GetCurrent().User,
                [Security.Principal.SecurityIdentifier]::new('S-1-5-18'),
                [Security.Principal.SecurityIdentifier]::new('S-1-5-32-544'))) {
            $acl.AddAccessRule([Security.AccessControl.FileSystemAccessRule]::new(
                $sid, 'FullControl', 'ContainerInherit,ObjectInherit', 'None', 'Allow'))
        }
        $parent = [Environment]::CurrentDirectory
        if ([IO.Directory]::GetFileSystemEntries($parent).Length) {
            throw 'Expected an empty ACP fixture directory'
        }
        $profilePath = [IO.Path]::Combine($parent, 'profile')
        [IO.Directory]::CreateDirectory($profilePath, $acl) | Out-Null
    """], cwd=temp, check=True, timeout=30)
    return temp / "profile"


class Acp(unittest.TestCase):
    def setUp(self):
        self.root = fixture_root(self)
        self.http = self.enterContext(http.server.ThreadingHTTPServer(("127.0.0.1", 0), Fixture))
        self.http.work = self.root
        self.http.turns = {}
        self.url = f"http://127.0.0.1:{self.http.server_port}"
        threading.Thread(target=self.http.serve_forever, args=(0.05,), daemon=True).start()
        self.addCleanup(self.http.shutdown)
        self.env = dict(PATH=os.defpath, HOME=str(self.root), TMPDIR=str(self.root), LANG="en_US.UTF-8",
                        BIOROUTER_PATH_ROOT=str(self.root), BIOROUTER_DISABLE_KEYRING="true",
                        BIOROUTER_PROVIDER="openai", BIOROUTER_MODE="auto", BIOROUTER_MODEL=DEFAULT,
                        OPENAI_HOST=self.url, OPENAI_API_KEY="offline-fixture", OPENAI_TIMEOUT="8",
                        NO_PROXY="localhost,127.0.0.1", HTTP_PROXY="http://127.0.0.1:1",
                        HTTPS_PROXY="http://127.0.0.1:1")
        if os.name == "nt":
            self.env.update(SystemRoot=os.environ["SystemRoot"], TEMP=str(self.root), TMP=str(self.root),
                            USERPROFILE=str(self.root), APPDATA=str(self.root), LOCALAPPDATA=str(self.root))
        (self.root / "config").mkdir()
        self.profile()

    def profile(self, name=None, code=False):
        builtins = ("developer", "computercontroller", "webdocuments", "a2ui",
                    "memory", "knowledge", "agent_drafter")
        extensions = {key: {"type": "builtin", "name": key, "description": "", "enabled": False}
                      for key in builtins}
        extensions["code_execution"] = {"name": "code_execution", "type": "platform",
                                        "description": "", "enabled": code}
        if name:
            extensions[name] = {"name": name, "enabled": True, "type": "stdio", "cmd": sys.executable,
                                "args": [SCRIPT, "--mcp", str(self.root), "PROFILE"]}
        (self.root / "config/config.yaml").write_text(json.dumps({"extensions": extensions}))

    def graph(self, source):
        return {"type": "http", "name": "spoke_graph", "url": self.url + "/" + source,
                "headers": [{"name": "Authorization", "value": "Bearer " + TOKEN}]}

    def stdio(self, source):
        return {"name": "spoke_graph", "command": sys.executable,
                "args": [SCRIPT, "--mcp", str(self.root), source],
                "env": [{"name": "FIXTURE_TOKEN", "value": TOKEN}]}

    @contextlib.contextmanager
    def launch(self, *args, init=INIT):
        self.messages = queue.Queue()
        self.updates = []
        self.responses = {}
        self.seq = 0
        self.process = subprocess.Popen([EXE, "acp", *args], env=self.env, cwd=self.root,
                                        stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                                        encoding="utf-8", start_new_session=os.name == "posix")

        def read(stdout, messages):
            for line in stdout:
                messages.put(line)
            messages.put(None)

        reader = threading.Thread(target=read, args=(self.process.stdout, self.messages), daemon=True)
        reader.start()
        forced = False
        try:
            info = self.rpc("initialize", init) if init else None
            yield info
        finally:
            (self.root / "release").touch()
            with contextlib.suppress(BrokenPipeError):
                self.process.stdin.close()
            try:
                self.process.wait(timeout=6)
            except subprocess.TimeoutExpired:
                forced = True
                if os.name == "posix":
                    os.killpg(self.process.pid, signal.SIGKILL)
                else:
                    self.process.kill()
                self.process.wait(timeout=3)
            reader.join(timeout=2)
            self.process.stdout.close()
        self.assertFalse(forced, "ACP failed to exit after stdin EOF")
        self.assertEqual(self.process.returncode, 0)
        self.assert_disconnected()

    def assert_disconnected(self):
        deadline = time.monotonic() + 4
        for path in self.root.glob("lifetime-*"):
            while True:
                try:
                    with path.open("r+b") as stream:
                        lock_lifetime(stream)
                    break
                except OSError:
                    if time.monotonic() >= deadline:
                        self.fail(f"stdio MCP process still running: {path.name}")
                    time.sleep(0.05)

    def send(self, **message):
        self.process.stdin.write(json.dumps({"jsonrpc": "2.0", **message}) + "\n")
        self.process.stdin.flush()

    def start(self, method, params):
        self.seq += 1
        self.send(id=self.seq, method=method, params=params)
        return self.seq

    def wait(self, condition, timeout=15):
        deadline = time.monotonic() + timeout
        while not condition():
            try:
                line = self.messages.get(timeout=max(0, deadline - time.monotonic()))
            except queue.Empty:
                self.fail(f"ACP timeout, last updates {self.updates[-3:]}")
            self.assertIsNotNone(line, "unexpected EOF from ACP")
            msg = json.loads(line)
            if msg.get("method") == "session/update":
                params = msg["params"]
                self.updates.append((params["sessionId"], params["update"]))
            elif msg.get("method") == "session/request_permission":
                params = msg["params"]
                call = params["toolCall"]
                turn = self.http.turns[call["toolCallId"].removeprefix("call_")]
                self.assertEqual(params["sessionId"], turn["sid"])
                self.assertEqual(call["rawInput"], {"label": turn["label"]})
                self.assertNotIn("in_progress", self.statuses(turn["label"]))
                choice = next(x["optionId"] for x in params["options"] if x["kind"] == turn["permission"])
                turn["asked"] = True
                self.send(id=msg["id"], result={"outcome": {"outcome": "selected", "optionId": choice}})
            else:
                self.assertNotIn("method", msg)
                self.responses[msg["id"]] = msg

    def finish(self, request, error=False, timeout=15):
        self.wait(lambda: request in self.responses, timeout)
        response = self.responses.pop(request)
        field = "error" if error else "result"
        self.assertIn(field, response)
        return response[field]

    def rpc(self, method, params, **kwargs):
        return self.finish(self.start(method, params), **kwargs)

    def session(self, *servers, sid=None, error=False, meta=None):
        params = {"cwd": str(self.root), "mcpServers": servers}
        if meta:
            params["_meta"] = meta
        if sid:
            params["sessionId"] = sid
        return self.rpc("session/load" if sid else "session/new", params, error=error)

    def prompt(self, sid, label, tool=TOOL, permission=None, topic=None, text=None):
        text = text or f"Read label {label}."
        self.http.turns[label] = dict(sid=sid, label=label, text=text, requests=[], tool=tool, permission=permission)
        params = {"sessionId": sid, "prompt": [{"type": "text", "text": text}]}
        if topic:
            params["_meta"] = {"org.biorouter/topic": topic}
        return self.start("session/prompt", params)

    def statuses(self, label):
        sid = self.http.turns[label]["sid"]
        # Only the first message of a call may leave the status out.
        return [update.get("status", "pending" if update["sessionUpdate"] == "tool_call" else None)
                for session, update in self.updates
                if session == sid and update.get("toolCallId") == "call_" + label]

    def check_turn(self, request, label, source, model=DEFAULT, client_only=False):
        self.assertEqual(self.finish(request)["stopReason"], "end_turn")
        turn = self.http.turns[label]
        first = turn["requests"][0]
        self.assertEqual({r["model"] for r in turn["requests"]}, {model})
        system = json.dumps([m for m in first["messages"] if m["role"] in ("developer", "system")])
        guides = {key for key in ("PROFILE", "A", "B", "C") if f"GUIDE_{key}_X" in system}
        self.assertEqual(guides, {source} if source else set())
        tools = {t["function"]["name"] for t in first.get("tools", []) if t["type"] == "function"}
        if client_only:
            self.assertEqual(tools, {TOOL} if source else set())
        if turn["tool"]:
            self.assertIn(turn["tool"], tools)
            self.assertIn(f"reply-{label}-{source}", json.dumps(turn["requests"][-1]["messages"]))
        else:
            self.assertNotIn(TOOL, tools)

    def test_recover_invalid_initialize(self):
        with self.launch(init=None):
            error = self.rpc("initialize", {**INIT, "clientInfo": {"name": TOKEN}}, error=True, timeout=5)
            self.assertEqual(error["code"], -32602)
            self.assertEqual(error["data"]["field"], "clientInfo.version")
            self.assertNotIn(TOKEN, json.dumps(error))
            self.assertEqual(self.rpc("initialize", INIT)["protocolVersion"], 1)

    def test_concurrent_graphs_and_empty_session(self):
        with self.launch():
            a, b, empty = [self.session(*servers)["sessionId"] for servers in
                           ([self.graph("A")], [self.graph("B")], [])]
            first = self.prompt(a, "blocked-a")
            second = self.prompt(b, "blocked-b")
            try:
                deadline = time.monotonic() + 10
                while len(list(self.root.glob("entered-*"))) < 2 and time.monotonic() < deadline:
                    time.sleep(0.02)
                self.assertEqual(sorted(p.name for p in self.root.glob("entered-*")),
                                 ["entered-blocked-a-A", "entered-blocked-b-B"])
                self.wait(lambda: all("in_progress" in self.statuses(k) for k in ("blocked-a", "blocked-b")),
                          timeout=5)
            finally:
                (self.root / "release").touch()
            self.check_turn(first, "blocked-a", "A")
            self.check_turn(second, "blocked-b", "B")
            self.check_turn(self.prompt(empty, "empty", None), "empty", None)

    def test_code_execution(self):
        self.profile(code=True)
        with self.launch():
            for source in ("B", "A"):
                sid = self.session(self.graph(source))["sessionId"]
                label = "code-" + source
                self.check_turn(self.prompt(sid, label, CODE), label, source)
                nested = [u.get("title", "") for s, u in self.updates if s == sid
                          and u.get("toolCallId") == "call_" + label and u.get("status") == "in_progress"]
                self.assertTrue(any("Spoke Graph: Lookup" in title for title in nested), nested)

    def test_cancel(self):
        with self.launch():
            sid = self.session(self.graph("A"))["sessionId"]
            request = self.prompt(sid, "blocked-cancel")
            self.wait(lambda: "in_progress" in self.statuses("blocked-cancel"))
            self.send(method="session/cancel", params={"sessionId": sid})
            self.assertEqual(self.finish(request)["stopReason"], "cancelled")
            self.assertEqual(self.statuses("blocked-cancel")[-1], "failed")
            (self.root / "release").touch()
            other = self.session(self.graph("B"))["sessionId"]
            self.check_turn(self.prompt(other, "fresh"), "fresh", "B")

    def test_cancel_during_other_session_handshake(self):
        with self.launch():
            sid = self.session(self.graph("A"))["sessionId"]
            pending = self.prompt(sid, "blocked-while-opening")
            self.wait(lambda: "in_progress" in self.statuses("blocked-while-opening"))
            self.session(self.graph("B"), sid=sid, error=True)
            opening = self.start("session/new", {"cwd": str(self.root), "mcpServers": [self.graph("SLOW")]})
            try:
                deadline = time.monotonic() + 5
                while not (self.root / "started-SLOW").exists() and time.monotonic() < deadline:
                    time.sleep(0.02)
                self.assertTrue((self.root / "started-SLOW").exists())
                self.send(method="session/cancel", params={"sessionId": sid})
                self.assertEqual(self.finish(pending, timeout=5)["stopReason"], "cancelled")
            finally:
                (self.root / "release").touch()
            self.assertIn("sessionId", self.finish(opening))

    def test_reload_in_process_releases_previous_server(self):
        with self.launch():
            sid = self.session(self.stdio("A"))["sessionId"]
            self.check_turn(self.prompt(sid, "initial"), "initial", "A")
            self.session(self.graph("B"), sid=sid)
            self.assert_disconnected()
            self.check_turn(self.prompt(sid, "reopened"), "reopened", "B")
            self.session(sid=sid)
            self.check_turn(self.prompt(sid, "detached", None), "detached", None)

    def test_reload(self):
        with self.launch():
            sid = self.session(self.graph("A"))["sessionId"]
            self.check_turn(self.prompt(sid, "before"), "before", "A")
        with self.launch():
            self.session(self.stdio("C"), sid=sid)
            self.assertIn("completed", self.statuses("before"))
            self.assertNotIn("in_progress", self.statuses("before"))
            self.check_turn(self.prompt(sid, "after"), "after", "C")
        files = list(self.root.rglob("sessions.db*"))
        self.assertTrue(files)
        for path in files:
            self.assertFalse(TOKEN.encode() in path.read_bytes(), f"connection credential stored in {path.name}")

    def test_duplicate(self):
        with self.launch():
            self.session(self.graph("A"), self.graph("B"), error=True)
            self.assertFalse((self.root / "started-A").exists())
            broken = {**self.graph("A"), "name": "broken", "headers": []}
            self.session(self.stdio("C"), broken, error=True)
            self.assert_disconnected()
            self.check_turn(self.prompt(self.session()["sessionId"], "clean", None), "clean", None)

    def test_client_only(self):
        self.profile("spoke_graph", code=True)
        with self.launch("--extensions", "client-only"):
            sid = self.session(self.graph("B"))["sessionId"]
            self.check_turn(self.prompt(sid, "client"), "client", "B", client_only=True)
            empty = self.session()["sessionId"]
            self.check_turn(self.prompt(empty, "empty", None), "empty", None, client_only=True)
            self.assertFalse((self.root / "started-PROFILE").exists())

    def test_jupyter_profile_default(self):
        self.profile("spoke_graph")
        self.env["BIOROUTER_ACP_CLIENT"] = "jupyter-ai"
        with self.launch(init={"protocolVersion": 1, "clientCapabilities": {}}):
            sid = self.session()["sessionId"]
            self.check_turn(self.prompt(sid, "profile"), "profile", "PROFILE")
            commands = [command["name"] for _, update in self.updates
                        for command in update.get("availableCommands", [])]
            self.assertNotIn("dictate", commands)
            tools = self.http.turns["profile"]["requests"][0].get("tools", [])
            self.assertFalse(any(t.get("function", {}).get("name") == "dictate" for t in tools))
            self.session(self.graph("A"), error=True)

    def test_permission(self):
        self.env["BIOROUTER_MODE"] = "approve"
        with self.launch():
            sid = self.session(self.graph("B"))["sessionId"]
            self.check_turn(self.prompt(sid, "approved", permission="allow_once"), "approved", "B")
            self.assertTrue(self.http.turns["approved"]["asked"])
            initial = next(u for session, u in self.updates if session == sid and
                           u.get("sessionUpdate") == "tool_call" and u["toolCallId"] == "call_approved")
            self.assertEqual(initial["rawInput"]["label"], "approved")
            # Pending when announced, when the card shows the whole input and once it is answered.
            self.assertEqual(self.statuses("approved"),
                             ["pending", "pending", "pending", "in_progress", "completed"])
            titles = [u.get("title") for session, u in self.updates if session == sid and
                      u.get("toolCallId") == "call_approved"]
            self.assertTrue(titles[1].startswith("Needs approval: "), titles)
            self.assertEqual({titles[0]}, {titles[2], titles[3], titles[4]})
            denied = self.prompt(sid, "denied", permission="reject_once")
            self.assertEqual(self.finish(denied)["stopReason"], "end_turn")
            self.assertTrue(self.http.turns["denied"]["asked"])
            self.assertEqual(self.statuses("denied"), ["pending", "pending", "pending", "failed"])
            self.assertFalse((self.root / "entered-denied-B").exists())

    def test_title(self):
        with self.launch(init={**INIT, "_meta": {"org.biorouter/session-info-update": True}}) as info:
            self.assertIn("title", info["agentCapabilities"]["sessionCapabilities"])
            project = {"id": "demo-1", "name": "Demo graph"}
            sid = self.session(meta={"org.biorouter/project": project})["sessionId"]
            self.session()
            question = "Which records link to the selected node?"
            other = self.session()["sessionId"]
            self.check_turn(self.prompt(other, "question", None, text=question), "question", None)
            setup = self.session()["sessionId"]
            self.check_turn(self.prompt(setup, "setup", None, text="System instructions: test only. Which records link?"),
                            "setup", None)
            topic = "Graph connections"
            self.check_turn(self.prompt(sid, "topic", None, topic=topic), "topic", None)
            self.wait(lambda: any(s == sid and u["sessionUpdate"] == "session_info_update"
                                  and u.get("title") == topic for s, u in self.updates))
            self.rpc("session/set_title", {"sessionId": sid, "title": "  "}, error=True)
            title = "Manual title"
            stored = self.rpc("session/set_title", {"sessionId": sid, "title": title})
            self.assertEqual(stored["title"], title)
            self.wait(lambda: any(s == sid and u["sessionUpdate"] == "session_info_update"
                                  and u.get("title") == title for s, u in self.updates))
            self.check_turn(self.prompt(sid, "titled", None, topic="Replacement"), "titled", None)
        rows = json.loads(subprocess.check_output([EXE, "session", "list", "--format", "json"],
                                                  cwd=self.root, env=self.env, timeout=10))
        by_id = {row["id"]: row for row in rows}
        self.assertEqual(set(by_id), {sid, other, setup})
        self.assertEqual(by_id[other]["name"], question)
        self.assertRegex(by_id[setup]["name"], r"^SPOKE Explorer · .+ UTC · [0-9]+$")
        self.assertEqual(by_id[sid]["name"], title)
        self.assertEqual(by_id[sid]["acp"], {"client": CLIENT["title"], "project_id": project["id"],
                                           "project_name": project["name"]})

    def test_model_account_change(self):
        self.env.pop("OPENAI_API_KEY")
        secrets = self.root / "config/secrets.yaml"
        secrets.write_text("OPENAI_API_KEY: offline-fixture\n")
        with self.launch():
            sid = self.session()["sessionId"]
            secrets.write_text("OPENAI_API_KEY: second-fixture\n")
            error = self.rpc("session/set_config_option",
                             {"sessionId": sid, "configId": "model", "value": "gpt-4.1"}, error=True)
            self.assertEqual(error["code"], -32602)
            self.assertNotIn("fixture", json.dumps(error))
            self.check_turn(self.prompt(sid, "unchanged", None), "unchanged", None)
            self.assertTrue(self.http.turns["unchanged"]["original_account"])

    def test_model(self):
        def model(result):
            return next(c for c in result["configOptions"] if c["category"] == "model")["currentValue"]

        with self.launch():
            a = self.session(self.graph("A"))
            b = self.session()
            self.assertEqual(model(a), DEFAULT)
            sid = a["sessionId"]
            params = {"sessionId": sid, "configId": "model", "value": "gpt-4.1"}
            active = self.prompt(sid, "blocked-switch")
            self.wait(lambda: "in_progress" in self.statuses("blocked-switch"))
            switch = self.start("session/set_config_option", params)
            (self.root / "release").touch()
            self.check_turn(active, "blocked-switch", "A")
            self.assertEqual(model(self.finish(switch)), "gpt-4.1")
            self.rpc("session/set_config_option", {**params, "value": "invalid-fixture"}, error=True)
            self.check_turn(self.prompt(sid, "selected"), "selected", "A", "gpt-4.1")
            self.check_turn(self.prompt(b["sessionId"], "other", None), "other", None)
            self.assertEqual(model(self.session()), DEFAULT)
        with self.launch():
            self.assertEqual(model(self.session(sid=sid)), "gpt-4.1")
            self.check_turn(self.prompt(sid, "restored", None), "restored", None, "gpt-4.1")


if __name__ == "__main__":
    if sys.argv[1:2] == ["--mcp"]:
        work, source = Path(sys.argv[2]), sys.argv[3]
        with (work / f"lifetime-{source}").open("w+b") as lifetime:
            lock_lifetime(lifetime)
            for line in sys.stdin:
                reply = mcp(json.loads(line), source, work)
                if reply is not None:
                    print(json.dumps(reply), flush=True)
    else:
        EXE = str(Path(sys.argv.pop(1)).resolve(strict=True))
        unittest.main(verbosity=2)
