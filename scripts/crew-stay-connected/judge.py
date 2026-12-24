"""Pass or fail, worked out from a run's record alone.

Nothing here looks at a container or a service, so an old record can be judged again and the tests can
feed it broken ones (test_judge.py). Each rule is one line of the table in the design: a name, whether
it held, what was seen and what was wanted.

A record holds: `connections` [{id, workspace, name}], `states` {id: [[time, state], ...]} at each
change, `dials` [[time, kind, workspace], ...], `server` and `jump` {logins, bans, penalties},
`marks` {name: time}, `proof` {id: {ok, ms, dials}}, `asked` (text on the terminal), `list_ms`,
`control_ms`, `places` [[time, bridges], ...], `ended_at`, and what a run adds.
"""

from statistics import median

LIMITS = {"drop": 60, "drop-cut": 60, "long-outage": 360, "frozen-server": 60, "frozen-workspace": 360,
          "jump-key": 60, "sleep": 20, "server-restart": 45, "server-closing": 45, "service-restart": 10, "one-sign-in": 30,
          "back-to-normal": 60}
TEN_MINUTES, TWENTY_MINUTES = 600, 1200
#: A clock or a log line may be this much off from what the service meant.
SLACK = 2.0


def percentile(values, share):
    ordered = sorted(values)
    return ordered[min(len(ordered) - 1, int(round(share * (len(ordered) - 1))))]


# ---- what a state means --------------------------------------------------------------------------


def is_up(state):
    return bool(state) and state.split("/")[0] == "connected"


def waits_for_person(state):
    """The service has stopped trying and says that a person is needed. An older service has no such
    state: there, a sign-in, key or host key error with nothing trying is the same thing."""
    word, _, reason = (state or "").partition("/")
    return word == "needs_you" or (word == "disconnected" and reason in (
        "crew_ssh_auth_required", "crew_ssh_key_refused", "crew_ssh_host_key_unknown",
        "crew_ssh_host_key_changed", "crew_workspace_identity_mismatch"))


def is_ended(state):
    word, _, reason = (state or "").partition("/")
    return word == "ended" or reason in ("crew_membership_ended", "crew_workspace_deleted")


# ---- reading a record ------------------------------------------------------------------------------


def last_state(record, connection, before=None):
    seen = [state for when, state in record["states"].get(connection, []) if before is None or when <= before]
    return seen[-1] if seen else None


def up_from(record, connection, after, until=None):
    """When, at or after `after`, the connection was up and stayed up to the end. None if it was not."""
    since = None
    for when, state in record["states"].get(connection, []):
        if until is not None and when > until:
            break
        since = (when if since is None else since) if is_up(state) else None
    return None if since is None else max(since, after)


def bridge_dials(record, after=0.0, before=float("inf"), workspace=None):
    return [when for when, kind, one in record["dials"]
            if kind == "bridge" and after <= when <= before and workspace in (None, one)]


def link_from(record, one, after, until=None):
    """When, at or after `after`, a link that lasted was there. An older service goes on saying
    "connected" while its link is dead and being dialled again, so a dial counts from the moment the
    server took it, whatever the state said. One whose workspace then gave no signed answer never
    came back, however long the state said so."""
    if until is None and not (record["proof"].get(one["id"]) or {}).get("ok"):
        return None
    at = up_from(record, one["id"], after, until)
    dials = bridge_dials(record, after, until or record.get("ended_at") or float("inf"), one["workspace"])
    if at is None or not dials:
        return at
    taken = [login["at"] for login in record["server"]["logins"] if login["accepted"] and login["at"] >= dials[-1] - 0.5]
    return max(at, dials[-1], taken[0] if taken else 0)


def lost(record, one, since):
    """Whether the fault took this link away: it was dialled again, or was seen not connected."""
    return bool(bridge_dials(record, since, workspace=one["workspace"])) or any(
        when >= since and not is_up(state) for when, state in record["states"].get(one["id"], []))


def refused(record, where, after=0.0):
    return [one["at"] for one in record[where]["logins"] if one["refused"] and one["at"] >= after]


def gaps(times):
    return [later - earlier for earlier, later in zip(times, times[1:])]


# ---- the checks --------------------------------------------------------------------------------------


class Checks(list):
    def add(self, name, ok, got, want):
        self.append({"check": name, "ok": bool(ok), "got": got, "want": want})


def back_within(checks, record, since, limit, connections=None, until=None):
    for one in connections or record["connections"]:
        at = link_from(record, one, since, until)
        took = None if at is None else round(at - since, 1)
        checks.add(f"{one['name']} connected again", took is not None and took <= limit,
                   "never" if took is None else f"{took} s", f"within {limit} s")


def works(checks, record, connections=None):
    """"Connected" is only believed when the workspace then answers a signed read with no new dial."""
    for one in connections or record["connections"]:
        proof = record["proof"].get(one["id"]) or {}
        checks.add(f"{one['name']} answers", proof.get("ok") and not proof.get("dials"),
                   "no answer" if not proof.get("ok") else f"{proof['ms']} ms, {proof['dials']} new dials",
                   "a signed read, over the link that was there")


def never_asked(checks, record):
    checks.add("nothing asked on the terminal", record["asked"] == "", f"{len(record['asked'])} characters", "0")


def all_wait(checks, record, at=None):
    for one in record["connections"]:
        state = last_state(record, one["id"], at)
        checks.add(f"{one['name']} waits for the person", waits_for_person(state), state, "needs_you")


def list_is_quick(checks, record):
    """Under 50 ms throughout. A sample whose neighbour, a request that does nothing, was itself slow
    says that the computer was busy, not the list. Those are set aside, and there may be few of them."""
    control = record["control_ms"]
    slow, busy = [], 0
    for index, (when, took) in enumerate(record["list_ms"]):
        near = [ms for at, ms in control[max(0, index - 2):index + 2] if abs(at - when) < 2]
        if took >= 50:
            if near and max(near) >= 25:
                busy += 1
            else:
                slow.append(took)
    total = len(record["list_ms"])
    times = [ms for _, ms in record["list_ms"]] or [0]
    checks.add("the list answers under 50 ms", total >= 20 and not slow and busy <= total * 0.05,
               f"{total} asked, median {median(times)} ms, 95th {percentile(times, .95)} ms, "
               f"largest {max(times)} ms; {len(slow)} over, {busy} while the computer was busy", "none over")
    checks.add("the service answered throughout", record["missed"] <= 1, f"{record['missed']} missed", "0")


def fault_was_real(checks, record, run):
    """A run whose fault never reached the link proves nothing, however well it ends."""
    marks = record["marks"]
    if run in ("drop", "frozen-server"):  # a link may live through these: then the server must have been away
        tried = [ok for when, ok in record["probes"] if marks["down"] <= when <= marks["back"]]
        checks.add("the server was out of reach", tried and not any(tried),
                   f"{sum(tried)} of {len(tried)} tries reached it", "tried, and none did")
        return
    links_lost(checks, record, marks.get("down", marks["back"]))


def links_lost(checks, record, since):
    for one in record["connections"]:
        checks.add(f"{one['name']} lost its link", lost(record, one, since), lost(record, one, since), True)


def _comes_back(run):
    def rule(record):
        checks = Checks()
        fault_was_real(checks, record, run)
        back_within(checks, record, record["marks"]["back"], LIMITS[run])
        works(checks, record)
        never_asked(checks, record)
        return checks
    return rule


def _long_outage(record):
    checks = _comes_back("long-outage")(record)
    # From the first dial after the loss to the return, no quiet stretch over 6 minutes.
    start, back = record["marks"]["down"], record["marks"]["back"]
    # A server that answers and closes the connection is another fault, tried every 10 minutes.
    saw = {str(last_state(record, one["id"], back)) for one in record["connections"]}
    checks.add("the server could not be reached", all(one.endswith("/network") for one in saw),
               ", ".join(sorted(saw)), "network, for each")
    tried = bridge_dials(record, start, back)
    # ssh itself needs up to 2 minutes to see that a silent link is gone. A try to a silent server
    # takes 30 s, and the quiet begins when its ssh is gone; one that hangs hides no gap.
    began = [when for when in tried if when > start + 150]
    gone = [at for at, running in record["ssh_counts"] if not running]
    ended = [next((at for at in gone if when < at <= when + 46), when) for when in began]
    stretches = [later - earlier for earlier, later in zip([start + 150, *ended], [*began, back])]
    checks.add("no gap over 6 minutes", tried and max(stretches) <= 360 + SLACK,
               f"{len(tried)} dials, longest gap {round(max(stretches))} s", "at most 360 s")
    return checks


def _server_closing(record):
    checks = _comes_back("server-closing")(record)
    saw = {str(state) for one in record["states"].values() for _, state in one}
    checks.add("a connection was closed before the sign-in", any(one.endswith("/closed_early") for one in saw),
               ", ".join(sorted(saw)), "closed_early among them")
    return checks


def _frozen_server(record):
    checks = _comes_back("frozen-server")(record)
    list_is_quick(checks, record)
    return checks


def _silent(record):
    checks = Checks()
    marks = record["marks"]
    links_lost(checks, record, marks["silent"])
    tried = bridge_dials(record, marks["silent"], marks["answering"])
    apart = gaps(tried)
    checks.add("dials while the login is silent", len(tried) == 2, len(tried), 2)
    checks.add("at least 10 minutes apart", bool(apart) and min(apart) >= TEN_MINUTES - SLACK,
               [round(gap) for gap in apart], "at least 600 s")
    all_wait(checks, record, marks["answering"])
    back_within(checks, record, marks["answering"], LIMITS["back-to-normal"], until=marks["cut"])
    back_within(checks, record, marks["cut"], LIMITS["back-to-normal"])
    works(checks, record)
    never_asked(checks, record)
    return checks


def _jump_password(record):
    checks = Checks()
    fault = record["marks"]["fault"]
    links_lost(checks, record, fault)
    lines = refused(record, "jump", fault)
    checks.add("refused sign-ins at the jump host", len(lines) == 1, len(lines), 1)
    all_wait(checks, record)
    never_asked(checks, record)
    if lines:
        later = bridge_dials(record, lines[0] + 60)
        checks.add("no dial after the refusal", not later, len(later), 0)
    return checks


def _upgrade(record):
    checks = Checks()
    one = record["connections"][0]
    state = last_state(record, one["id"])
    checks.add("the ended membership is seen", is_ended(state), state, "ended")
    tried = bridge_dials(record, record["marks"]["back"])
    checks.add("dials", len(tried) == 1, len(tried), 1)
    never_asked(checks, record)
    return checks


def _disconnected(record):
    checks = Checks()
    off, *others = record["connections"]
    tried = bridge_dials(record, record["marks"]["disconnected"], workspace=off["workspace"])
    checks.add(f"dials to {off['name']} after Disconnect", not tried, len(tried), 0)
    checks.add(f"{off['name']} stays off", not is_up(last_state(record, off["id"])),
               last_state(record, off["id"]), "off")
    # Without this, a service that never dials anything would pass.
    for one in others:
        state = last_state(record, one["id"])
        dialled = bridge_dials(record, record["marks"]["back"], workspace=one["workspace"])
        checks.add(f"{one['name']} came back by itself", is_up(state) and dialled, f"{state}, {len(dialled)} dials",
                   "connected, over a dial of the new service")
    checks.add("events sent", len(record["events_sent"]) >= 7, len(record["events_sent"]), "all 7")
    never_asked(checks, record)
    return checks


def _sign_in_needed(record):
    checks = Checks()
    fault = record["marks"]["fault"]
    links_lost(checks, record, fault)
    lines = refused(record, "server", fault)
    early = [when for when in lines if when < fault + TWENTY_MINUTES - SLACK]
    checks.add("refused sign-ins in the first 20 minutes", len(early) == 1, len(early), 1)
    checks.add("refused sign-ins in all", 1 <= len(lines) <= 2, len(lines), "1 or 2")
    apart = gaps(lines)
    checks.add("at least 20 minutes apart", all(gap >= TWENTY_MINUTES * 0.8 - SLACK for gap in apart),
               [round(gap) for gap in apart], "at least 20 min, less jitter")
    bans = record["server"]["bans"]
    if bans is not None or record.get("image") != "ubuntu2204":  # that image has no fail2ban
        checks.add("not banned", bans is not None and bans[1] == 0, bans, "0 bans, with fail2ban running")
    cut = record["server"]["penalties"]
    checks.add("source not penalised", cut["dropped"] == 0 and cut["active"] == 0, cut, "no penalty in force")
    over = record["marks"].get("handed_over")
    all_wait(checks, record, over)
    for one in record["connections"]:
        # Of two services one keeps the connections. In the other a wanted one reads off (DESIGN.md 2.8).
        state = last_state(record, one["id"])
        checks.add(f"{one['name']} says so to the end", over and (state == "off" or waits_for_person(state)),
                   state, "needs_you, or off in the service that no longer keeps it")
    never_asked(checks, record)
    checks.add("the service was restarted and doubled", record["restarts"] >= 2 and record["second_service"],
               [record["restarts"], record["second_service"]], "2 restarts, 1 second service")
    return checks


def _agent(listed):
    def rule(record):
        checks = Checks()
        links_lost(checks, record, record["marks"]["fault"])
        asked = [when for when, what in record["agent"] if what == "sign" and when >= record["marks"]["fault"]]
        if listed:
            checks.add("the known agent is never asked", not asked, len(asked), 0)
        else:
            checks.add("the unknown agent is asked", 1 <= len(asked) <= 2, len(asked), "1 or 2")
            checks.add("at least 10 minutes apart",
                       all(gap >= TEN_MINUTES - SLACK for gap in gaps(asked)),
                       [round(gap) for gap in gaps(asked)], "at least 600 s")
        all_wait(checks, record)
        never_asked(checks, record)
        return checks
    return rule


def _one_sign_in(record):
    checks = Checks()
    signed_in = record["marks"].get("signed_in")
    checks.add("the sign-in worked", signed_in is not None, bool(signed_in), True)
    if signed_in is not None:
        back_within(checks, record, signed_in, LIMITS["one-sign-in"])
        works(checks, record)
    taken = [one for one in record["server"]["logins"]
             if one["accepted"] and one["at"] >= record["marks"]["fault"]]
    checks.add("logins in the server's log", len(taken) == 1, len(taken), 1)
    return checks


def _flapping(record):
    checks = Checks()
    marks = record["marks"]
    most = max((count for _, count in record["places"]), default=0)
    checks.add("places used at the workspace", record["places"] and most < 8, most, "under 8")
    tried = bridge_dials(record, marks["fault"], marks["fault_over"])
    # 20 s, 1, 3 and 5 minutes are the timer's own; with jitter that is at most 6 in 10 minutes.
    checks.add("dials in 10 minutes", 1 <= len(tried) <= 10, len(tried), "at most 6 by the timer and 4 by events")
    checks.add("bridges were killed", record["killed"] >= 1, record["killed"], "at least 1")
    never_asked(checks, record)
    return checks


def _soak(record):
    checks = Checks()
    share = record["share_up"]
    checks.add("connected while reachable", share is not None and share > 0.97, share, "over 0.97")
    # A new service starts at its own size, so growth is looked for inside the life of each one.
    begins = [0.0] + [until for _, until, fault in record["faults"] if fault == "service"] + [float("inf")]
    for name, most in (("memory_mb", 1.25), ("files", 1.25), ("ssh", 1.0)):
        lives, longest = [], 0
        for since, until in zip(begins, begins[1:]):
            series = [value for at, value in record["resources"][name] if since <= at < until]
            third = len(series) // 3
            if third < 3:
                continue
            # The first third is the service settling in; growth is the last third against the middle one.
            before, after = median(series[third:2 * third]), median(series[-third:])
            longest = max(longest, len(series))
            lives.append((after - before * most, before, after))
        over, before, after = max(lives, default=(None, None, None))
        checks.add(f"no growth in {name}", lives and over <= 1,
                   f"{before} then {after}; {longest} samples in the longest life", f"at most {most} times")
    checks.add("no unexplained log line", not record["odd_log_lines"], record["odd_log_lines"][:3], "none")
    never_asked(checks, record)
    return checks


RULES = {
    "drop": _comes_back("drop"),
    "drop-cut": _comes_back("drop-cut"),
    "long-outage": _long_outage,
    "frozen-server": _frozen_server,
    "frozen-workspace": _comes_back("frozen-workspace"),
    "silent-login": _silent,
    "jump-key": _comes_back("jump-key"),
    "jump-password": _jump_password,
    "upgrade": _upgrade,
    "sleep": _comes_back("sleep"),
    "server-restart": _comes_back("server-restart"),
    "server-closing": _server_closing,
    "service-restart": _comes_back("service-restart"),
    "disconnected": _disconnected,
    "sign-in-needed": _sign_in_needed,
    "agent-listed": _agent(True),
    "agent-other": _agent(False),
    "one-sign-in": _one_sign_in,
    "flapping": _flapping,
    "soak": _soak,
}


# ---- the speed measurements -------------------------------------------------------------------------


def _service_start(record, _):
    checks = Checks()
    none, ten = record["none_ms"], record["ten_ms"]
    checks.add("samples", min(len(none), len(ten)) >= 20, min(len(none), len(ten)), "20 of each")
    more = round(median(ten) - median(none), 1)
    checks.add("10 workspaces cost the start", more <= 10,
               f"{more} ms (medians {median(none)} and {median(ten)}, 95th {percentile(none, .95)} and "
               f"{percentile(ten, .95)})", "at most 10 ms")
    return checks


def _requests(record, _):
    checks = Checks()
    checks.add("dials were hanging throughout", record["still_hanging_at_the_end"] and all(
        ssh > 0 for _, _, ssh in record["still_hanging_at_the_end"]), record["still_hanging_at_the_end"],
        "ssh running at the end of each round")
    for name in ("connections", "sidebar", "first_token"):
        quiet, hanging = record["quiet"][name], record["hanging"][name]
        more = round(percentile(hanging, .95) - percentile(quiet, .95), 1)
        checks.add(f"{name}, 95th", len(hanging) >= 100 and more <= 10,
                   f"{more} ms more ({percentile(quiet, .95)} then {percentile(hanging, .95)}; medians "
                   f"{median(quiet)} and {median(hanging)}; {len(hanging)} samples)", "at most 10 ms more, 100 samples")
    return checks


def _frozen_read(record, _):
    checks = Checks()
    took = record["read_s"]
    checks.add("the bridges were frozen", record["frozen"] and min(record["frozen"]) == 5, record["frozen"],
               "5 stopped at each read")
    checks.add("the longest wait", took and max(took) <= 4.5,
               f"{max(took, default=None)} s (median {median(took) if took else None}, {len(took)} reads)", "4.5 s")
    return checks


def _idle(record, against):
    checks = Checks()
    checks.add("all 5 stayed connected", record["up"] == ["connected"] * 5, record["up"], "5 connected")
    checks.add("traffic", record["bytes_per_s"] < 1024, f"{record['bytes_per_s']} bytes/s", "under 1 KB/s")
    if against:
        more = round(record["core_percent"] - against["core_percent"], 3)
        checks.add("processor time", more < 0.2, f"{more} % of a core more ({against['core_percent']} then "
                   f"{record['core_percent']})", "under 0.2 % more")
    else:
        checks.add("processor time", True, f"{record['core_percent']} % of a core", "noted, to compare with later")
    return checks


def _offline(record, _):
    checks = Checks()
    # A service that tries nothing costs nothing. The gaps make 4 tries for each server in 10 minutes.
    dials = record["dials"]
    checks.add("it kept trying the 10 servers", len(dials) >= 30, f"{len(dials)} dials", "at least 30")
    checks.add("processor time", record["core_percent"] < 0.3, f"{record['core_percent']} % of a core", "under 0.3 %")
    checks.add("ssh at any moment", record["most_ssh"] <= 12, record["most_ssh"], "at most 12")
    # By the time each ssh wrote down when it began. A busy computer may write that a little late.
    young = max((sum(1 for one in dials if when - 9.5 < one <= when) for when in dials), default=0)
    checks.add("ssh younger than 10 s", young <= 4, young, "at most 4")
    return checks


MEASURES = {"service-start": _service_start, "requests": _requests, "frozen-read": _frozen_read, "idle": _idle,
            "offline": _offline}


def judge(record, against=None):
    """The checks of one run. A run that broke off, or a watch that saw nothing, never passes."""
    checks = Checks()
    checks.add("the run finished", not record.get("error"), record.get("error") or "yes", "yes")
    if record.get("error"):
        return checks
    if record["run"] in MEASURES:
        checks.extend(MEASURES[record["run"]](record, against))
        return checks
    checks.add("the watch saw every connection",
               record["connections"] and all(record["states"].get(one["id"]) for one in record["connections"]),
               len(record["states"]), len(record["connections"]))
    # Every run signs in while it sets up. Without those lines the log was not read, and a count of
    # refused sign-ins in it would be 0 for the wrong reason.
    seen = sum(1 for one in record["server"]["logins"] if one["accepted"])
    checks.add("the server's log was read", seen > 0, f"{seen} sign-ins in it", "some")
    if not passed(checks):
        return checks
    checks.extend(RULES[record["run"]](record))
    return checks


def passed(checks):
    return bool(checks) and all(check["ok"] for check in checks)
