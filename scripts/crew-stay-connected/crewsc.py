#!/usr/bin/env python3
"""Crew stays connected: live runs against a real SSH server with a real Crew workspace server.

    crewsc.py list                       the runs, their limits and how long each takes
    crewsc.py run drop [--image ...]     one run: a PASS or FAIL line and a JSON record
    crewsc.py run drop --break           the same run spoiled on purpose; it must say FAIL
    crewsc.py all [NAME...] --jobs 4     the whole table but the soak
    crewsc.py judge RECORD.json          judge an old record again
    crewsc.py measure NAME               the speed measurements (measure.py)
    crewsc.py clean                      remove what a run that was killed left behind

Needs macOS or Linux with Docker, an OpenSSH client, and a folder with `biorouter` and `biorouterd`
(`--bin`, by default the installed app's). `--broker` names a folder with another `biorouter-crew`
and its manifest.json. Everything is named crew-sc-*, uses throwaway keys and a throwaway profile, and
goes away at the end. `--scale 0.1` shortens faults, never a limit.
"""

import argparse
import json
import os
import signal
import subprocess
import sys
import time
from pathlib import Path

import judge
import lab
import measure
import runs
from service import APP_BIN, _is_biorouterd

DEFAULT_OUT = Path(os.environ.get("CREW_SC_OUT", Path.home() / "crew-sc"))
LENGTH = {"drop": "2 min", "drop-cut": "1 to 2 min", "long-outage": "90 to 97 min", "frozen-server": "4 min",
          "frozen-workspace": "30 to 37 min", "silent-login": "31 min", "jump-key": "1 min",
          "jump-password": "11 min", "upgrade": "4 min", "sleep": "6 min", "server-restart": "2 min",
          "server-closing": "1 min", "service-restart": "1 min", "disconnected": "3 min", "sign-in-needed": "46 min",
          "agent-listed": "26 min", "agent-other": "26 min", "one-sign-in": "1 min", "flapping": "11 min",
          "soak": "8 h"}


def report(record, path=None):
    """Print a verdict. True for a pass, and for a spoiled run that was caught."""
    word = "PASS" if record["passed"] else "FAIL"
    print(f"{word} {record['run']} ({record['label']}, {record['image']}"
          f"{', scale ' + str(record['scale']) if record['scale'] != 1 else ''}"
          f"{', broken on purpose: ' + record['broken'] if record['broken'] else ''})")
    for check in record["checks"]:
        print(f"  {'ok  ' if check['ok'] else 'FAIL'} {check['check']}: {check['got']} (want {check['want']})")
    if path:
        print(f"  record: {path}")
    if not record["broken"]:
        return record["passed"]
    good = runs.caught(record)
    print("CAUGHT: it failed on the check it was spoiled for" if good else
          "NOT CAUGHT: it did not fail on the check it was spoiled for")
    return good


def short_name(run):
    """Short enough for the service's socket path, and different for each run going on."""
    letters = "".join(word[0] for word in run.split("-"))
    return f"{letters}{os.getpid() % 46656:x}"


def do_run(options):
    out = Path(options.out).resolve()
    (out / "records").mkdir(parents=True, exist_ok=True)
    options.broken = runs.BREAKS[options.run][0] if options.broken else None
    folder = out / "p" / short_name(options.run)
    if len(str(folder / "a/state/daemon/daemon.sock")) > 103:
        sys.exit(f"--out {out} is too long: the service's socket path must fit in 103 bytes")
    record = runs.execute(options.run, folder, options)
    stamp = time.strftime("%m%d-%H%M%S", time.localtime(record["started_at"]))
    path = out / "records" / (f"{options.label}-{options.run}{'-broken' if options.broken else ''}"
                              f"-{options.image}-{stamp}.json")
    path.write_text(json.dumps(record, indent=1) + "\n")
    return 0 if report(record, path) else 1


def do_measure(options):
    out = Path(options.out).resolve()
    (out / "records").mkdir(parents=True, exist_ok=True)
    record = measure.execute(options.name, out / "p" / f"m{short_name(options.name)}", options)
    against = json.loads(options.against.read_text()) if options.against else None
    record["checks"] = judge.judge(record, against)
    record["passed"] = judge.passed(record["checks"])
    stamp = time.strftime("%m%d-%H%M%S", time.localtime(record["started_at"]))
    path = out / "records" / f"{options.label}-{options.name}-{stamp}.json"
    path.write_text(json.dumps(record, indent=1) + "\n")
    return 0 if report(record, path) else 1


def do_all(options):
    """Every run of the table but the soak, or the named ones, a few at a time, each as its own process."""
    out = Path(options.out).resolve()
    (out / "logs").mkdir(parents=True, exist_ok=True)
    for image in {options.image}:
        lab.build(image)
    # The longest first, so that the short ones fill in beside them.
    def minutes(name):
        return -float(LENGTH[name].split()[0]) * (60 if LENGTH[name].endswith(" h") else 1)
    waiting = sorted(options.runs or [name for name in runs.RUNS if name != "soak"], key=minutes)
    passed_on = [part for flag, value in (("--image", options.image), ("--bin", options.bin),
                 ("--old-bin", options.old_bin), ("--broker", options.broker), ("--label", options.label),
                 ("--scale", options.scale)) if value for part in (flag, str(value))]
    passed_on += ["--break"] if options.broken else []
    going, done = {}, {}
    try:
        while waiting or going:
            while waiting and len(going) < options.jobs:
                name = waiting.pop(0)
                log = out / "logs" / f"{options.label}-{name}{'-broken' if options.broken else ''}-{options.image}.log"
                with open(log, "w") as text:
                    going[name] = (subprocess.Popen([sys.executable, __file__, "--out", str(out), "run", name,
                                                     *passed_on], stdout=text, stderr=subprocess.STDOUT), log)
                time.sleep(3)
            time.sleep(1)
            for name, (process, log) in list(going.items()):
                if process.poll() is not None:
                    del going[name]
                    done[name] = process.returncode
                    said = [line for line in log.read_text().splitlines() if line.startswith(("PASS", "FAIL", "CAUGHT", "NOT C"))]
                    print(" / ".join(said) if said else f"BROKE {name}: see {log}", flush=True)
    except KeyboardInterrupt:
        for process, _ in going.values():
            process.terminate()
        for process, _ in going.values():
            process.wait()
        raise
    good = sum(1 for code in done.values() if code == 0)
    print(f"{good} of {len(done)} as {'they must be (caught)' if options.broken else 'wanted'}")
    return 0 if good == len(done) else 1


def do_judge(options):
    worst = 0
    for name in options.records:
        record = json.loads(Path(name).read_text())
        record["checks"] = judge.judge(record)
        record["passed"] = judge.passed(record["checks"])
        worst = max(worst, 0 if report(record, name) else 1)
        if options.write:
            Path(name).write_text(json.dumps(record, indent=1) + "\n")
    return worst


def do_clean(options):
    """Only what carries this harness's name: its containers and networks, and the services whose
    record is in one of its own profiles."""
    boxes = [name for name in lab.docker("ps", "-a", "--format", "{{.Names}}").split()
             if name.startswith(lab.PREFIX)]
    nets = [name for name in lab.docker("network", "ls", "--format", "{{.Name}}").split()
            if name.startswith(lab.PREFIX)]
    for box in boxes:
        lab.docker("rm", "-f", box, check=False)
    for net in nets:
        lab.docker("network", "rm", net, check=False)
    stopped = 0
    for record in Path(options.out).resolve().glob("p/*/*/state/daemon/runtime.json"):
        pid = json.loads(record.read_text()).get("pid")
        if pid and _is_biorouterd(pid):
            os.kill(pid, signal.SIGTERM)
            stopped += 1
    if options.images:
        for image in lab.IMAGES:
            lab.docker("rmi", lab.PREFIX + image, check=False)
    print(f"removed {len(boxes)} containers and {len(nets)} networks, stopped {stopped} services")
    return 0


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--out", default=DEFAULT_OUT, help="where profiles and records go (short path)")
    commands = parser.add_subparsers(dest="command", required=True)
    commands.add_parser("list")
    one = commands.add_parser("run")
    one.add_argument("run", choices=sorted(runs.RUNS))
    one.add_argument("--quick", type=float, metavar="SECONDS",
                     help="soak only: this long, a fault every 1 to 2 min")
    one.add_argument("--keep", action="store_true", help="leave the containers and the profile")
    several = commands.add_parser("all")
    several.add_argument("runs", nargs="*", metavar="NAME", help="only these")
    several.add_argument("--jobs", type=int, default=4, help="how many at a time")
    speed = commands.add_parser("measure")
    speed.add_argument("name", choices=sorted(measure.MEASURES))
    speed.add_argument("--samples", type=int, help="20 unless given, 100 for requests")
    speed.add_argument("--against", type=Path, help="a record of the older version, made on this computer")
    speed.add_argument("--keep", action="store_true", help="leave the profile")
    for each in (one, several, speed):
        each.add_argument("--image", choices=sorted(lab.IMAGES), default="debian13")
        each.add_argument("--bin", type=Path, default=APP_BIN, help="folder with biorouter and biorouterd")
        each.add_argument("--old-bin", type=Path, help="the older version, for `upgrade`")
        each.add_argument("--broker", type=Path, help="folder with biorouter-crew and its manifest.json")
        each.add_argument("--label", default="now", help="a word for the records, such as before or after")
        each.add_argument("--scale", type=float, default=1.0)
        each.add_argument("--break", dest="broken", action="store_true", help="spoil the run; it must fail")
    again = commands.add_parser("judge")
    again.add_argument("records", nargs="+")
    again.add_argument("--write", action="store_true", help="save the new verdict in the record")
    clean = commands.add_parser("clean")
    clean.add_argument("--images", action="store_true", help="also the two images")
    options = parser.parse_args()
    if options.command == "list":
        for name in runs.RUNS:
            limit = judge.LIMITS.get(name)
            print(f"{name:17} {LENGTH[name]:13} {f'within {limit} s' if limit else 'counts':14} --break {runs.BREAKS[name][0]}")
        return 0
    return {"run": do_run, "all": do_all, "measure": do_measure, "judge": do_judge, "clean": do_clean}[options.command](options)


def heed_stop():
    """A run that is told to stop still cleans up after itself."""
    # Also one started with `&` by a script, whose shell lets it ignore an interrupt.
    signal.signal(signal.SIGINT, signal.default_int_handler)
    signal.signal(signal.SIGTERM, lambda *_: signal.raise_signal(signal.SIGINT))


if __name__ == "__main__":
    heed_stop()
    sys.exit(main())
