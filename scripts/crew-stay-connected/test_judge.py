"""The judge is tested too: `python3 -m unittest test_judge` (no Docker, under a second).

For each run there is one record that must pass, and one spoiled copy for each thing that run is
there to catch. A spoiled copy must fail, and on the check that names the fault.
"""

import copy
import signal
import subprocess
import sys
import tempfile
import time
import unittest
from pathlib import Path
from types import SimpleNamespace

import judge
import lab
import measure
import runs
import service

IDS = ("a", "b", "c")
T = 1000.0


def base(run, count=3, **marks):
    ones = [{"id": one, "workspace": f"w-{one}", "name": f"ws{number}"}
            for number, one in enumerate(IDS[:count], 1)]
    return {"run": run, "error": None, "connections": ones, "marks": marks, "dials": [], "asked": "",
            "states": {one["id"]: [[T, "connected"]] for one in ones},
            "proof": {one["id"]: {"ok": True, "ms": 5, "dials": 0} for one in ones},
            "server": {"logins": [taken(T - 5)], "bans": [0, 0, 0], "penalties": {"deferred": 0, "dropped": 0, "active": 0}},
            "jump": {"logins": [], "bans": [0, 0, 0], "penalties": {"deferred": 0, "dropped": 0, "active": 0}},
            "list_ms": [[T + n, 1.0] for n in range(200)], "control_ms": [[T + n, 0.3] for n in range(200)],
            "missed": 0, "places": [], "killed": 0, "events_sent": [], "restarts": 0, "second_service": False,
            "probes": [[T + 11, False], [T + 35, False]]}


def taken(when, how="publickey"):
    return {"at": when, "port": 1, "user": "alice", "accepted": how, "refused": False, "end": None}


def returns(run, back, took, down=T + 10, count=3):
    """A record in which every connection is lost at `down` and is up again `took` s after `back`."""
    record = base(run, count, down=down, back=back)
    for one in record["states"].values():
        one += [[down + 90, "reconnecting/unreachable"], [back + took, "connected"]]
    return record


def bridge(when, one="a"):
    return [when, "bridge", f"w-{one}"]


def refusal(when):
    return {"at": when, "port": 1, "user": "alice", "accepted": None, "refused": True, "end": "closed"}


def waiting(record, when, reason="needs_you/sign_in"):
    for one in record["states"].values():
        one.append([when, reason])
    return record


def good_long_outage():
    record = returns("long-outage", T + 5410, 200)
    # The longest wait the design allows, 6 minutes, after a try of 30 s that nobody answered.
    record["dials"] = [bridge(T + 10 + 151 + 388 * n) for n in range(14)]
    record["ssh_counts"] = [[T, 3], [T + 100, 0]] + [
        change for when, _, _ in record["dials"] for change in ([when, 1], [when + 30, 0])]
    for one in record["states"].values():
        one[1][1] = "reconnecting/network"
    return record


def good_silent():
    record = base("silent-login", 2, silent=T + 10, answering=T + 1700, cut=T + 1720)
    for one in record["states"].values():
        one += [[T + 11, "reconnecting/unreachable"], [T + 700, "needs_you/not_answering"],
                [T + 1702, "connected"], [T + 1721, "reconnecting/unreachable"], [T + 1725, "connected"]]
    record["dials"] = [bridge(T + 12), bridge(T + 640), bridge(T + 1701), bridge(T + 1722)]
    return record


def good_jump_password():
    record = waiting(base("jump-password", fault=T + 10), T + 14)
    record["jump"]["logins"] = [refusal(T + 13)]
    record["dials"] = [bridge(T + 12)]
    return record


def good_upgrade():
    record = waiting(base("upgrade", 1, back=T), T + 3, "ended/ended")
    record["dials"] = [bridge(T + 1)]
    return record


def good_disconnected():
    record = base("disconnected", disconnected=T + 10, back=T + 13)
    record["states"]["a"].append([T + 10, "off"])
    for one in "bc":
        record["states"][one] += [[T + 12, "reconnecting"], [T + 15, "connected"]]
    record["dials"] = [bridge(T + 14, "b"), bridge(T + 14, "c")]
    record["events_sent"] = [[T + 20 + n, "app"] for n in range(7)]
    return record


def good_sign_in():
    record = waiting(base("sign-in-needed", 2, fault=T + 10, handed_over=T + 670), T + 14)
    waiting(record, T + 672, "off")
    record["server"]["logins"] += [refusal(T + 13), refusal(T + 1300)]
    record.update(restarts=3, second_service=True)
    return record


def good_agent(run):
    record = waiting(base(run, 2, fault=T + 10), T + 700)
    record["agent"] = [[T, "sign"], [T + 12, "list"]]
    if run == "agent-other":
        record["agent"] += [[T + 12, "sign"], [T + 660, "sign"]]
    return record


def good_one_sign_in():
    record = base("one-sign-in", fault=T + 10, signed_in=T + 20)
    for one in record["states"].values():
        one += [[T + 10, "needs_you/sign_in"], [T + 21, "connected"]]
    record["server"]["logins"].append(taken(T + 18, "password"))
    return record


def good_flapping():
    record = base("flapping", 1, fault=T, fault_over=T + 600)
    record["places"] = [[T + 10 * n, 1] for n in range(60)]
    record.update(killed=9, dials=[bridge(T + 60 * n) for n in range(9)])
    return record


def good_soak():
    record = base("soak")
    # The service is a new one from T + 20 on, and starts at half the size.
    record.update(share_up=0.985, odd_log_lines=[], faults=[[T + 5, T + 6, "cut"], [T + 19, T + 20, "service"]],
                  resources={name: [[T + n, value if n >= 20 else value / 2] for n in range(80)]
                             for name, value in (("memory_mb", 90), ("files", 60), ("ssh", 3))})
    return record


def good_closing():
    record = returns("server-closing", T + 20, 25)
    for one in record["states"].values():
        one[1] = [T + 11, "reconnecting/closed_early"]
    return record


GOOD = {
    "drop": lambda: returns("drop", T + 40, 20), "drop-cut": lambda: returns("drop-cut", T + 40, 20),
    "long-outage": good_long_outage, "frozen-server": lambda: returns("frozen-server", T + 190, 20),
    "frozen-workspace": lambda: returns("frozen-workspace", T + 1810, 200, count=1),
    "silent-login": good_silent, "jump-key": lambda: returns("jump-key", T + 40, 20),
    "jump-password": good_jump_password, "upgrade": good_upgrade,
    "sleep": lambda: returns("sleep", T + 310, 8), "server-restart": lambda: returns("server-restart", T + 60, 30),
    "server-closing": good_closing,
    "service-restart": lambda: returns("service-restart", T + 12, 4), "disconnected": good_disconnected,
    "sign-in-needed": good_sign_in, "agent-listed": lambda: good_agent("agent-listed"),
    "agent-other": lambda: good_agent("agent-other"), "one-sign-in": good_one_sign_in,
    "flapping": good_flapping, "soak": good_soak,
}


def late(extra):
    def spoil(record):
        for one in record["states"].values():
            one[-1][0] = record["marks"]["back"] + judge.LIMITS[record["run"]] + extra
    return spoil


def never(record):
    for one in record["states"].values():
        one.pop()


def one_of_three(record):
    record["states"]["c"].pop()


def drops_again(record):
    record["states"]["a"].append([record["states"]["a"][-1][0] + 3, "reconnecting/unreachable"])


def put(path, value):
    def spoil(record):
        where = record
        for key in path[:-1]:
            where = where[key]
        where[path[-1]] = value
    return spoil


def more(path, *items):
    def spoil(record):
        where = record
        for key in path:
            where = where[key]
        where.extend(items)
    return spoil


def slow_list(record):
    record["list_ms"][50][1] = 80.0


def busy_computer(record):
    for n in range(40, 70):
        record["list_ms"][n][1] = record["control_ms"][n][1] = 80.0


def link_lies(record):
    """The service says connected all along, and only the dial log shows that the link came back late."""
    late_by = record["marks"]["back"] + judge.LIMITS[record["run"]] + 5
    for one in record["states"].values():
        del one[1:]
    record["dials"] = [bridge(late_by, one["id"]) for one in record["connections"]]


def only_says_so(record):
    """The service says connected all along, dials nothing, and the workspace cannot be reached."""
    fault_missed(record)
    for proof in record["proof"].values():
        proof["ok"] = False


def fault_missed(record):
    for one in record["states"].values():
        del one[1:]
    record["dials"] = []


COMES_BACK = [(link_lies, "connected again"), (fault_missed, "lost its link"), (only_says_so, "connected again"),(late(1), "connected again"), (never, "connected again"), (one_of_three, "connected again"),
              (drops_again, "connected again"), (put(["proof", "a", "ok"], False), "answers"),
              (put(["proof", "a", "dials"], 1), "answers"), (put(["asked"], "password:"), "nothing asked")]
ONE_BACK = [case for case in COMES_BACK if case[0] is not one_of_three]
AWAY = [case for case in COMES_BACK if case[0] is not fault_missed] + [
    (more(["probes"], [T + 20, True]), "out of reach"), (lambda r: r.update(probes=[]), "out of reach")]
SPOILED = {
    "drop": AWAY, "drop-cut": COMES_BACK, "jump-key": COMES_BACK, "sleep": COMES_BACK,
    "server-restart": COMES_BACK, "service-restart": COMES_BACK, "frozen-workspace": ONE_BACK,
    "server-closing": COMES_BACK + [
        (lambda r: [one[1].__setitem__(1, "reconnecting/network") for one in r["states"].values()], "closed before")],
    "long-outage": COMES_BACK + [
        (lambda r: r.update(dials=r["dials"][:9]), "no gap over 6 minutes"),
        (lambda r: r.update(dials=[]), "no gap over 6 minutes"),
        (lambda r: r.update(ssh_counts=[[T, 3], [T + 100, 0]]), "no gap over 6 minutes"),
        (lambda r: r.update(dials=r["dials"][:1], ssh_counts=[[T, 3], [T + 5409, 0]]), "no gap over 6 minutes"),
        (lambda r: r["states"]["b"][1].__setitem__(1, "retrying/closed_early"), "could not be reached")],
    "frozen-server": AWAY + [
        (slow_list, "under 50 ms"), (busy_computer, "under 50 ms"),
        (lambda r: r.update(list_ms=[]), "under 50 ms"), (put(["missed"], 30), "answered throughout")],
    "silent-login": [
        (more(["dials"], bridge(T + 1300)), "dials while"), (lambda r: r["dials"].pop(1), "dials while"),
        (lambda r: r["dials"][1].__setitem__(0, T + 300), "10 minutes apart"),
        (lambda r: r["states"]["a"].__setitem__(2, [T + 700, "reconnecting/not_answering"]), "waits for the person"),
        (lambda r: r["states"]["a"].pop(), "connected again"), (put(["asked"], "x"), "nothing asked")],
    "jump-password": [
        (more(["jump", "logins"], refusal(T + 20)), "refused sign-ins"),
        (lambda r: r["jump"].update(logins=[]), "refused sign-ins"),
        (more(["states", "b"], [T + 20, "reconnecting/unreachable"]), "waits for the person"),
        (more(["dials"], bridge(T + 300, "c")), "no dial after"), (put(["asked"], "password:"), "nothing asked")],
    "upgrade": [
        (more(["dials"], bridge(T + 60)), "dials"), (lambda r: r.update(dials=[]), "dials"),
        (more(["states", "a"], [T + 60, "reconnecting/unreachable"]), "ended membership")],
    "disconnected": [
        (more(["dials"], bridge(T + 30, "a")), "after Disconnect"),
        (more(["states", "a"], [T + 30, "connected"]), "stays off"),
        (lambda r: r["states"]["b"].pop(), "came back by itself"),
        (lambda r: r["dials"].pop(), "came back by itself"),
        (lambda r: r["events_sent"].clear(), "events sent")],
    "sign-in-needed": [
        (lambda r: r["states"]["a"].insert(-1, [T + 600, "reconnecting"]), "waits for the person"),
        (lambda r: r["marks"].pop("handed_over"), "says so to the end"),
        (more(["states", "b"], [T + 700, "reconnecting"]), "says so to the end"),
        (more(["server", "logins"], refusal(T + 60)), "first 20 minutes"),
        (more(["server", "logins"], refusal(T + 2600)), "in all"),
        (lambda r: r["server"].update(logins=[taken(T - 5)]), "first 20 minutes"),
        (put(["server", "bans"], [1, 1, 5]), "not banned"), (put(["server", "bans"], None), "not banned"),
        (put(["server", "penalties", "dropped"], 2), "not penalised"),
        (put(["asked"], "password:"), "nothing asked"), (put(["second_service"], False), "restarted and doubled"),
        (more(["states", "a"], [T + 60, "reconnecting/unreachable"]), "waits for the person")],
    "agent-listed": [
        (lambda r: [one.pop() for one in r["states"].values()], "lost its link"),
        (more(["agent"], [T + 12, "sign"]), "never asked"),
        (more(["states", "a"], [T + 800, "reconnecting/unreachable"]), "waits for the person")],
    "agent-other": [
        (more(["agent"], [T + 1300, "sign"]), "is asked"),
        (lambda r: r.update(agent=[[T, "sign"]]), "is asked"),
        (lambda r: r["agent"][-1].__setitem__(0, T + 60), "10 minutes apart")],
    "one-sign-in": [
        (more(["server", "logins"], taken(T + 19)), "logins in"),
        (lambda r: r["states"]["b"].pop(), "connected again"), (lambda r: r["marks"].pop("signed_in"), "sign-in worked")],
    "flapping": [
        (more(["places"], [T + 500, 8]), "places used"), (lambda r: r.update(places=[]), "places used"),
        (lambda r: r.update(dials=[bridge(T + 10 * n) for n in range(60)]), "dials in"),
        (lambda r: r.update(dials=[]), "dials in"), (put(["killed"], 0), "bridges were killed")],
    "soak": [
        (put(["share_up"], 0.97), "connected while"), (put(["share_up"], None), "connected while"),
        (lambda r: [point.__setitem__(1, 90 + 6 * n) for n, point in enumerate(r["resources"]["memory_mb"])], "memory"),
        (lambda r: [point.__setitem__(1, 60 + 3 * n) for n, point in enumerate(r["resources"]["files"])], "files"),
        (lambda r: [point.__setitem__(1, 3 + n) for n, point in enumerate(r["resources"]["ssh"])], "ssh"),
        (lambda r: r["resources"].update(ssh=[]), "ssh"),
        (more(["odd_log_lines"], "ERROR something"), "log line")],
}


def speed(run, **numbers):
    return {"run": run, "error": None, **numbers}


def good_requests():
    same = {name: [1.0 + n / 50 for n in range(100)] for name in ("connections", "sidebar", "first_token")}
    return speed("requests", quiet=copy.deepcopy(same), hanging=copy.deepcopy(same),
                 still_hanging_at_the_end=[[5.0, 10, 10]] * 4)


SPEED = {
    "service-start": (lambda: speed("service-start", none_ms=[200 + n for n in range(20)],
                                    ten_ms=[205 + n for n in range(20)]),
                      [(lambda r: r.update(ten_ms=[211 + n for n in range(20)]), "cost the start"),
                       (lambda r: r.update(ten_ms=r["ten_ms"][:5]), "samples")]),
    "requests": (good_requests, [
        (lambda r: r["hanging"].update(sidebar=[1.0] * 90 + [40.0] * 10), "sidebar"),
        (lambda r: r["hanging"].update(first_token=[30.0] * 100), "first_token"),
        (lambda r: r["hanging"].update(connections=[1.0] * 5), "connections"),
        (put(["still_hanging_at_the_end"], [[5.0, 0, 0]]), "hanging throughout")]),
    "frozen-read": (lambda: speed("frozen-read", read_s=[4.1] * 20, frozen=[5] * 4), [
        (put(["frozen", 1], 0), "were frozen"),
        (more(["read_s"], 4.6), "longest wait"), (put(["read_s"], []), "longest wait")]),
    "idle": (lambda: speed("idle", up=["connected"] * 5, bytes_per_s=300.0, core_percent=0.1), [
        (put(["up", 2], "disconnected"), "stayed connected"), (put(["bytes_per_s"], 2000.0), "traffic")]),
    "offline": (lambda: speed("offline", core_percent=0.1, most_ssh=12, dials=[T + n // 4 * 10 + n % 4 / 2 for n in range(40)]), [
        (put(["dials"], []), "kept trying"),
        (put(["core_percent"], 0.3), "processor time"), (put(["most_ssh"], 13), "any moment"),
        (more(["dials"], T + 31), "younger")]),
}


class Speed(unittest.TestCase):
    def test_good_passes_and_each_spoiled_one_fails(self):
        self.assertEqual(set(SPEED), set(judge.MEASURES))
        self.assertEqual(set(SPEED), set(measure.MEASURES))
        for name, (make, cases) in SPEED.items():
            with self.subTest(name):
                checks = judge.judge(make())
                self.assertTrue(judge.passed(checks), [check for check in checks if not check["ok"]])
            for number, (spoil, named) in enumerate(cases):
                with self.subTest(name, case=number):
                    record = make()
                    spoil(record)
                    failed = [check["check"] for check in judge.judge(record) if not check["ok"]]
                    self.assertTrue(any(named in check for check in failed), failed)

    def test_idle_time_is_held_against_the_older_version(self):
        make = SPEED["idle"][0]
        self.assertTrue(judge.passed(judge.judge(make() | {"core_percent": 0.29}, make())))
        self.assertFalse(judge.passed(judge.judge(make() | {"core_percent": 0.31}, make())))


class Judge(unittest.TestCase):
    def test_every_run_has_a_rule_a_way_to_break_it_and_cases_here(self):
        for table in (judge.RULES, runs.BREAKS, GOOD, SPOILED):
            self.assertEqual(set(table), set(runs.RUNS))

    def test_a_good_record_passes(self):
        for run, make in GOOD.items():
            with self.subTest(run):
                checks = judge.judge(make())
                self.assertTrue(judge.passed(checks), [check for check in checks if not check["ok"]])

    def test_a_spoiled_record_fails_on_the_check_that_names_the_fault(self):
        for run, cases in SPOILED.items():
            for number, (spoil, named) in enumerate(cases):
                with self.subTest(run, case=number, named=named):
                    record = GOOD[run]()
                    spoil(record)
                    failed = [check["check"] for check in judge.judge(record) if not check["ok"]]
                    self.assertTrue(any(named in check for check in failed), failed)

    def test_a_run_that_broke_off_or_saw_nothing_never_passes(self):
        for run, make in GOOD.items():
            for spoil in (put(["error"], "RuntimeError"), lambda r: r["server"]["logins"].clear(),
                          lambda r: r["states"].clear(),
                          lambda r: r["connections"].clear()):
                record = make()
                spoil(record)
                with self.subTest(run):
                    self.assertFalse(judge.passed(judge.judge(record)))

    def test_a_1_96_0_service_is_read_by_its_error_code(self):
        self.assertTrue(judge.waits_for_person("disconnected/crew_ssh_auth_required"))
        self.assertFalse(judge.waits_for_person("reconnecting/crew_ssh_auth_required"))
        self.assertFalse(judge.waits_for_person("disconnected"))
        self.assertTrue(judge.is_ended("disconnected/crew_membership_ended"))

    def test_what_was_seen_a_while_ago_is_not_what_is_now(self):
        """On a very busy computer the watch can hang for 20 s, and a run must not end meanwhile."""
        watch = service.Watch(None)
        self.assertIsNone(watch.now("a"))
        watch.note([{"id": "a", "link": {"state": "connected"}}], time.time() - 1)
        self.assertEqual(watch.now("a"), "connected")
        watch.note([{"id": "a", "link": {"state": "connected"}}], time.time() - 5)
        self.assertIsNone(watch.now("a"))

    def test_a_record_names_the_programs_that_ran(self):
        with tempfile.TemporaryDirectory() as folder:
            Path(folder, "biorouterd").write_bytes(b"one build")
            options = SimpleNamespace(scale=1.0, broken=None, image="debian13", label="now", samples=None,
                                      bin=Path(folder), broker=None)
            for record in (runs.Context("drop", folder, options).record, measure.Bench("idle", folder, options).record):
                self.assertEqual(record["programs"], {
                    "biorouter": None, "biorouter-crew": None,
                    "biorouterd": "35b5c9836731bd31e75d30f3186350b17b62adf380da9d852d822b741f05922a"})

    def test_a_run_started_in_the_background_can_be_stopped(self):
        """A shell lets what it starts with `&` ignore an interrupt."""
        run = subprocess.Popen(
            [sys.executable, "-c", "import crewsc, time; crewsc.heed_stop(); print(1, flush=True); time.sleep(20)"],
            cwd=Path(__file__).parent, stdout=subprocess.PIPE, stderr=subprocess.PIPE,
            preexec_fn=lambda: signal.signal(signal.SIGINT, signal.SIG_IGN))
        run.stdout.readline()
        run.terminate()
        self.assertIn(b"KeyboardInterrupt", run.communicate(timeout=60)[1])

    def test_a_spoiled_run_counts_only_when_it_failed_for_its_own_reason(self):
        record = GOOD["jump-key"]() | {"broken": "stays-down"}
        never(record)
        record["checks"] = judge.judge(record)
        self.assertTrue(runs.caught(record))
        for other in (GOOD["jump-key"](), GOOD["jump-key"]() | {"error": "RuntimeError: no server"}):
            other["checks"] = judge.judge(other)
            self.assertFalse(runs.caught(other))

    def test_the_check_a_spoiled_run_must_fail_on_exists(self):
        for run, (_, named) in runs.BREAKS.items():
            self.assertTrue(any(named in check["check"] for check in judge.judge(GOOD[run]())), run)

    def test_judging_changes_nothing(self):
        for run, make in GOOD.items():
            record = make()
            before = copy.deepcopy(record)
            judge.judge(record)
            self.assertEqual(record, before, run)


class Log(unittest.TestCase):
    """The reader of the server's log, on lines copied from the two images."""

    def test_both_servers(self):
        new = ("2026-12-23T02:54:07.227166+00:00 h sshd-session[686]: Connection from 172.19.0.1 port 56062 on 1 port 22\n"
               "2026-12-23T02:54:07.314275+00:00 h sshd-session[686]: Accepted publickey for alice from 172.19.0.1 port 56062 ssh2\n"
               "2026-12-23T02:54:11.491073+00:00 h sshd-session[719]: Connection from 172.19.0.1 port 55470 on 1 port 22\n"
               "2026-12-23T02:54:11.575754+00:00 h sshd-session[719]: Connection closed by authenticating user alice 172.19.0.1 port 55470 [preauth]\n")
        for text in (new, new.replace("sshd-session", "sshd")):
            first, second = lab.parse_auth_log(text)
            self.assertEqual((first["accepted"], first["refused"], first["user"]), ("publickey", False, "alice"))
            self.assertEqual((second["accepted"], second["refused"], second["user"]), (None, True, "alice"))

    def test_a_connection_that_never_named_a_user_is_not_a_refused_sign_in(self):
        text = ("2026-12-23T02:54:11.491073+00:00 h sshd[7]: Connection from 172.19.0.1 port 5 on 1 port 22\n"
                "2026-12-23T02:54:11.575754+00:00 h sshd[7]: Connection closed by 172.19.0.1 port 5 [preauth]\n")
        self.assertEqual([one["refused"] for one in lab.parse_auth_log(text)], [False])


if __name__ == "__main__":
    unittest.main()
