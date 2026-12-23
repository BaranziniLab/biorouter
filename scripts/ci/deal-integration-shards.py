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

# Seconds each binary took on ubuntu-latest in run 51072592747 (2026-12-22), the
# first since the regex engine, the vault's key derivation and the JavaScript
# interpreter are compiled optimised for tests. Earlier runs timed other builds.
# acp_told_to_end and cut_off_turn_daemon came after it: run 51334695980
# (2026-12-23) timed them.
SECONDS = {
    "dictation_routes": 92,
    "crew_tools_signin": 47,
    "quota_contract": 42,
    "vega_dry_run": 37,
    "dictate_cli": 36,
    "plot_cases": 33,
    "delete_contract": 30,
    "privacy_guard_wiring": 29,
    "non_interactive": 27,
    "hooks_agent_loop_tests": 21,
    "dictation_history_routes": 19,
    "dictation_history_readers": 17,
    "server_test": 17,
    "dictation_keyed": 16,
    "dictation_no_user_key": 16,
    "crew_tools_hostkey": 15,
    "crew_tools_vault": 15,
    "no_console_window_census": 15,
    "models_tools": 14,
    "crew_tools_actions": 13,
    "crew_tools_more": 12,
    "icon_cli": 12,
    "dictation_cli": 11,
    "first_request_budget_subagent": 10,
    "acp_told_to_end": 8,
    "dictation_terminal_frontends": 8,
    "broker_contract": 7,
    "nested_shell_cancellation": 7,
    "output_recovery_agent_loop": 7,
    "settings_watcher": 7,
    "cut_off_turn_daemon": 2,
}
# The other 309 binaries of the first run took 285 seconds between them.
DEFAULT = 1
# Building and linking one more test binary: shard 1, whose bin targets step
# has built everything else by then, spent about 160 seconds on 113 of them in
# the three runs before that one, and 125 on 114 in it.
LINK = 1.4
# What each of the three shards spends besides those two: the mean over runs
# 49938921771 (2026-12-17), 50907936622 (2026-12-21), 50944550290 and
# 51072592747 (both 2026-12-22). Shard 1 has the bin targets, Ollama and sandbox
# steps. Shards 2 and 3 compile the workspace inside the offline step instead,
# and shard 3 then builds and drives the served interface. So shard 1's own
# steps are no reason to give it less: the other two pay for the same compile.
# A mean, because runners differ more than shards do: in the last of those runs
# the same Cargo command took 9.7 minutes in one job and 12.2 in another.
STARTS = (360, 370, 455)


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
