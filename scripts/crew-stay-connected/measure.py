"""The speed measurements: what staying connected may cost, before and after the change.

Each one gives a record with its numbers and, through judge.py, a pass or fail line. `--against
OLD.json` compares with a record of the older version made on the same computer.
"""

import base64
import http.client
import json
import os
import shutil
import subprocess
import threading
import time
from hashlib import sha256
from pathlib import Path
from secrets import token_bytes, token_hex
from uuid import uuid4

import stub_model
from lab import BRIDGE, HARDENING, Lab, free_port, make_profile
from service import ApiError, children_of, cpu_seconds, programs

#: Addresses that are reserved for examples (RFC 5737): nothing answers there, so each dial hangs.
DEAD = "192.0.2.{}"


#: How many times each thing is measured, where 20 is not enough (see `requests`).
SAMPLES = {"requests": 100}


class Bench:
    def __init__(self, name, folder, options):
        self.folder, self.options = Path(folder), options
        self.runs = options.samples or SAMPLES.get(name, 20)
        self.scale = options.scale
        self.record = {"run": name, "image": options.image, "scale": self.scale, "label": options.label,
                       "started_at": round(time.time(), 3), "broken": None, "error": None, "notes": [],
                       "load": [round(one, 1) for one in os.getloadavg()],
                       "programs": programs(options.bin, options.broker)}
        self.services, self.lab = [], None

    def profile(self, name, env=None):
        service = make_profile(self.folder / name, self.options.bin, self.options.broker, env)
        self.services.append(service)
        return service

    def save_dead(self, service, count=10):
        """Saved workspaces on addresses that never answer, with 40 hosts in the SSH settings."""
        known = service.ssh_dir / "known_hosts"
        known.touch()
        hard = HARDENING.format(known_hosts=known)
        key = service.ssh_dir / "id_dead"
        subprocess.run(["ssh-keygen", "-q", "-t", "ed25519", "-N", "", "-C", "crew-sc", "-f", str(key)], check=True)
        public = base64.b64decode((service.ssh_dir / "id_dead.pub").read_text().split()[1])[-32:].hex()
        (service.ssh_dir / "config").write_text("".join(
            f"Host crew-sc-dead-{number}\n  HostName {DEAD.format(number)}\n  User alice\n  IdentityFile {key}\n{hard}\n"
            for number in range(1, 41)))
        for number in range(1, count + 1):
            prepared = service.crew("connections", "prepare", "--show-ids")
            saved = service.root / "save.json"
            saved.write_text(json.dumps({
                "name": f"dead{number}", "ssh_target": f"crew-sc-dead-{number}",
                "socket_path": f"/tmp/crew-2001-{token_hex(16)}/broker.sock", "owner_uid": 2001,
                "workspace_id": str(uuid4()), "workspace_public_key": public, "mode": "private",
                "institution_id": "ucsf", "preparation_id": prepared["preparation_id"]}))
            service.crew("connections", "save", str(saved))

    def connected_before(self, service):
        """As if each saved workspace had been connected once: only those are tried after a start. The
        service must be stopped. No address answers, so what the workspace is pinned to does not matter."""
        registry = service.root / "config/crew/connections.json"
        saved = json.loads(registry.read_text())
        for one in saved["connections"]:
            one["node_id"] = token_hex(32)
        registry.write_text(json.dumps(saved))

    def press_connect(self, service):
        """Connect pressed on every workspace at once. The dials hang until ssh gives up, 30 s later."""
        def press(one):
            try:
                service.connect(one, timeout=300)
            except (OSError, http.client.HTTPException):
                pass
        presses = [threading.Thread(target=press, args=(one["id"],), daemon=True) for one in service.connections()]
        for one in presses:
            one.start()
        return presses

    def close(self):
        for service in self.services:
            service.stop()
        if self.lab:
            self.lab.down()
        if not self.options.keep:
            for service in self.services:
                service.forget()
            shutil.rmtree(self.folder, ignore_errors=True)


# ---- service start -----------------------------------------------------------------------------------


def first_answer_ms(service):
    """From starting `biorouterd` to its first answer, asked every 2 ms, the way the app starts it."""
    port, secret = free_port(), token_hex(16)
    env = service.env() | {"BIOROUTER_HOST": "127.0.0.1", "BIOROUTER_PORT": str(port),
                           "BIOROUTER_USER_ACTION_EXPECTED": "1", "BIOROUTER_SERVER__SECRET_KEY": secret}
    started = time.perf_counter()
    process = subprocess.Popen([str(service.bin / "biorouterd"), "agent"], env=env, cwd=service.root,
                               stdin=subprocess.PIPE, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    try:
        process.stdin.write((sha256(token_bytes(32)).hexdigest() + "\n").encode())
        process.stdin.close()
        while time.perf_counter() - started < 60:
            ask = http.client.HTTPConnection("127.0.0.1", port, timeout=5)
            try:
                ask.request("GET", "/status", headers={"X-Secret-Key": secret})
                if ask.getresponse().status == 200:
                    return round((time.perf_counter() - started) * 1000, 1)
            except (OSError, http.client.HTTPException):
                time.sleep(0.002)
            finally:
                ask.close()
        raise RuntimeError("no answer within 60 s")
    finally:
        process.terminate()
        process.wait(timeout=30)


def service_start(bench):
    none, ten = bench.profile("a"), bench.profile("b")
    none.start()
    none.stop()
    ten.start()
    bench.save_dead(ten)
    for press in bench.press_connect(ten):
        press.join()
    ten.stop()
    bench.connected_before(ten)
    first_answer_ms(none), first_answer_ms(ten)  # the first of each reads cold files
    none_ms, ten_ms = [], []
    for number in range(bench.runs):  # in turn, so that a busy minute falls on both
        for service, kept in ((none, none_ms), (ten, ten_ms))[:: 1 if number % 2 else -1]:
            kept.append(first_answer_ms(service))
    bench.record.update(none_ms=none_ms, ten_ms=ten_ms)


# ---- requests while dials hang ---------------------------------------------------------------------------


def first_token_ms(service, session):
    client = service.client(timeout=120)
    started = time.perf_counter()
    first = None
    try:
        for event in client.events("/reply", {"session_id": session, "user_message": {
                "role": "user", "created": int(time.time()), "content": [{"type": "text", "text": "Say fine."}],
                "metadata": {"userVisible": True, "agentVisible": True}}}):
            if event.get("type") == "Error":
                raise RuntimeError(str(event.get("error"))[:300])
            message = event.get("message") or {}
            if first is None and event.get("type") == "Message" and message.get("role") == "assistant" and any(
                    part.get("text") for part in message.get("content", [])):
                first = round((time.perf_counter() - started) * 1000, 1)
            if event.get("type") == "Finish":
                break
    finally:
        client.close()
    if first is None:
        raise RuntimeError("the turn ended without a word")
    return first


def _ask(service, session, count, keep):
    client = service.client(timeout=60)
    client.timed("GET", "/status")
    for _ in range(count):
        for name, path in (("connections", "/crew/connections"), ("sidebar", "/sessions/sidebar?limit=50"),
                           ("status", "/status")):
            client.timed("GET", "/status")  # wakes the service, so that waking is on nobody's account
            took = client.timed("GET", path, proof=True)
            if took is None:
                raise RuntimeError(f"{path} did not answer")
            keep.setdefault(name, []).append(round(took, 2))
        keep.setdefault("first_token", []).append(first_token_ms(service, session))
    client.close()


def requests(bench):
    """A 95th percentile of 20 is the second slowest one, which on a busy computer is chance: with
    nothing changed, 20 samples have said 30 ms more and 100 samples 4 ms less. So this takes 100."""
    model, address = stub_model.start()
    # Only made-up text goes to the stub, which runs in this program.
    service = bench.profile("a", {"BIOROUTER_PROVIDER": "openai", "BIOROUTER_MODEL": stub_model.MODEL,
                                  "OPENAI_HOST": address, "OPENAI_API_KEY": "stub"})
    service.start()
    bench.save_dead(service)
    folder = service.root / "work"
    folder.mkdir()
    session = service.api("POST", "/agent/start", {"working_dir": str(folder)}, proof=True, timeout=120)["id"]
    quiet, hanging, hung = {}, {}, []
    _ask(service, session, 2, {})  # warm
    # Quiet and hanging in turn, so that both see the same computer.
    each = 5
    for _ in range(max(1, bench.runs // each)):
        _ask(service, session, each, quiet)
        presses = bench.press_connect(service)
        time.sleep(1.5)
        began = time.time()
        _ask(service, session, each, hanging)
        hung.append([round(time.time() - began, 1), sum(1 for one in presses if one.is_alive()),
                     sum(1 for _, name in service.children() if name == "ssh")])
        for press in presses:
            press.join()
    model.shutdown()
    bench.record.update(quiet=quiet, hanging=hanging, still_hanging_at_the_end=hung)


# ---- a frozen bridge ---------------------------------------------------------------------------------------


def _connected(bench, count):
    bench.lab = Lab(bench.folder.name, bench.folder, bench.options.image).up()
    service = bench.profile("a")
    bench.lab.write_ssh(service)
    service.start()
    for number in range(1, count + 1):
        service.crew("host", "--name", f"ws{number}", "--server", "crew-sc-server", "--institution", "ucsf",
                     "--agent-access", "off", "--yes")
    return service


def frozen_read(bench):
    """The first signed read after the computer wakes, on bridges that died meanwhile. The bridges are
    stopped on the server, and the service with them for longer than `probe_before_use` (170 s), so
    that its own idle check cannot replace them first. Any answer counts, a refusal too: the limit is
    on the wait."""
    service = _connected(bench, 5)
    ids = [one["id"] for one in service.connections()]
    took, said, frozen = [], [], []

    def read(one):
        started = time.perf_counter()
        try:
            service.signed_read(one, timeout=240)
            answer = "answered"
        except ApiError as error:
            answer = error.code or str(error)
        took.append(round(time.perf_counter() - started, 2))
        said.append(answer)

    for _ in range(max(1, round(bench.runs / len(ids)))):
        for one in ids:
            service.connect(one)
        bench.lab.as_user("alice", f"pkill -STOP -u alice -f '{BRIDGE}'")
        service.freeze()
        time.sleep(180)
        frozen.append(bench.lab.stopped_bridges())
        reads = [threading.Thread(target=read, args=(one,)) for one in ids]
        service.thaw()
        for one in reads:
            one.start()
        for one in reads:
            one.join()
        bench.lab.kill_bridges()
        time.sleep(5)
    bench.record.update(read_s=took, answers=said, frozen=frozen)


# ---- idle and offline ------------------------------------------------------------------------------------------


def _follow(service, seconds, every=0.25):
    """Processor time of the service and its ssh, and how many ssh ran."""
    seen, most, counted = {}, 0, {}
    start_cpu, began = cpu_seconds(service.pid), time.time()
    while time.time() - began < seconds:
        now = time.time()
        alive = [pid for pid, name in children_of(service.pid) if name == "ssh"]
        for pid in alive:
            if int(now) != seen.get(pid):  # an ssh's own time, read once a second while it lives
                seen[pid], counted[pid] = int(now), cpu_seconds(pid)
        most = max(most, len(alive))
        time.sleep(max(0, every - (time.time() - now)))
    spent = time.time() - began
    used = cpu_seconds(service.pid) - start_cpu
    return {"seconds": round(spent, 1), "service_cpu_s": round(used, 3), "ssh_cpu_s": round(sum(counted.values()), 3),
            "core_percent": round((used + sum(counted.values())) / spent * 100, 3), "most_ssh": most,
            "ssh_seen": len(counted)}


def idle(bench):
    service = _connected(bench, 5)
    time.sleep(30)

    def moved():
        path = "/sys/class/net/eth0/statistics"
        return sum(int(one) for one in bench.lab.as_user("root", f"cat {path}/rx_bytes {path}/tx_bytes").split())

    before = moved()
    seen = _follow(service, 600 * bench.scale)
    bench.record.update(seen, bytes_per_s=round((moved() - before) / seen["seconds"], 1),
                        up=[one["status"] for one in service.connections()])


def offline(bench):
    service = bench.profile("a")
    service.start()
    bench.save_dead(service)
    for press in bench.press_connect(service):
        press.join()
    service.stop()
    bench.connected_before(service)
    service.start()
    began = len(service.dials())
    seen = _follow(service, 600 * bench.scale)
    bench.record.update(seen, dials=[one[0] for one in service.dials()[began:] if one[2] == "bridge"])


MEASURES = {"service-start": service_start, "requests": requests, "frozen-read": frozen_read, "idle": idle,
            "offline": offline}


def execute(name, folder, options):
    bench = Bench(name, folder, options)
    try:
        bench.folder.mkdir(parents=True, exist_ok=True)
        MEASURES[name](bench)
    except (Exception, KeyboardInterrupt) as error:
        bench.record["error"] = f"{type(error).__name__}: {error}"[:1500]
    finally:
        bench.close()
    bench.record["ended_at"] = round(time.time(), 3)
    return bench.record
