"""The live runs: each one sets up its own server and profile, makes one fault, watches, and leaves a
record for judge.py. Lengths of faults follow `--scale`; the limits a run is held to never do.

`broken` spoils a run on purpose in the one way its check exists for (see BREAKS). Such a run must fail.
"""

import json
import random
import shutil
import subprocess
import sys
import time
from pathlib import Path

import judge
from lab import WORKSPACES, Lab, make_profile
from service import HERE, Watch, programs

MINUTE = 60
WHYS = ("woke", "unlocked", "network", "app", "crew")


class Context:
    def __init__(self, run, folder, options):
        self.run, self.options = run, options
        self.scale, self.broken = options.scale, options.broken
        self.folder = Path(folder)
        self.lab = self.service = self.watch = None
        self.owned = []  # services and processes this run started, stopped in `close`
        self.record = {"run": run, "image": options.image, "scale": self.scale, "broken": self.broken,
                       "label": options.label, "started_at": round(time.time(), 3), "marks": {},
                       "programs": programs(options.bin, options.broker),
                       "events_sent": [], "events_known": None, "restarts": 0, "second_service": False,
                       "places": [], "killed": 0, "probes": [], "error": None, "notes": []}

    # ---- set up and tear down --------------------------------------------------------------------

    def say(self, text):
        print(f"{time.strftime('%H:%M:%S')} {self.run}: {text}", flush=True)

    def begin(self, workspaces=3, jump=False, via_jump=False, bin_dir=None, env=None, **ssh):
        """A server with `workspaces` workspaces, and a profile whose service is connected to each."""
        # Short, because the service's socket path must fit in 103 bytes.
        self.lab = Lab(self.folder.name, self.folder, self.options.image, jump).up()
        self.service = self.profile("a", bin_dir, env)
        self.lab.write_ssh(self.service, via_jump=via_jump, **ssh)
        self.service.start()
        for name in WORKSPACES[:workspaces]:
            self.host(name)
        self.follow(self.service)
        self.say(f"{workspaces} connected")

    def host(self, name, server="crew-sc-server"):
        self.service.crew("host", "--name", name, "--server", server, "--institution", "ucsf",
                          "--agent-access", "off", "--yes")

    def profile(self, name, bin_dir=None, env=None):
        # Another version installs the server program that came with it: the one beside its own files.
        broker = None if bin_dir else self.options.broker
        service = make_profile(self.folder / name, bin_dir or self.options.bin, broker, env)
        self.owned.append(service)
        return service

    def follow(self, service):
        """Watch this service from now on: the record is about its connections."""
        if self.watch:
            self.watch.stop()
        self.service = service
        self.record["connections"] = [
            {"id": one["id"], "workspace": one["workspace_id"], "name": one["name"]}
            for one in sorted(service.connections(), key=lambda one: one["name"])]
        self.watch = Watch(service)
        self.watch.start()

    def close(self):
        if self.watch:
            self.watch.stop()
        for one in self.owned:
            try:
                one.stop()
            except (OSError, subprocess.TimeoutExpired) as error:
                self.record["notes"].append(f"stop: {type(error).__name__}")
        if self.lab and not self.options.keep:
            self.lab.down()
            self.keep_logs()
            for service in self.owned:
                if hasattr(service, "forget"):
                    service.forget()
            shutil.rmtree(self.folder, ignore_errors=True)

    def keep_logs(self):
        """The services' own log lines about Crew, for the record of a run that surprises."""
        kept = self.record["service_log"] = []
        for path in sorted(self.folder.glob("*/state/logs/**/*.log")):
            kept += [line[:400] for line in path.read_text(errors="replace").splitlines()
                     if "crew" in line.lower() and any(level in line for level in ("WARN", "ERROR", "INFO"))]
        del kept[:-400]

    # ---- time --------------------------------------------------------------------------------------

    def mark(self, name):
        self.record["marks"][name] = round(time.time(), 3)
        self.say(name)

    def wait(self, seconds, scaled=False):
        time.sleep(seconds * (self.scale if scaled else 1))

    def probe(self):
        """Ask whether the server can be reached at all, which is what a network fault must prevent."""
        self.record["probes"].append([round(time.time(), 3), self.lab.reachable()])

    def ids(self):
        return [one["id"] for one in self.record["connections"]]

    def until(self, test, limit, settle=0.0):
        """Wait at most `limit` seconds for `test` to hold for `settle` seconds. Whether it did."""
        end, held = time.time() + limit, None
        while time.time() < end:
            if test():
                held = held or time.time()
                if time.time() - held >= settle:
                    return True
            else:
                held = None
            time.sleep(0.2)
        return False

    def all_up(self, ids=None):
        return all(judge.is_up(self.watch.now(one)) for one in ids or self.ids())

    def come_back(self):
        """Wait until each link is up and stays up. Longer than the limit of the run, so that a miss
        says when the link was back, and not "never"."""
        return self.until(self.all_up, 60 if self.broken else 4 * MINUTE, settle=10)

    # ---- faults and events ----------------------------------------------------------------------------

    def cut(self):
        self.lab.cut_box()

    def event(self, why):
        self.record["events_known"] = self.service.try_now(why)
        self.record["events_sent"].append([round(time.time(), 3), why])

    def restart_service(self):
        self.service.stop()
        self.service.start()
        self.record["restarts"] += 1

    # ---- the end of a run --------------------------------------------------------------------------------

    def finish(self, prove=True):
        """Stop watching, then ask each connection for a signed answer, then read the server's log."""
        record = self.record
        record["ended_at"] = round(time.time(), 3)
        self.watch.stop()
        record.update(states=self.watch.states, missed=self.watch.missed, ssh_counts=self.watch.ssh_counts,
                      list_ms=self.watch.list_ms, control_ms=self.watch.control_ms, proof={})
        for one in record["connections"] if prove else ():
            before, started = len(self.service.dials()), time.perf_counter()
            try:
                self.service.signed_read(one["id"], timeout=60)
                answered = True
            except Exception as error:  # any refusal is the finding
                answered = False
                record["notes"].append(f"{one['name']}: {error}")
            record["proof"][one["id"]] = {
                "ok": answered, "ms": round((time.perf_counter() - started) * 1000),
                "dials": sum(1 for dial in self.service.dials()[before:] if dial[2] == "bridge")}
        self.collect()

    def collect(self):
        record = self.record
        record["dials"] = [[when, kind, workspace] for when, _, kind, workspace in self.service.dials()]
        record["asked"] = self.service.asked()
        for where, box in (("server", self.lab.srv), ("jump", self.lab.jump and self.lab.hop)):
            if box:
                record[where] = {"logins": self.lab.logins(box), "bans": self.lab.bans(box),
                                 "penalties": self.lab.penalties(box)}


# ---- the table -----------------------------------------------------------------------------------------


def _outage(minutes, cut, watch_all=False):
    def run(ctx):
        ctx.begin()
        ctx.lab.network(False)
        ctx.mark("down")
        if cut:
            ctx.cut()
        ctx.probe()
        ctx.wait(minutes * MINUTE - 7)
        ctx.probe()
        if ctx.broken != "stays-down":
            ctx.lab.network(True)
        ctx.mark("back")
        limit = judge.LIMITS[ctx.run]
        if watch_all:
            ctx.wait(limit)
        else:
            ctx.until(ctx.all_up, limit + 5, settle=10)
        ctx.finish()
    return run


def _no_answer(minutes, watch_all=False):
    """The server stops answering, as one that nobody can reach. Without its network it would not do
    for a long one: Docker then takes each connection itself and closes it, which is another fault."""
    def run(ctx):
        ctx.begin()
        ctx.lab.pause(True)
        ctx.mark("down")
        ctx.probe()
        ctx.wait(minutes * MINUTE, scaled=True)
        ctx.probe()
        if ctx.broken != "stays-down":
            ctx.lab.pause(False)
        ctx.mark("back")
        limit = judge.LIMITS[ctx.run]
        if watch_all:
            ctx.wait(limit)
        else:
            ctx.until(ctx.all_up, limit + 5, settle=10)
        if ctx.broken == "stays-down":
            ctx.lab.pause(False)  # so that the log can be read; the watch has ended by then
            ctx.lab.stop_brokers()
        ctx.finish()
    return run


def frozen_workspace(ctx):
    """On a profile that never connected before: another computer of the same person."""
    ctx.begin(workspaces=1)
    known = ctx.service.connections()[0]
    fresh = ctx.profile("b")
    ctx.lab.write_ssh(fresh)
    fresh.start()
    prepared = fresh.crew("connections", "prepare", "--show-ids")
    saved = {key: known[key] for key in ("name", "ssh_target", "socket_path", "owner_uid", "workspace_id",
                                         "workspace_public_key", "mode", "institution_id")}
    (fresh.root / "save.json").write_text(json.dumps(saved | {"preparation_id": prepared["preparation_id"]}))
    fresh.crew("connections", "save", str(fresh.root / "save.json"))
    ctx.follow(fresh)
    ctx.lab.signal_brokers("STOP")
    ctx.mark("down")
    ctx.record["connect_worked"] = fresh.connect(ctx.ids()[0])
    ctx.wait(30 * MINUTE, scaled=True)
    if ctx.broken != "stays-down":
        ctx.lab.signal_brokers("CONT")
    ctx.mark("back")
    if ctx.until(ctx.all_up, judge.LIMITS[ctx.run] + 5, settle=10):
        # This computer is not a member yet, so it joins as the same account before the signed read.
        ctx.record["joined"] = fresh.crew("join", "--no-wait", check=False, timeout=60) is not None
    ctx.finish()


def silent_login(ctx):
    ctx.begin(workspaces=2)
    ctx.lab.login_mode("silent")
    ctx.mark("silent")
    ctx.cut()
    # Two tries at least 10 minutes apart, then a quiet stretch that would show a third.
    ctx.wait(13 * MINUTE)
    if ctx.broken == "extra-dial":
        ctx.service.connect(ctx.ids()[0], timeout=60)
    ctx.wait(15 * MINUTE, scaled=True)
    ctx.mark("answering")
    ctx.lab.login_mode("key")
    ctx.wait(1)
    ctx.service.connect(ctx.ids()[0])
    ctx.until(ctx.all_up, 90, settle=5)
    ctx.wait(5)
    ctx.mark("cut")
    ctx.cut()
    ctx.wait(3)
    ctx.until(ctx.all_up, 62, settle=10)
    ctx.finish()


def jump_key(ctx):
    ctx.begin(workspaces=2, jump=True, via_jump=True)
    ctx.mark("down")
    ctx.lab.restart(ctx.lab.hop)
    if ctx.broken == "stays-down":
        ctx.lab.login_mode("password", "hop", ctx.lab.hop)
    ctx.mark("back")
    ctx.wait(3)
    ctx.until(ctx.all_up, judge.LIMITS[ctx.run], settle=10)
    ctx.finish()


def jump_password(ctx):
    ctx.begin(workspaces=3, jump=True, via_jump=True)
    ctx.lab.login_mode("password", "hop", ctx.lab.hop)
    ctx.mark("fault")
    ctx.lab.cut_box(ctx.lab.hop)
    ctx.wait(4 * MINUTE)
    if ctx.broken == "extra-dial":
        ctx.service.connect(ctx.ids()[0])
    ctx.wait(6 * MINUTE, scaled=True)
    ctx.finish(prove=False)


def upgrade(ctx):
    """A profile of an older Biorouter, whose person was removed while it was not running."""
    ctx.begin(workspaces=1)
    host = ctx.service
    host.crew("enroll", "invite", "@bob")
    member = ctx.profile("b", bin_dir=ctx.options.old_bin)
    ctx.record["old_programs"] = programs(ctx.options.old_bin)
    ctx.lab.write_ssh(member, user="bob")
    member.start()
    member.crew("setup", "--server", "crew-sc-server")
    ctx.record["opened"] = member.crew("open", "ws1", "--server", "crew-sc-server")
    # What a person does next, in the app or the terminal: look at it.
    member.signed_read(member.connections()[0]["id"])
    member.stop()
    if ctx.broken != "still-member":
        host.crew("enroll", "revoke", "@bob", "--confirm", "@bob")
    member.bin, member.broker_dir = Path(ctx.options.bin), ctx.options.broker
    member.start()
    ctx.mark("back")
    ctx.follow(member)
    ctx.wait(3 * MINUTE)
    ctx.finish(prove=False)


def asleep(ctx):
    ctx.begin()
    ctx.service.freeze()
    ctx.mark("down")
    ctx.lab.restart()
    if ctx.broken != "stays-down":
        ctx.lab.start_brokers()
    ctx.wait(5 * MINUTE, scaled=True)
    ctx.service.thaw()
    ctx.mark("back")
    ctx.wait(1)
    ctx.come_back()
    ctx.finish()


def server_restart(ctx):
    ctx.begin()
    ctx.lab.stop_brokers()
    ctx.mark("down")
    ctx.lab.restart()
    ctx.wait(45)
    if ctx.broken != "stays-down":
        ctx.lab.start_brokers()
    ctx.mark("back")
    ctx.come_back()
    ctx.finish()


def server_closing(ctx):
    """The first redial comes at once, and meets a server that closes it before the sign-in. A
    restart does that too, but only when the redial lands within its first second or so."""
    ctx.begin()
    ctx.lab.closes(True)
    ctx.mark("down")
    ctx.cut()
    ctx.wait(10)
    if ctx.broken != "stays-down":
        ctx.lab.closes(False)
    ctx.mark("back")
    ctx.come_back()
    ctx.lab.closes(False)
    ctx.finish()


def service_restart(ctx):
    ctx.begin()
    ctx.service.stop()
    ctx.mark("down")
    if ctx.broken == "stays-down":
        ctx.lab.stop_brokers()
    ctx.service.start()
    ctx.record["restarts"] += 1
    ctx.mark("back")
    ctx.wait(1)
    ctx.until(ctx.all_up, 30, settle=10)
    ctx.finish()


def disconnected(ctx):
    ctx.begin()
    first, second, _ = ctx.ids()
    ctx.service.disconnect(first)
    ctx.wait(1)
    ctx.mark("disconnected")
    ctx.restart_service()
    ctx.mark("back")
    if ctx.broken == "extra-dial":
        ctx.service.connect(first)
    ctx.wait(20)
    for why in WHYS:
        ctx.event(why)
        ctx.wait(3)
    ctx.lab.network(False)
    ctx.wait(5)
    ctx.lab.network(True)
    ctx.record["events_sent"].append([round(time.time(), 3), "network away and back"])
    ctx.service.freeze()
    ctx.wait(75)
    ctx.service.thaw()
    ctx.record["events_sent"].append([round(time.time(), 3), "a clock gap of 75 s"])
    ctx.wait(20)
    ctx.until(lambda: ctx.all_up(ctx.ids()[1:]), 60, settle=5)
    ctx.finish(prove=False)


def sign_in_needed(ctx):
    ctx.begin(workspaces=2)
    ctx.lab.login_mode("password")
    ctx.mark("fault")
    ctx.cut()
    second = None
    for minute in range(max(12, round(45 * ctx.scale))):
        ctx.wait(MINUTE)
        ctx.event("app" if minute % 2 else "network")
        if minute in (4, 25):
            ctx.restart_service()
        if minute == 6:
            second = ctx.service.start_second()
            ctx.owned.append(_Process(second))
            ctx.record["second_service"] = True
        if minute == 9 and ctx.broken == "extra-dial":
            for one in ctx.ids() * 2:
                ctx.service.connect(one)
        if minute == 10:
            ctx.mark("handed_over")  # the second service keeps the connections from here on
            ctx.restart_service()
    ctx.finish(prove=False)


class _Process:
    def __init__(self, process):
        self.process = process

    def stop(self):
        if self.process.poll() is None:
            self.process.terminate()
            try:
                self.process.wait(timeout=15)
            except subprocess.TimeoutExpired:
                self.process.kill()


def _with_agent(folder):
    def run(ctx):
        """The key is only in an agent. It signs at first, and later waits for ever."""
        ctx.folder.mkdir(parents=True, exist_ok=True)
        place = ctx.folder / folder
        place.mkdir(mode=0o700)
        shown, real, log, hang = place / "agent.sock", place / "real.sock", place / "asked.log", place / "hang"
        log.touch()
        # The lab makes its keys, then they go into the agent, then the profile is written.
        lab = ctx.lab = Lab(ctx.folder.name, ctx.folder, ctx.options.image).up()
        ctx.owned.append(_Process(subprocess.Popen(["/usr/bin/ssh-agent", "-D", "-a", str(real)],
                                                   stdout=subprocess.DEVNULL)))
        while not real.exists():
            time.sleep(0.05)
        subprocess.run(["/usr/bin/ssh-add", "-q", str(lab.keys / "alice")], check=True,
                       env={"SSH_AUTH_SOCK": str(real), "PATH": "/usr/bin:/bin"}, stderr=subprocess.DEVNULL)
        ctx.owned.append(_Process(subprocess.Popen(
            [sys.executable, str(HERE / "agent.py"), str(shown), str(real), str(log), str(hang)])))
        while not shown.exists():
            time.sleep(0.05)
        ctx.service = ctx.profile("a", env={"CREW_SC_KEEP_AGENT": "1"})
        lab.write_ssh(ctx.service, agent=shown)
        ctx.service.start()
        for name in WORKSPACES[:2]:
            ctx.host(name)
        ctx.follow(ctx.service)
        hang.touch()
        ctx.mark("fault")
        ctx.cut()
        ctx.wait(13 * MINUTE)
        if ctx.broken == "extra-dial":
            for one in ctx.ids():
                ctx.service.connect(one, timeout=60)
        ctx.wait(12 * MINUTE, scaled=True)
        ctx.finish(prove=False)
        ctx.record["agent"] = [[float(when), what] for when, what in
                               (line.split() for line in log.read_text().splitlines())]
    return run


def one_sign_in(ctx):
    ctx.begin()
    ctx.lab.login_mode("password")
    ctx.service.stop()
    ctx.service.start()
    ctx.record["restarts"] += 1
    ctx.wait(3)
    ctx.mark("fault")
    if ctx.broken == "extra-dial":
        ctx.lab.login_mode("key")
        for one in ctx.ids()[1:]:
            ctx.service.connect(one)
    if ctx.sign_in(ctx.record["connections"][0]["name"]):
        ctx.mark("signed_in")
        ctx.until(ctx.all_up, 45, settle=10)
    ctx.finish()


def _sign_in(ctx, name):
    """The real `crew auth`, with the password typed at its prompt."""
    transcript = ctx.service.root / "signin.txt"
    done = subprocess.run(
        [sys.executable, str(HERE / "terminal.py"), "signin", str(transcript), str(ctx.lab.keys / "password"),
         str(ctx.service.bin / "biorouter"), "crew", "--connection", name, "auth"],
        env=ctx.service.env(), cwd=ctx.service.root, stdin=subprocess.DEVNULL, timeout=120)
    # ssh does not echo a password. Taken out all the same, so that no record can ever hold one.
    said = transcript.read_text(errors="replace") if transcript.exists() else ""
    ctx.record["sign_in_said"] = said.replace(ctx.lab.password, "(password)")[-1500:]
    return done.returncode == 0


Context.sign_in = _sign_in


def flapping(ctx):
    """Always the full 10 minutes, whatever the scale: the limit is a number in 10 minutes."""
    ctx.begin(workspaces=1)
    ctx.mark("fault")
    end, turn = time.time() + 10 * MINUTE, 0
    while time.time() < end:
        open_now = len(ctx.lab.bridges())
        ctx.record["places"].append([round(time.time(), 3), open_now])
        ctx.lab.kill_bridges()
        ctx.record["killed"] += open_now
        if turn % 3 == 0:
            ctx.event(WHYS[(turn // 3) % len(WHYS)])
        if ctx.broken == "extra-dial":
            ctx.service.connect(ctx.ids()[0], timeout=30)
        turn += 1
        ctx.wait(10)
    ctx.mark("fault_over")
    ctx.finish(prove=False)


# ---- the soak ------------------------------------------------------------------------------------------


def soak(ctx):
    """Hours at the real timings, with a scripted fault every 10 to 20 minutes."""
    ctx.begin()
    record = ctx.record
    chance = random.Random(record.setdefault("seed", 20261222))
    record["resources"] = {"memory_mb": [], "files": [], "ssh": []}
    record["faults"], away = [], []
    quick = ctx.options.quick
    start, end = time.time(), time.time() + (quick or 8 * 3600) * (1 if quick else ctx.scale)
    pause = (60, 120) if quick else (600, 1200)
    faults = (_soak_drop, _soak_cut, _soak_bridge, _soak_broker, _soak_reboot, _soak_sleep, _soak_service)
    order = []
    while time.time() < end:
        if ctx.broken == "stays-down" and time.time() > (start + end) / 2:
            ctx.lab.network(False)
            ctx.wait(max(0, end - time.time()))
            break
        _measure(ctx)
        wake = time.time() + chance.uniform(*pause)
        while time.time() < min(wake, end):
            ctx.wait(min(30, max(0.1, min(wake, end) - time.time())))
            _measure(ctx)
        if time.time() >= end:
            break
        # One new service, in the first round: after it a single service lives long enough to show a leak.
        order = order or chance.sample(faults, len(faults))
        fault = order.pop()
        if fault is _soak_service:
            faults = tuple(one for one in faults if one is not fault)
        began = time.time()
        fault(ctx, chance, quick)
        away.append([round(began, 3), round(time.time(), 3)])
        record["faults"].append([round(began, 3), round(time.time(), 3), fault.__name__[6:]])
        ctx.say(f"{fault.__name__[6:]}, {round(time.time() - began)} s")
    record["away"] = away
    stop = time.time()
    ctx.finish()
    record["share_up"] = share_up(record, start, stop)
    record["odd_log_lines"] = odd_lines(ctx.service.root / "state/logs", start)


def share_up(record, start, stop):
    """The part of the time the server was reachable in which each connection was up, the lowest one."""
    def overlap(spans, others):
        return sum(max(0, min(b, d) - max(a, c)) for a, b in spans for c, d in others)
    shares = []
    for one in record["connections"]:
        seen, up = record["states"].get(one["id"], []), []
        for index, (when, state) in enumerate(seen):
            until = seen[index + 1][0] if index + 1 < len(seen) else stop
            if judge.is_up(state):
                up.append([max(when, start), until])
        reachable = (stop - start) - sum(b - a for a, b in record["away"])
        shares.append((sum(b - a for a, b in up) - overlap(up, record["away"])) / reachable)
    return round(min(shares), 4) if shares else None


def _measure(ctx):
    pid = ctx.service.pid
    if not pid or not ctx.service.alive():
        return
    now, keep = round(time.time(), 3), ctx.record["resources"]
    rss = subprocess.run(["ps", "-o", "rss=", "-p", str(pid)], capture_output=True, text=True).stdout.strip()
    keep["memory_mb"].append([now, round(int(rss or 0) / 1024, 1)])
    files = subprocess.run(["lsof", "-n", "-P", "-p", str(pid)], capture_output=True, text=True).stdout
    keep["files"].append([now, files.count("\n")])
    keep["ssh"].append([now, sum(1 for _, name in ctx.service.children() if name == "ssh")])


def _soak_drop(ctx, chance, quick):
    ctx.lab.network(False)
    ctx.wait(chance.uniform(5, 20) if quick else chance.uniform(20, 300))
    ctx.lab.network(True)


def _soak_cut(ctx, chance, quick):
    ctx.cut()


def _soak_bridge(ctx, chance, quick):
    ctx.lab.kill_bridges()


def _soak_broker(ctx, chance, quick):
    ctx.lab.stop_brokers()
    ctx.wait(10 if quick else chance.uniform(20, 180))
    ctx.lab.start_brokers()


def _soak_reboot(ctx, chance, quick):
    ctx.lab.restart()
    ctx.wait(5 if quick else chance.uniform(10, 60))
    ctx.lab.start_brokers()


def _soak_sleep(ctx, chance, quick):
    ctx.service.freeze()
    ctx.wait(65 if quick else chance.uniform(65, 600))
    ctx.service.thaw()


def _soak_service(ctx, chance, quick):
    ctx.restart_service()


#: Warnings and errors a soak explains: the faults it makes, and what a profile with no settings says.
EXPLAINED = ("crew link:", "crew keeper:", "Crew bridge", "Crew connection", "dialling again",
             "Configuration value not found: extensions")


def odd_lines(folder, since):
    """WARN and ERROR lines of the service's own log that no fault explains, without their time."""
    found = []
    for path in sorted(Path(folder).rglob("*.log")) if Path(folder).exists() else ():
        if path.stat().st_mtime < since:
            continue
        for line in path.read_text(errors="replace").splitlines():
            level = "ERROR" if "ERROR" in line else "WARN" if "WARN" in line else None
            if level and not any(known in line for known in EXPLAINED):
                found.append(line[:300])
    return found


RUNS = {
    "drop": _outage(0.5, cut=False, watch_all=True),
    "drop-cut": _outage(0.5, cut=True),
    "long-outage": _no_answer(90),
    "frozen-server": _no_answer(3, watch_all=True),
    "frozen-workspace": frozen_workspace,
    "silent-login": silent_login,
    "jump-key": jump_key,
    "jump-password": jump_password,
    "upgrade": upgrade,
    "sleep": asleep,
    "server-restart": server_restart,
    "server-closing": server_closing,
    "service-restart": service_restart,
    "disconnected": disconnected,
    "sign-in-needed": sign_in_needed,
    "agent-listed": _with_agent("1password"),
    "agent-other": _with_agent("plain"),
    "one-sign-in": one_sign_in,
    "flapping": flapping,
    "soak": soak,
}
#: How each run is spoiled, and words of the check that must then fail.
BREAKS = {
    "drop": ("stays-down", "connected again"), "drop-cut": ("stays-down", "connected again"),
    "long-outage": ("stays-down", "connected again"), "frozen-server": ("stays-down", "connected again"),
    "frozen-workspace": ("stays-down", "connected again"), "silent-login": ("extra-dial", "dials while"),
    "jump-key": ("stays-down", "connected again"), "jump-password": ("extra-dial", "refused sign-ins"),
    "upgrade": ("still-member", "ended membership"), "sleep": ("stays-down", "connected again"),
    "server-restart": ("stays-down", "connected again"), "service-restart": ("stays-down", "connected again"),
    "server-closing": ("stays-down", "connected again"),
    "disconnected": ("extra-dial", "after Disconnect"), "sign-in-needed": ("extra-dial", "refused sign-ins"),
    "agent-listed": ("extra-dial", "never asked"), "agent-other": ("extra-dial", "is asked"),
    "one-sign-in": ("extra-dial", "logins in"), "flapping": ("extra-dial", "dials in"),
    "soak": ("stays-down", "connected while"),
}


def caught(record):
    """Whether a spoiled run failed for the right reason. One that broke off proves nothing."""
    named = BREAKS[record["run"]][1]
    return not record["error"] and any(named in check["check"] and not check["ok"] for check in record["checks"])


def execute(run, folder, options):
    """Run one, always clean up, and return its record with the verdict in it."""
    ctx = Context(run, folder, options)
    try:
        RUNS[run](ctx)
    except (Exception, KeyboardInterrupt) as error:
        ctx.record["error"] = f"{type(error).__name__}: {error}"[:1500]
        if ctx.watch:
            ctx.watch.stop()
            ctx.record.setdefault("states", ctx.watch.states)
        if isinstance(error, KeyboardInterrupt):
            ctx.close()
            raise
    ctx.close()
    ctx.record["checks"] = judge.judge(ctx.record)
    ctx.record["passed"] = judge.passed(ctx.record["checks"])
    return ctx.record
