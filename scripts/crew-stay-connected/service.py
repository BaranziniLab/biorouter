"""One Biorouter service on a throwaway profile, and the calls the runs make to it.

The service is started the way a person's terminal starts it (`biorouter crew daemon start`), so
the start order, the approval key and the profile lock are the real ones. Nothing here reads or
prints a key: the two it needs are read from the profile at each call.
"""

import hashlib
import http.client
import json
import os
import secrets
import shutil
import signal
import socket
import struct
import subprocess
import sys
import threading
import time
from pathlib import Path

HERE = Path(__file__).resolve().parent
APP_BIN = Path("/Applications/Biorouter.app/Contents/Resources/bin")


def programs(bin_dir, broker_dir=None):
    """The SHA-256 of each program a run uses, for its record: a folder's name does not say which
    build was in it."""
    bin_dir = Path(bin_dir)
    broker_dir = Path(broker_dir) if broker_dir else bin_dir / "crew-broker/linux-x86_64"
    files = [bin_dir / "biorouter", bin_dir / "biorouterd", broker_dir / "biorouter-crew"]
    return {file.name: hashlib.sha256(file.read_bytes()).hexdigest() if file.is_file() else None for file in files}


class ApiError(RuntimeError):
    def __init__(self, status, body):
        self.status = status
        self.code = body.get("code") if isinstance(body, dict) else None
        super().__init__(f"HTTP {status} {self.code or ''}".strip())


class _UnixConnection(http.client.HTTPConnection):
    def __init__(self, path, timeout):
        super().__init__("localhost", timeout=timeout)
        self._path = path

    def connect(self):
        self.sock = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
        self.sock.settimeout(self.timeout)
        self.sock.connect(self._path)


class Service:
    """A profile folder and the service running on it."""

    def __init__(self, root, bin_dir=APP_BIN, broker_dir=None, extra_env=None):
        self.root = Path(root)
        self.bin = Path(bin_dir)
        self.broker_dir = broker_dir
        self.extra_env = dict(extra_env or {})
        self.dial_log = self.root / "dials.log"
        self.pid = None
        self.holder = None

    # ---- the profile -------------------------------------------------------------------------

    @property
    def ssh_dir(self):
        return self.root / "home/.ssh"

    def create(self):
        for folder in (self.root, self.root / "home", self.ssh_dir):
            folder.mkdir(mode=0o700, parents=True, exist_ok=True)
        self.dial_log.touch()
        return self

    def env(self):
        env = {
            "PATH": f"{HERE / 'bin'}:/usr/bin:/bin:/usr/sbin:/sbin",
            # A throwaway home too: nothing of the person's own (skills, agents, shell files) is read.
            "HOME": str(self.root / "home"),
            "TMPDIR": os.environ.get("TMPDIR", "/tmp"),
            "LANG": "en_US.UTF-8",
            "USER": os.environ.get("USER", "tester"),
            "BIOROUTER_PATH_ROOT": str(self.root),
            "BIOROUTER_DEV_PROFILE_ROOT": str(self.root),
            "BIOROUTER_DISABLE_KEYRING": "true",
            "CREW_SC_DIAL_LOG": str(self.dial_log),
        }
        if self.broker_dir:
            env["BIOROUTER_CREW_BROKER_DIR"] = str(self.broker_dir)
        env.update(self.extra_env)
        return env

    def forget(self):
        """Remove the folder in /tmp that this profile's ssh control sockets live in. Its name is a hash
        of the user and the profile's own path (`control_path` in crew/mod.rs), so it is nobody else's."""
        named = hashlib.sha256(struct.pack(">I", os.geteuid()) + b"\0" + str(self.root / "config/crew").encode())
        shutil.rmtree(f"/tmp/brc-{named.hexdigest()[:32]}", ignore_errors=True)

    # ---- the terminal ------------------------------------------------------------------------

    def crew(self, *args, connection=None, timeout=240, check=True, stdin=None):
        """`biorouter crew ...` with JSON output. Returns the parsed value (or None)."""
        command = [str(self.bin / "biorouter"), "crew", "--output-format", "json"]
        if connection:
            command += ["--connection", connection]
        done = subprocess.run(
            command + list(args), env=self.env(), cwd=self.root, timeout=timeout,
            input=stdin, stdin=None if stdin is not None else subprocess.DEVNULL,
            capture_output=True, text=True)
        try:
            value = json.loads(done.stdout) if done.stdout.strip() else None
        except ValueError:
            value = {"text": done.stdout[-2000:]}
        if check and done.returncode:
            raise RuntimeError(f"crew {args[0]} {args[1] if len(args) > 1 else ''} failed: "
                               f"{(done.stdout + done.stderr)[-1200:]}")
        return value

    # ---- start and stop ----------------------------------------------------------------------

    def start(self):
        """Start the shared service in a terminal of its own, so that a question asked by background
        work is seen (terminal.py). It is ready when the command that starts it has returned."""
        code = self.root / "start"
        code.unlink(missing_ok=True)
        self.holder = subprocess.Popen(
            [sys.executable, str(HERE / "terminal.py"), "hold", str(self.root / "terminal.txt"), str(code),
             str(self.bin / "biorouter"), "crew", "--output-format", "json", "daemon", "start"],
            env=self.env(), cwd=self.root, stdin=subprocess.DEVNULL)
        end = time.time() + 90
        while not code.exists():
            if time.time() > end or self.holder.poll() is not None:
                raise RuntimeError("the service did not start within 90 s")
            time.sleep(0.02)
        if code.read_text().strip() != "0":
            raise RuntimeError("the service did not start: " + Path(f"{code}.err").read_text()[-800:])
        self.pid = self._descriptor()["pid"]
        return self

    def start_second(self):
        """A second service on the same profile, as another program could start one: not shared, with
        its own key. It is returned as a process, and it ends with `stop_second`."""
        env = self.env() | {"BIOROUTER_HOST": "127.0.0.1", "BIOROUTER_PORT": "0",
                            "BIOROUTER_USER_ACTION_EXPECTED": "1",
                            "BIOROUTER_SERVER__SECRET_KEY": secrets.token_hex(16)}
        process = subprocess.Popen([str(self.bin / "biorouterd"), "agent"], env=env, cwd=self.root,
                                   stdin=subprocess.PIPE, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        process.stdin.write((hashlib.sha256(secrets.token_bytes(32)).hexdigest() + "\n").encode())
        process.stdin.close()
        return process

    def asked(self):
        """What background work wrote to the terminal. Anything here is a question nobody may see."""
        path = self.root / "terminal.txt"
        return path.read_text(errors="replace").strip() if path.exists() else ""

    def _descriptor(self):
        return json.loads((self.root / "state/daemon/runtime.json").read_text())

    def attach(self):
        self.pid = self._descriptor()["pid"]
        return self

    def alive(self):
        return self.pid is not None and _alive(self.pid)

    def stop(self, sig=signal.SIGTERM, wait=20):
        """Stop only the service this object started, by its process id."""
        holder, self.holder = self.holder, None
        if holder:
            holder.terminate()
            holder.wait(timeout=10)
        pid, self.pid = self.pid, None
        if pid is None or not _is_biorouterd(pid):
            return
        os.kill(pid, sig)
        end = time.time() + wait
        while _alive(pid) and time.time() < end:
            time.sleep(0.05)
        if _alive(pid):
            os.kill(pid, signal.SIGKILL)
            while _alive(pid):
                time.sleep(0.05)

    def children(self):
        return children_of(self.pid) if self.pid else []

    def freeze(self):
        """The nearest thing to sleep: the service and its ssh stop, the clock goes on."""
        for pid in [self.pid, *(pid for pid, _ in self.children())]:
            _signal(pid, signal.SIGSTOP)

    def thaw(self):
        for pid in [*(pid for pid, _ in self.children()), self.pid]:
            _signal(pid, signal.SIGCONT)

    # ---- requests ----------------------------------------------------------------------------

    def client(self, timeout=60):
        return Client(self, timeout)

    def api(self, method, path, body=None, proof=False, timeout=60):
        client = self.client(timeout)
        try:
            return client.call(method, path, body, proof)
        finally:
            client.close()

    def connections(self, timeout=60):
        return self.api("GET", "/crew/connections", proof=True, timeout=timeout)["connections"]

    def connect(self, connection_id, timeout=120):
        """What the Connect button sends. True when the workspace answered."""
        try:
            self.api("POST", f"/crew/connections/{connection_id}/connect", proof=True, timeout=timeout)
            return True
        except ApiError:
            return False

    def disconnect(self, connection_id):
        return self.api("POST", f"/crew/connections/{connection_id}/disconnect", proof=True)

    def try_now(self, why):
        """The desktop's "something changed" signal. False when this version has no such route."""
        try:
            self.api("POST", "/crew/try-now", {"why": why}, proof=True, timeout=5)
            return True
        except ApiError as error:
            if error.status == 404:
                return False
            raise

    def signed_read(self, connection_id, timeout=90):
        """A read signed by this computer's key and answered by the workspace: the proof that a
        connection works. It is only asked at the end of a run, because it can wake a dial."""
        return self.api("POST", f"/crew/connections/{connection_id}/request",
                        {"method": "workspace.snapshot", "params": {}}, proof=True, timeout=timeout)

    def dials(self):
        """Every dial so far: (time, pid, kind, workspace id or None)."""
        found = []
        for line in self.dial_log.read_text().splitlines():
            when, pid, kind, workspace = line.split()
            found.append((float(when), int(pid), kind, None if workspace == "-" else workspace))
        return found


class Client:
    """One kept-open connection to the service, so that a timing holds the request alone."""

    def __init__(self, service, timeout=60):
        record = service._descriptor()
        self.base = {"X-Secret-Key": record["api_secret"], "X-Daemon-Instance": record["instance_id"],
                     "Host": "localhost"}
        key = service.root / "state/daemon/user-action-key.json"
        self.proof = json.loads(key.read_text())["key"] if key.exists() else None
        self.http = _UnixConnection(record["endpoint"]["path"], timeout)

    def call(self, method, path, body=None, proof=False):
        headers = dict(self.base)
        if proof and self.proof:
            headers["X-User-Action"] = self.proof
        data = None
        if body is not None:
            headers["Content-Type"] = "application/json"
            data = json.dumps(body)
        self.http.request(method, path, body=data, headers=headers)
        answer = self.http.getresponse()
        raw = answer.read()
        try:
            value = json.loads(raw) if raw else {}
        except ValueError:
            value = {"text": raw[:300].decode(errors="replace")}
        if answer.status >= 400:
            raise ApiError(answer.status, value)
        return value

    def events(self, path, body):
        """Post, and yield each event of the answer as it arrives (server-sent events)."""
        self.http.request("POST", path, body=json.dumps(body), headers=self.base | {
            "Content-Type": "application/json", "X-User-Action": self.proof or "", "Accept": "text/event-stream"})
        answer = self.http.getresponse()
        if answer.status >= 400:
            raise ApiError(answer.status, {"code": answer.read()[:300].decode(errors="replace")})
        for line in answer:
            if line.startswith(b"data:"):
                yield json.loads(line[5:])

    def timed(self, method, path, proof=False):
        """Milliseconds for one GET, or None when it failed."""
        started = time.perf_counter()
        try:
            self.call(method, path, proof=proof)
        except (OSError, http.client.HTTPException, ApiError):
            self.http.close()
            return None
        return (time.perf_counter() - started) * 1000

    def close(self):
        self.http.close()


# ---- processes -------------------------------------------------------------------------------


def _alive(pid):
    try:
        os.kill(pid, 0)
    except ProcessLookupError:
        return False
    except PermissionError:
        return True
    state = subprocess.run(["ps", "-o", "stat=", "-p", str(pid)], capture_output=True, text=True).stdout
    return bool(state.strip()) and not state.strip().startswith("Z")


def _signal(pid, sig):
    try:
        os.kill(pid, sig)
    except ProcessLookupError:
        pass


def _is_biorouterd(pid):
    name = subprocess.run(["ps", "-o", "comm=", "-p", str(pid)], capture_output=True, text=True).stdout
    return name.strip().endswith("biorouterd")


def children_of(pid):
    """(pid, name) of each direct child. Names only: an argument is never read."""
    listing = subprocess.run(["ps", "-axo", "pid=,ppid=,ucomm="], capture_output=True, text=True).stdout
    found = []
    for line in listing.splitlines():
        parts = line.split(None, 2)
        if len(parts) == 3 and int(parts[1]) == pid:
            found.append((int(parts[0]), parts[2].strip()))
    return found


def cpu_seconds(pid):
    """Processor time a process has used, in seconds."""
    text = subprocess.run(["ps", "-o", "cputime=", "-p", str(pid)], capture_output=True, text=True).stdout.strip()
    if not text:
        return 0.0
    total = 0.0
    for part in text.replace("-", ":").split(":"):
        total = total * 60 + float(part)
    return total


class Watch(threading.Thread):
    """Looks at a service a few times a second for as long as a run lasts, and keeps what it saw:
    each change of each connection's state, how long the list took to answer beside a request that
    does nothing, and how many ssh ran. It only reads the list, which wakes no dial."""

    def __init__(self, service, every=0.5):
        super().__init__(daemon=True)
        self.service, self.every = service, every
        self.states = {}      # connection id -> [[time, state], ...] at each change
        self.list_ms, self.control_ms = [], []
        self.ssh_counts = []  # [time, how many] at each change
        self.missed = 0
        self.looked_at = 0.0  # when it last had an answer
        self._halt = threading.Event()

    def run(self):
        client = None
        while not self._halt.is_set():
            began = time.time()
            try:
                if client is None:
                    client = self.service.client(timeout=10)
                # The request that does nothing goes first: a program that slept a while can be slow
                # to wake on a busy computer, and that must not be put down to the list.
                before = client.timed("GET", "/status")
                started = time.perf_counter()
                listed = client.call("GET", "/crew/connections", proof=True)["connections"]
                self.list_ms.append([round(began, 3), round((time.perf_counter() - started) * 1000, 2)])
                after = client.timed("GET", "/status")
                controls = [took for took in (before, after) if took is not None]
                if controls:
                    self.control_ms.append([round(began, 3), round(max(controls), 2)])
                self.note(listed, began)
            except (OSError, ValueError, KeyError, http.client.HTTPException, ApiError):
                self.missed += 1
                if client:
                    client.close()
                client = None
            if self.service.pid:
                count = sum(1 for _, name in self.service.children() if name == "ssh")
                if not self.ssh_counts or self.ssh_counts[-1][1] != count:
                    self.ssh_counts.append([round(began, 3), count])
            self._halt.wait(max(0.0, self.every - (time.time() - began)))

    def note(self, listed, when):
        for one in listed:
            seen, state = self.states.setdefault(one["id"], []), state_of(one)
            if not seen or seen[-1][1] != state:
                seen.append([round(when, 3), state])
        self.looked_at = when

    def now(self, connection):
        """Its state, or None when nobody has looked for a while: a busy computer can hang the watch."""
        seen = self.states.get(connection)
        return seen[-1][1] if seen and time.time() - self.looked_at < 3 else None

    def stop(self):
        self._halt.set()
        self.join(timeout=15)
        return self


def state_of(view):
    """One word for a connection view: `link.state` where the service has it, else what an older
    service says ("connected", or "disconnected" with its error code)."""
    link = view.get("link")
    if isinstance(link, dict):
        return "/".join(str(link[key]) for key in ("state", "reason") if link.get(key))
    status = view["connection"]["status"] if "connection" in view else view["status"]
    code = view.get("last_error_code")
    return f"{status}/{code}" if code else status
