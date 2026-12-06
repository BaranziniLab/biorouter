#!/usr/bin/env python3
"""Self-test for resource-guard.py: every purge rule must delete what it should AND keep what it
must, on a synthetic tree of fake cargo targets in a temporary folder.

It never touches real caches: the guard runs with --skip-download-caches, its own lock and log,
and roots limited to the temporary folder. Helper processes (a lock holder, an open-file holder,
a "running test") are started here and stopped here by pid.

The --docker checks run the guard against a fake `docker` on PATH that keeps build cache records
in a JSON file, prints them the way Docker 29.5.3 does (`docker system df -v --format '{{json .}}'`,
measured 2026-12-06) and records every argv. PATH never holds a real docker during those runs.
A fake `ps` comes first on PATH too: the guard's process list (`ps -axww -o command=`) is the one
each check writes, so a real docker build on the machine cannot change the result. Every other ps
call goes to the real ps.

usage: python3 -I test-resource-guard.py [--keep]    (--keep leaves the temp folder for a look)
"""
import fcntl
import importlib.util
import json
import os
import shlex
import shutil
import subprocess
import sys
import tempfile
import time

HERE = os.path.dirname(os.path.abspath(__file__))
GUARD = os.path.join(HERE, "resource-guard.py")
H = 3600
GB = 1000 ** 3
# System folders only: no /usr/local/bin or /opt/homebrew/bin, where a real docker lives.
SYSTEM_PATH = "/usr/bin:/bin:/usr/sbin:/sbin"

# The fake docker. State: {"daemon": "up"|"down", "filter_works": bool, "df_fails": bool,
# "records": [{"id", "bytes", "age_h", "in_use", "shared"}]}. Prune semantics follow BuildKit:
# a record a build holds is never removed, and without -a a record shared with an image stays.
FAKE_DOCKER = r'''
import json, os, sys, time
state_path, calls_path = os.environ["FAKE_DOCKER_STATE"], os.environ["FAKE_DOCKER_CALLS"]
args = sys.argv[1:]
with open(calls_path, "a") as f:
    f.write(json.dumps(args) + "\n")
with open(state_path) as f:
    st = json.load(f)
now = time.time()

def human(n, digits):
    units = ["B", "kB", "MB", "GB", "TB"]
    i, v = 0, float(n)
    while v >= 1000 and i < len(units) - 1:
        v, i = v / 1000, i + 1
    return ("%%.%dg%%s" % digits) % (v, units[i])

def gotime(t):
    return time.strftime("%Y-%m-%d %H:%M:%S", time.gmtime(t)) + ".123456789 +0000 UTC"

def prune(keep):
    gone = [r for r in st["records"] if not r["in_use"] and not keep(r)]
    st["records"] = [r for r in st["records"] if r not in gone]
    with open(state_path, "w") as f:
        json.dump(st, f)
    print("ID\tRECLAIMABLE\tSIZE\tLAST ACCESSED")
    for r in gone:
        print("%s\ttrue\t%s\t%d hours ago" % (r["id"], human(r["bytes"], 4), r["age_h"]))
    print("Total:\t%s" % human(sum(r["bytes"] for r in gone), 4))

if st.get("daemon") == "down":
    sys.stderr.write("Cannot connect to the Docker daemon. Is the docker daemon running?\n")
    sys.exit(1)
if args[:1] == ["info"]:
    print("29.5.3")
elif args[:2] == ["system", "df"]:
    if st.get("df_fails"):
        sys.stderr.write("Error response from daemon: a disk usage operation is already running\n")
        sys.exit(1)
    if "-v" in args:
        print(json.dumps({"Images": [], "Containers": [], "Volumes": [], "BuildCache": [{
            "CacheType": "regular", "CreatedAt": gotime(now - r["age_h"] * 3600),
            "CreatedSince": "%d hours ago" % r["age_h"], "Description": "", "ID": r["id"],
            "InUse": "true" if r["in_use"] else "false", "LastUsedAt": gotime(now - r["age_h"] * 3600),
            "LastUsedSince": "%d hours ago" % r["age_h"], "Parent": "",
            "Shared": "true" if r["shared"] else "false", "Size": human(r["bytes"], 3),
            "UsageCount": "1"} for r in st["records"]]}))
    else:
        private = sum(r["bytes"] for r in st["records"] if not r["in_use"] and not r["shared"])
        total = sum(r["bytes"] for r in st["records"])
        print(json.dumps({"Active": "0", "Reclaimable": human(private, 4), "Size": human(total, 4),
                          "TotalCount": str(len(st["records"])), "Type": "Build Cache"}))
elif args == ["image", "prune", "-f"]:
    print("Total reclaimed space: 0B")
elif args == ["builder", "prune", "-a", "-f", "--filter", "until=168h"]:
    if st.get("filter_works"):
        prune(lambda r: r["age_h"] < 168)
    else:
        prune(lambda r: True)  # the containerd image store: the filter matches nothing
elif args == ["builder", "prune", "-f"]:
    prune(lambda r: r["shared"])
else:
    sys.stderr.write("fake docker: unexpected command\n")
    sys.exit(2)
'''


# The fake ps. `ps -axww -o command=` (the guard's command_lines) prints the file named by
# FAKE_PS_COMMANDS, or fails when that file does not exist; any other call runs the real ps.
FAKE_PS = '''#!/bin/sh
if [ "$*" = "-axww -o command=" ]; then
    [ -f "$FAKE_PS_COMMANDS" ] || {{ echo "fake ps: no process list" >&2; exit 1; }}
    exec {cat} "$FAKE_PS_COMMANDS"
fi
exec {ps} "$@"
'''

# The process list every docker check sees unless it says otherwise. None of these runs a docker
# build, though each names "build" or "bake" somewhere: a word handed to a container, a path, a
# flag of another program. The old any-word match counted four of them as builds.
PROCESSES = [
    "/sbin/launchd",
    "/usr/local/bin/docker run --rm img make build",
    "docker exec web make build",
    "/usr/local/bin/docker logs -f build",
    "/usr/local/bin/docker compose exec web npm run build",
    "/opt/build/bin/tool --docker bake",
    "/usr/bin/python3 -I resource-guard.py --once --purge --docker",
]

# docker_build_running, line by line: (command line, runs a build).
BUILD_LINES = [
    ("docker build -t img .", True),
    ("/usr/local/bin/docker buildx build --platform linux/amd64 .", True),
    ("docker buildx bake", True),
    ("docker --context remote build .", True),
    ("docker -H tcp://h:2375 --log-level=debug buildx --builder b bake all", True),
    ("docker -D build .", True),
    ("docker compose -f a.yml -p proj build web", True),
    ("docker image build .", True),
    ("docker builder build .", True),
    ("/usr/local/lib/docker/cli-plugins/docker-buildx buildx build .", True),
    ("docker-compose -f a.yml build", True),
    ("/usr/bin/buildctl build --frontend dockerfile.v0", True),
    ("docker run --rm img make build", False),
    ("docker exec web make build", False),
    ("docker logs -f build", False),
    ("docker -D run x build", False),
    ("docker compose exec web npm run build", False),
    ("docker compose run --rm web bake", False),
    ("docker builder prune -f", False),
    ("docker image ls build", False),
    ("/opt/build/bin/tool --docker build", False),
    ("python3 -I resource-guard.py --docker", False),
    ("", False),
]


def rec(rid, gb, age_h, in_use=False, shared=False):
    return {"id": rid, "bytes": int(gb * GB), "age_h": age_h, "in_use": in_use, "shared": shared}


def fake_ps(root):
    """A temp folder holding the fake `ps`; returns the folder."""
    real_ps, cat = shutil.which("ps", path=SYSTEM_PATH), shutil.which("cat", path=SYSTEM_PATH)
    assert real_ps and cat, f"no ps or cat on {SYSTEM_PATH}"
    bin_dir = os.path.join(root, "fakeps")
    os.makedirs(bin_dir)
    wrapper = os.path.join(bin_dir, "ps")
    with open(wrapper, "w") as f:
        f.write(FAKE_PS.format(cat=shlex.quote(cat), ps=shlex.quote(real_ps)))
    os.chmod(wrapper, 0o755)
    return bin_dir


def load_guard():
    """resource-guard.py as a module, without writing a __pycache__ beside it."""
    spec = importlib.util.spec_from_file_location("resource_guard", GUARD)
    module = importlib.util.module_from_spec(spec)
    saved, sys.dont_write_bytecode = sys.dont_write_bytecode, True
    try:
        spec.loader.exec_module(module)
    finally:
        sys.dont_write_bytecode = saved
    return module


def fake_docker(root):
    """A temp folder holding a `docker` that runs FAKE_DOCKER; returns the folder."""
    bin_dir = os.path.join(root, "fakebin")
    os.makedirs(bin_dir)
    impl = os.path.join(root, "fake_docker.py")
    with open(impl, "w") as f:
        f.write(FAKE_DOCKER)
    wrapper = os.path.join(bin_dir, "docker")
    with open(wrapper, "w") as f:
        f.write(f"#!/bin/sh\nexec {shlex.quote(sys.executable)} -I {shlex.quote(impl)} \"$@\"\n")
    os.chmod(wrapper, 0o755)
    return bin_dir


def touch(path, age_s=0, data=b"x" * 4096, exe=False):
    os.makedirs(os.path.dirname(path), exist_ok=True)
    with open(path, "wb") as f:
        f.write(data)
    if exe:
        os.chmod(path, 0o755)
    t = time.time() - age_s
    os.utime(path, (t, t))


def age_dir(path, age_s):
    t = time.time() - age_s
    os.utime(path, (t, t))


def checkout(root, name, full_clone=False):
    wt = os.path.join(root, name)
    os.makedirs(wt)
    if full_clone:
        os.makedirs(os.path.join(wt, ".git"))
    else:
        touch(os.path.join(wt, ".git"), data=b"gitdir: elsewhere\n")
    touch(os.path.join(wt, "Cargo.toml"), data=b"[workspace]\n")
    target = os.path.join(wt, "target")
    touch(os.path.join(target, "CACHEDIR.TAG"), data=b"Signature: 8a477f597d28d172789f06886806bc55\n")
    touch(os.path.join(target, "debug", ".cargo-lock"), data=b"")
    return os.path.join(target, "debug")


def build_tree(root):
    p = {}
    # A: idle worktree, mixed ages.
    a = checkout(root, "wtA")
    p["a_old_o"] = f"{a}/deps/old-1.rcgu.o";          touch(p["a_old_o"], 2 * H)
    p["a_new_o"] = f"{a}/deps/new-1.rcgu.o";          touch(p["a_new_o"])
    p["a_old_exe"] = f"{a}/deps/test_old-aaaa";       touch(p["a_old_exe"], 4 * H, exe=True)
    p["a_new_exe"] = f"{a}/deps/test_new-bbbb";       touch(p["a_new_exe"], exe=True)
    p["a_run_exe"] = f"{a}/deps/test_running-cccc";   touch(p["a_run_exe"], 4 * H, exe=True)
    p["a_rlib"] = f"{a}/deps/libfoo-1.rlib";          touch(p["a_rlib"], 10 * H)
    p["a_dep"] = f"{a}/deps/foo-1.d";                 touch(p["a_dep"], 10 * H)
    p["a_linked"] = f"{a}/deps/linked-dddd";          touch(p["a_linked"], 4 * H, exe=True)
    p["a_top"] = f"{a}/linked"
    os.link(p["a_linked"], p["a_top"])
    p["a_fp"] = f"{a}/.fingerprint/foo-1/lib";        touch(p["a_fp"], 10 * H)
    p["a_inc_old"] = f"{a}/incremental/crate_old-1";  touch(f"{p['a_inc_old']}/s-1/x.bin", H)
    age_dir(f"{p['a_inc_old']}/s-1", H); age_dir(p["a_inc_old"], H)
    p["a_inc_work"] = f"{a}/incremental/crate_work-2"; touch(f"{p['a_inc_work']}/s-2-working/x.bin", H)
    age_dir(f"{p['a_inc_work']}/s-2-working", H); age_dir(p["a_inc_work"], H)
    p["a_inc_new"] = f"{a}/incremental/crate_new-3";  touch(f"{p['a_inc_new']}/s-3/x.bin")
    # B: a build holds the cargo lock.
    b = checkout(root, "wtB")
    p["b_lock"] = f"{b}/.cargo-lock"
    p["b_old8_o"] = f"{b}/deps/old8-1.rcgu.o";        touch(p["b_old8_o"], 8 * H)
    p["b_old2_o"] = f"{b}/deps/old2-1.rcgu.o";        touch(p["b_old2_o"], 2 * H)
    p["b_old_exe"] = f"{b}/deps/test_old-eeee";       touch(p["b_old_exe"], 8 * H, exe=True)
    p["b_inc_old"] = f"{b}/incremental/crate_old-1";  touch(f"{p['b_inc_old']}/s-1/x.bin", 2 * H)
    age_dir(f"{p['b_inc_old']}/s-1", 2 * H); age_dir(p["b_inc_old"], 2 * H)
    # C: protected.
    c = checkout(root, "wtC")
    p["c_root"] = os.path.dirname(os.path.dirname(c))
    p["c_old_o"] = f"{c}/deps/old-1.rcgu.o";          touch(p["c_old_o"], 8 * H)
    # D: idle for hours: the whole target goes.
    d = checkout(root, "wtD")
    p["d_target"] = os.path.dirname(d)
    for name in ("libd-1.rlib", "d-1.d", "old-1.rcgu.o"):
        touch(f"{d}/deps/{name}", 3 * H)
    touch(f"{d}/.fingerprint/d-1/lib", 3 * H); age_dir(f"{d}/.fingerprint/d-1", 3 * H)
    # E: idle for hours, but a process holds a file open in it.
    e = checkout(root, "wtE")
    p["e_target"] = os.path.dirname(e)
    p["e_open"] = f"{e}/deps/libe-1.rlib";            touch(p["e_open"], 3 * H)
    touch(f"{e}/.fingerprint/e-1/lib", 3 * H); age_dir(f"{e}/.fingerprint/e-1", 3 * H)
    # F: a full clone (a .git directory), idle for hours: pruned, never retired by default.
    f = checkout(root, "cloneF", full_clone=True)
    p["f_target"] = os.path.dirname(f)
    p["f_rlib"] = f"{f}/deps/libf-1.rlib";            touch(p["f_rlib"], 3 * H)
    p["f_old_o"] = f"{f}/deps/old-1.rcgu.o";          touch(p["f_old_o"], 3 * H)
    # G: a node_modules tree that happens to hold a cargo target: never searched.
    g = os.path.join(root, "pkg", "node_modules", "x", "target", "debug")
    touch(os.path.join(os.path.dirname(g), "CACHEDIR.TAG"))
    touch(os.path.join(g, ".cargo-lock"), data=b"")
    p["g_old_o"] = f"{g}/deps/old-1.rcgu.o";          touch(p["g_old_o"], 8 * H)
    return p


def guard(root, extra, env=None):
    log = os.path.join(root, "guard.jsonl")
    cmd = [sys.executable, "-I", GUARD, "--once", "--root", root, "--volume", root, "--log", log,
           "--lock", os.path.join(root, "guard.lock"), "--skip-download-caches",
           "--t1", "1000000", "--t2", "999999", "--t3", "999998", "--goal-gib", "1000001"] + extra
    r = subprocess.run(cmd, capture_output=True, text=True, timeout=600, env=env)
    return r.returncode, r.stdout + r.stderr, log


FILTERED = ["builder", "prune", "-a", "-f", "--filter", "until=168h"]
PLAIN = ["builder", "prune", "-f"]


def docker_case(root, name, state, extra=(), docker_on_path=True, processes=PROCESSES):
    """Run one --docker purge pass against the fake docker, with `processes` as the process list
    the guard reads (None: that ps call fails). Returns (rc, calls, records, ids left)."""
    d = os.path.join(root, "docker-" + name)
    os.makedirs(os.path.join(d, "root"))
    bin_dir, ps_dir = fake_docker(d), fake_ps(d)
    state_path, calls_path = os.path.join(d, "state.json"), os.path.join(d, "calls.jsonl")
    ps_path = os.path.join(d, "ps.txt")
    with open(state_path, "w") as f:
        json.dump(state, f)
    open(calls_path, "w").close()
    if processes is not None:
        with open(ps_path, "w") as f:
            f.write("".join(line + "\n" for line in processes))
    path = f"{ps_dir}:{bin_dir}:{SYSTEM_PATH}" if docker_on_path else f"{ps_dir}:{SYSTEM_PATH}"
    found = shutil.which("docker", path=path)
    assert found == (os.path.join(bin_dir, "docker") if docker_on_path else None), \
        f"PATH {path} reaches a docker that is not the fake: {found}"
    assert shutil.which("ps", path=path) == os.path.join(ps_dir, "ps"), f"PATH {path} reaches a real ps first"
    env = dict(os.environ, PATH=path, FAKE_DOCKER_STATE=state_path, FAKE_DOCKER_CALLS=calls_path,
               FAKE_PS_COMMANDS=ps_path)
    rc, _, log = guard(os.path.join(d, "root"), ["--purge", "--docker"] + list(extra), env=env)
    calls = [json.loads(l) for l in open(calls_path)]
    records = [json.loads(l) for l in open(log)]
    with open(state_path) as f:
        left = {r["id"] for r in json.load(f)["records"]}
    return rc, calls, records, left


def one(records, rule):
    found = [r for r in records if r.get("rule") == rule]
    return found[0] if len(found) == 1 else {}


def docker_checks(root, check):
    # The build check on its own: subcommand position, not any word on the line.
    rg = load_guard()
    wrong = [line for line, builds in BUILD_LINES if rg.docker_build_running(line + "\n") is not builds]
    check("docker build check: subcommand position, not any word" + (f" (wrong: {wrong})" if wrong else ""),
          not wrong and rg.docker_build_running(None) is None
          and rg.docker_build_running("\n".join(PROCESSES)) is False)

    old, ten_days, recent, month = 30 * 24, 10 * 24, 16, 30 * 24
    containerd = lambda: {"daemon": "up", "filter_works": False, "records": [
        rec("old1", 3, old), rec("old2", 0.9997, ten_days),  # 0.9997 GB prints as "1e+03MB"
        rec("new1", 2, recent), rec("shold", 1, month, shared=True), rec("busy", 0.5, month, in_use=True)]}

    # Classic store: the filtered prune frees the old cache, so the fallback stays off.
    rc, calls, recs, left = docker_case(root, "filter-works", {"daemon": "up", "filter_works": True, "records": [
        rec("old1", 3, old), rec("new1", 2, 48), rec("shold", 1, month, shared=True),
        rec("busy", 0.5, month, in_use=True)]})
    r7 = one(recs, "docker-build-cache-7d")
    check("docker, filter works: filtered prune ran, no fallback", FILTERED in calls and PLAIN not in calls)
    check("docker, filter works: old cache gone, recent and in-use kept", left == {"new1", "busy"})
    check("docker, filter works: freed space and fallback logged",
          r7.get("fallback", "").startswith("not needed: the filtered prune freed")
          and abs(r7.get("freed_gib", 0) - 3 * GB / 1024 ** 3) < 0.02 and rc == 3)

    # Containerd store: the filtered prune frees nothing, 4 GB older than 7 days stays: fallback.
    rc, calls, recs, left = docker_case(root, "containerd", containerd())
    r7, ru = one(recs, "docker-build-cache-7d"), one(recs, "docker-build-cache-unused")
    prunes = [c for c in calls if "prune" in c and "builder" in c]
    check("docker, filter matches nothing: fallback is exactly `docker builder prune -f`, after the filtered one",
          prunes == [FILTERED, PLAIN])
    check("docker, filter matches nothing: shared and in-use records kept, the rest gone", left == {"shold", "busy"})
    check("docker, filter matches nothing: sizes parsed (1e+03MB) and the stale part measured",
          abs(r7.get("stale_before_gib", 0) - 3.9997 * GB / 1024 ** 3) < 0.02
          and abs(r7.get("reclaimable_before_gib", 0) - 5.9997 * GB / 1024 ** 3) < 0.02)
    check("docker, filter matches nothing: which path ran and what it freed is logged",
          r7.get("fallback", "").startswith("ran:") and r7.get("freed_gib") == 0
          and ru.get("rc") == 0 and abs(ru.get("freed_gib", 0) - 5.9997 * GB / 1024 ** 3) < 0.02
          and ru.get("reclaimable_after_gib") == 0)

    # Containerd store with little old cache: under the 1 GiB floor, recent cache is left alone.
    rc, calls, recs, left = docker_case(root, "below-floor", {"daemon": "up", "filter_works": False, "records": [
        rec("old1", 0.3, old), rec("new1", 5, 48)]})
    r7 = one(recs, "docker-build-cache-7d")
    check("docker, below the floor: no fallback, nothing removed",
          FILTERED in calls and PLAIN not in calls and left == {"old1", "new1"}
          and "under the 1 GiB floor" in r7.get("fallback", ""))

    # A docker build runs: the fallback, which also takes recent cache, waits for another pass.
    rc, calls, recs, left = docker_case(root, "build-running", containerd(),
                                        processes=PROCESSES + ["/usr/local/bin/docker buildx build -t img ."])
    r7 = one(recs, "docker-build-cache-7d")
    check("docker, a build is running: no fallback",
          FILTERED in calls and PLAIN not in calls and "new1" in left
          and r7.get("fallback") == "skipped: a docker build is running")

    # ps fails: a build may be running, so the fallback waits too.
    rc, calls, recs, left = docker_case(root, "ps-fails", containerd(), processes=None)
    r7 = one(recs, "docker-build-cache-7d")
    check("docker, ps fails: no fallback",
          FILTERED in calls and PLAIN not in calls and "new1" in left
          and r7.get("fallback") == "skipped: ps failed, so a docker build may be running")

    # Nothing reclaimable: every record is shared with an image. No builder prune at all.
    rc, calls, recs, left = docker_case(root, "nothing", {"daemon": "up", "records": [
        rec("sh1", 2, month, shared=True)]})
    check("docker, nothing reclaimable: no builder prune, one skip line",
          ["image", "prune", "-f"] in calls and not any("builder" in c for c in calls)
          and one(recs, "docker-build-cache").get("event") == "skip")

    # The build cache cannot be measured: the filtered prune still runs, the fallback does not.
    state = containerd()
    state["df_fails"] = True
    rc, calls, recs, left = docker_case(root, "no-measure", state)
    check("docker, no measurement: filtered prune only",
          FILTERED in calls and PLAIN not in calls
          and one(recs, "docker-build-cache-7d").get("fallback", "").startswith("skipped: could not measure"))

    # Dry run: read-only docker commands only.
    rc, calls, recs, left = docker_case(root, "dry-run", containerd(), extra=["--dry-run"])
    check("docker, dry run: no prune command, nothing removed, both commands logged",
          not any("prune" in c for c in calls) and len(left) == 5
          and one(recs, "docker-build-cache-7d").get("fallback_cmd") == "docker builder prune -f")

    # Daemon down, and docker not installed: a skip line, never an error.
    for name, state, on_path in (("daemon-down", {"daemon": "down", "records": []}, True),
                                 ("absent", {"daemon": "up", "records": []}, False)):
        rc, calls, recs, left = docker_case(root, name, state, docker_on_path=on_path)
        check(f"docker, {name}: skipped without an error",
              rc == 3 and not any("prune" in c for c in calls)
              and one(recs, "docker").get("why") == "docker not answering"
              and not any(r.get("event") == "error" for r in recs))


def main():
    keep = "--keep" in sys.argv
    root = os.path.realpath(tempfile.mkdtemp(prefix="resource-guard-test-"))
    helpers = []
    failures = []

    def check(name, cond):
        print(f"{'ok  ' if cond else 'FAIL'} {name}")
        if not cond:
            failures.append(name)

    try:
        p = build_tree(root)
        snapshot = {k: os.path.exists(v) for k, v in p.items()}

        # Helpers, all stopped by pid in the finally block.
        helpers.append(subprocess.Popen(
            [sys.executable, "-I", "-c",
             "import fcntl,os,sys,time; fd=os.open(sys.argv[1], os.O_RDWR); "
             "fcntl.flock(fd, fcntl.LOCK_EX); print('locked', flush=True); time.sleep(300)", p["b_lock"]],
            stdout=subprocess.PIPE, text=True))
        assert helpers[-1].stdout.readline().strip() == "locked"
        # Holds a file open in wtE. The path goes in through the environment, not argv, so only
        # the guard's lsof check (not its command-line check) can see it.
        helpers.append(subprocess.Popen(
            [sys.executable, "-I", "-c",
             "import os,time; f=open(os.environ['HELD']); print('open', flush=True); time.sleep(300)"],
            stdout=subprocess.PIPE, text=True, env=dict(os.environ, HELD=p["e_open"])))
        assert helpers[-1].stdout.readline().strip() == "open"
        # Stands in for a running test binary: its command line names the file. (A plain
        # `sh -c 'sleep 300' sh <path>` execs sleep and drops the path, so it cannot stand in.)
        helpers.append(subprocess.Popen(
            [sys.executable, "-I", "-c", "import time; time.sleep(300)", p["a_run_exe"]]))
        time.sleep(0.5)
        ps = subprocess.run(["ps", "-axww", "-o", "command="], capture_output=True, text=True).stdout
        assert p["a_run_exe"] in ps, "the running-test stand-in does not show its path to ps"

        # 1. Read-only: nothing changes.
        rc, out, _ = guard(root, [])
        check("read-only run alerts on disk (exit 3)", rc == 3 and "ALERT disk" in out)
        check("read-only run deletes nothing", all(os.path.exists(v) == snapshot[k] for k, v in p.items()))

        # 2. Dry run: nothing changes, candidates are logged.
        rc, out, log = guard(root, ["--purge", "--dry-run", "--retire-idle-hours", "1", "--retire-root", root])
        check("dry run deletes nothing", all(os.path.exists(v) == snapshot[k] for k, v in p.items()))
        recs = [json.loads(l) for l in open(log)]
        check("dry run logs would-be purges", any(r.get("event") == "purge" and r.get("dry_run") for r in recs))

        # 3. A second purging guard is refused while the lock is held.
        holder = subprocess.Popen(
            [sys.executable, "-I", "-c",
             "import fcntl,os,sys,time; fd=os.open(sys.argv[1], os.O_RDWR|os.O_CREAT); "
             "fcntl.flock(fd, fcntl.LOCK_EX); print('locked', flush=True); time.sleep(300)",
             os.path.join(root, "guard.lock")], stdout=subprocess.PIPE, text=True)
        helpers.append(holder)
        assert holder.stdout.readline().strip() == "locked"
        rc, out, _ = guard(root, ["--purge"])
        check("second purging guard exits 2", rc == 2 and "another resource guard" in out)
        holder.kill(); holder.wait()

        # 4. Real purge at tier 3 with whole-target retirement.
        rc, out, log = guard(root, ["--purge", "--protect", p["c_root"], "--retire-idle-hours", "1", "--retire-root", root])
        check("purge run still alerts (exit 3)", rc == 3)
        gone = lambda k: not os.path.exists(p[k])
        kept = lambda k: os.path.exists(p[k])
        check("idle: old .o deleted", gone("a_old_o"))
        check("idle: new .o kept", kept("a_new_o"))
        check("idle: old test binary deleted", gone("a_old_exe"))
        check("idle: new test binary kept", kept("a_new_exe"))
        check("idle: running test binary kept", kept("a_run_exe"))
        check("idle: hard-linked binary copy kept", kept("a_linked") and kept("a_top"))
        check("idle: rlib, .d and fingerprint kept", kept("a_rlib") and kept("a_dep") and kept("a_fp"))
        check("idle: idle incremental deleted", gone("a_inc_old"))
        check("idle: -working incremental kept", kept("a_inc_work"))
        check("idle: fresh incremental kept", kept("a_inc_new"))
        check("busy: 8 h single-link .o deleted", gone("b_old8_o"))
        check("busy: 2 h .o kept", kept("b_old2_o"))
        check("busy: test binary kept", kept("b_old_exe"))
        check("busy: incremental kept", kept("b_inc_old"))
        check("protected: untouched", kept("c_old_o"))
        check("idle target retired whole", gone("d_target"))
        check("target with an open file not retired", kept("e_target") and kept("e_open"))
        check("full clone pruned but not retired", kept("f_target") and kept("f_rlib") and gone("f_old_o"))
        check("node_modules never searched", kept("g_old_o"))
        recs = [json.loads(l) for l in open(log)]
        purges = [r for r in recs if r.get("event") == "purge" and not r.get("dry_run")]
        check("every deletion logged with a size", purges and all("single_link_gib" in r for r in purges))
        check("a purge_pass summary was logged", any(r.get("event") == "purge_pass" for r in recs))

        # 5. Fail closed: with lsof unreachable, nothing that needs "no build is using this" goes.
        root2 = os.path.join(root, "failclosed")
        os.makedirs(root2)
        q = build_tree(root2)
        path = "/bin:/usr/bin"
        assert shutil.which("lsof", path=path) is None, "lsof is still reachable; the test cannot fail"
        rc, out, log = guard(root2, ["--purge", "--retire-idle-hours", "1", "--retire-root", root2], env=dict(os.environ, PATH=path))
        kept2 = lambda k: os.path.exists(q[k])
        check("no lsof: idle-only rules skipped", kept2("a_old_exe") and kept2("a_inc_old") and kept2("a_old_o"))
        check("no lsof: no target retired", kept2("d_target"))
        check("no lsof: busy-safe old objects still go", not kept2("b_old8_o"))
        recs = [json.loads(l) for l in open(log)]
        check("no lsof: the skip is logged", any(r.get("event") == "skip" and "lsof" in r.get("why", "") for r in recs))

        # 6. --docker against a fake docker: classic and containerd image stores.
        docker_checks(root, check)
    finally:
        for h in helpers:
            if h.poll() is None:
                h.kill()
                h.wait()
        if keep:
            print(f"left {root}")
        else:
            shutil.rmtree(root, ignore_errors=True)
    print(f"\n{len(failures)} failed" if failures else "\nall checks passed")
    return 1 if failures else 0


if __name__ == "__main__":
    sys.exit(main())
