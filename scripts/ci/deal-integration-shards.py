#!/usr/bin/env python3
"""Deal rust.yml's integration binaries to its shards by how long they take.

    printf '%s\n' NAME... | deal-integration-shards.py SHARD SHARDS

Reads every binary's name and prints the ones this shard runs, sorted. The
slowest goes first and each goes to the shard with the least work so far, so a
slow binary cannot land beside two others because of its name. Dealt by name in
turn, the three shards took 20.4, 20.4 and 14.2 minutes on 2026-12-22.

A binary missing from SECONDS costs DEFAULT, so a new one runs from the day it
lands and nobody has to come here first. Add a line when it takes over 10
seconds. scripts/ci/test-deal-integration-shards.py, in the `guards` job, holds
that every binary is in exactly one shard and that no line here is stale.
"""

import sys

# Seconds spent running each binary on ubuntu-latest: the mean over runs
# 49938921771 (2026-12-17), 50907936622 (2026-12-21) and 50944550290
# (2026-12-22), or over those that recorded it. The six marked "now" were made
# faster on 2026-12-21 and carry an estimate from a Mac beside what they took:
# replace them with the seconds of the first hosted run.
SECONDS = {
    "privacy_guard_wiring": 21,  # now; 153 before
    "dictation_routes": 116,
    "quota_contract": 59,
    "vega_dry_run": 51,  # now; 243 before
    "plot_cases": 48,  # now; 177 before
    "crew_tools_signin": 47,
    "dictate_cli": 38,
    "crew_tools_vault": 36,
    "delete_contract": 30,
    "dictation_cli": 25,  # now; 286 before
    "server_test": 24,
    "non_interactive": 22,
    "dictation_history_readers": 21,
    "hooks_agent_loop_tests": 21,
    "crew_tools_hostkey": 17,
    "dictation_history_routes": 17,
    "dictation_keyed": 16,
    "dictation_no_user_key": 16,
    "dictation_worker": 16,
    "models_tools": 16,
    "crew_tools_actions": 15,
    "no_console_window_census": 14,
    "crew_tools_more": 13,
    "dictation_terminal_frontends": 11,
    "broker_contract": 10,  # now; 91 before
    "knowledge_routes": 5,  # now; 43 before
}
# The other 312 binaries took 310 seconds between them.
DEFAULT = 1
# Building and linking one more test binary: shard 1, whose bin targets step
# has built everything else by then, spends about 160 seconds on 113 of them.
LINK = 1.4
# What each of the three shards spends besides those two, in the same runs.
# Shard 1 has the bin targets, Ollama and sandbox steps (360). Shards 2 and 3
# compile the workspace inside the offline step instead (335 and 273), and
# shard 3 then builds and drives the served interface (162). So shard 1's own
# steps are no reason to give it less: the other two pay for the same compile.
STARTS = (360, 335, 435)


def seconds(name):
    return LINK + SECONDS.get(name, DEFAULT)


def deal(names, shards):
    # On main one job runs them all. A count nobody has measured starts level.
    loads = list(STARTS) if shards == len(STARTS) else [0] * shards
    hands = [[] for _ in range(shards)]
    for name in sorted(names, key=lambda name: (-seconds(name), name)):
        lightest = loads.index(min(loads))
        loads[lightest] += seconds(name)
        hands[lightest].append(name)
    return [sorted(hand) for hand in hands]


def main(args):
    if len(args) != 2 or not all(arg.isdecimal() for arg in args):
        sys.exit("usage: deal-integration-shards.py SHARD SHARDS < names")
    shard, shards = map(int, args)
    if not 1 <= shard <= shards:
        sys.exit(f"there is no shard {shard} of {shards}")
    names = sys.stdin.read().splitlines()
    if len(set(names)) != len(names) or any(name.split() != [name] for name in names):
        sys.exit("expected one distinct binary name on each line")
    hand = deal(names, shards)[shard - 1]
    # Cargo given no `--test` runs every test there is, network ones included.
    if not hand:
        sys.exit(f"shard {shard} of {shards} has nothing to run")
    print("\n".join(hand))


if __name__ == "__main__":
    main(sys.argv[1:])
