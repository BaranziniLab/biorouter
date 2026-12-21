#!/usr/bin/env bash
# Decides whether a pull request changes only the website, and writes
# `website_only=true|false` to GITHUB_OUTPUT. rust.yml's `changes` job runs it,
# and every job there that builds or tests Rust is skipped when it says true.
#
#   scripts/ci/website-only.sh               decide, in CI or replayed (below)
#   scripts/ci/website-only.sh --check       hold the lists below to the Rust sources and
#                                            to the push filters of rust.yml and apps-smoke.yml,
#                                            and hold rust.yml's wiring (an optional ROOT
#                                            after it is for the self test)
#   scripts/ci/website-only.sh --self-test   prove each rule of the decision, of --check and
#                                            of the wiring in throwaway repositories, and
#                                            seed each fault --check must find
#
# The website is the folders listed in WEBSITE below. frontend.yml runs the
# site's own checks on every pull request and none of them is Rust, so a change
# that touches nothing else gains nothing from the Rust jobs but an hour of
# runners.
#
# Runs in the job's checkout of a pull request, which is GitHub's merge commit
# (refs/pull/N/merge) fetched with `fetch-depth: 2`, so HEAD^1 is the base the
# change was merged onto and `git diff HEAD^1 HEAD` is the change itself, as in
# choose-os-suite.sh.
#
# True only when all of these hold:
#   * the event is pull_request. A push to main leaves the website out with its
#     own path filter (`on.push.paths` in rust.yml and apps-smoke.yml), and a
#     schedule or a dispatch runs everything;
#   * the pull request is not labelled ci:full. rust.yml's env sets
#     CI_FULL_SUITE to 'true' on such a pull request, and the label asks for
#     every job;
#   * HEAD^1 resolves and the diff can be read;
#   * the diff lists at least one path. `--no-renames`, so a file moved from
#     crates/ into the website lists its crates/ path as well as its new one;
#   * no path is a symbolic link or a submodule, before or after the change
#     (mode 120000 or 160000 in `git diff --raw`). The two Rust walks of docs/
#     follow a symbolic link through is_dir(), so a link such as
#     docs/website/loop -> .. leads them anywhere, and a submodule's content is
#     not in the diff at all;
#   * every path is inside a website folder, at a folder boundary: a folder
#     whose name only starts like a website folder's is not the website;
#   * no path is one the Rust build or its tests read (RUST_READS). A change to
#     one of those changes what Rust compiles or tests.
#
# Anything else is false, and false runs every Rust job: an answer this script
# cannot reach costs runner time, never coverage. A line of the diff it cannot
# read counts as code. git quotes a path that holds
# a byte outside printable ASCII, a double quote or a backslash (the diff pins
# core.quotePath on, so a local setting cannot change that), and a quoted path
# is in no website folder, so it counts as code too. A space is not quoted.
#
# WEBSITE_ONLY_EVENT, WEBSITE_ONLY_BASE and WEBSITE_ONLY_HEAD replay a decision
# locally (the event defaults to GITHUB_EVENT_NAME, the base to HEAD^1 and the
# head to HEAD), e.g.
#   WEBSITE_ONLY_EVENT=pull_request WEBSITE_ONLY_BASE=X^1 WEBSITE_ONLY_HEAD=X \
#   GITHUB_OUTPUT=/dev/null scripts/ci/website-only.sh
set -euo pipefail

# The website, one folder per line, then what it holds. This is the only place
# the folders are written: the decision, the push filter --check expects, the
# census of Rust sources and the self test's fixtures all read them from here.
WEBSITE='
landing/        biorouter.ucsf.edu, published by deploy-landing.yml
docs/website/   the sources of the docs page: pages/*.html, shell.html, README.md
'

# The website files the Rust build or its tests read, as GitHub path filter
# patterns (`*` matches within one folder, `**/` any number of folders, none
# included), then the reader. Each lies inside a website folder. A change to one
# runs every Rust job, and the push filters of rust.yml and apps-smoke.yml put
# these back, in this order, after leaving the website out. A pattern with
# `**/` is followed there by its form with no folder in that place
# (docs/website/*.md after docs/website/**/*.md): GitHub's docs say `**/`
# matches no folder too, and the second line holds even on another reading.
# --check derives that line (filter_lines), so it is written nowhere by hand.
RUST_READS='
landing/registry.json                          compiled in: crates/biorouter/src/marketplace.rs and marketplace_credits.rs
landing/catalog/baam-archive-digests.json      compiled in: crates/biorouter/src/marketplace.rs
landing/credits.json                           compiled in: crates/biorouter/src/marketplace_credits.rs
landing/scripts/fixtures/baseten-catalog.json  compiled in and read: providers/live_catalog.rs, tests/baseten_live_catalog.rs
landing/scripts/build-provider-catalog.mjs     its bounds are read by a test in providers/live_catalog.rs
landing/marketplace-search.js                  its thresholds are read by tests/catalog_search_mirrors.rs
landing/declarations.json                      compiled in: crates/biorouter-mcp/src/secret_guard/declared.rs
landing/scripts/lib/declarations-cases.json    compiled in by tests: secret_guard/declared/tests.rs, marketplace_declarations/tests.rs
landing/icons.json                             compiled in: crates/biorouter/src/icons/market.rs
landing/scripts/lib/icon-check.mjs             hashed by a test in crates/biorouter/src/icons/tests.rs: the fixtures follow it
docs/website/**/*.md                           read by the two walks of docs/ in RUST_WALKS
'

# Rust code that walks a folder holding website files: the file, the folder it
# walks, the files it reads there (a pattern under the folder), then the test.
# --check fails on a walk this list lacks, on a line whose file no longer walks
# its folder, and unless RUST_READS counts every website file a line reaches.
# It cannot read a walk's filter, only ask that the file spell the pattern's
# extension, so keep the pattern true: a walk that also reads .html says so here.
RUST_WALKS='
crates/biorouter-server/src/routes/reply.rs         docs/  **/*.md  every_link_to_a_serve_decision_names_a_heading_that_exists
crates/biorouter/src/providers/coding_agent/mod.rs  docs/  **/*.md  no_living_doc_names_a_removed_coding_agent_timeout_constant
'

# Strings in Rust sources that look like a website path, or like a walk of a
# folder holding one, but read no website file: the string, the file, then why.
NAMED_NOT_READ='
docs/website/pages/<page>.html  crates/biorouter/src/agents/bug_report/mod.rs       tells the model where a docs page lives
docs/                           crates/biorouter/src/agents/skill_package/tests.rs  a folder inside a test package archive, which it walks, not the docs/ of this repository
docs/                           crates/biorouter/src/security/sensitive_ops.rs       Projects/example/docs under a temporary home in the personal file deletion test
website                         crates/biorouter/src/agents/panel_context.rs        the kind of a side panel tab, not a path
'

# What --check counts as a walk of a folder: a call that lists a folder's files,
# in the same file as a string naming the folder.
WALK_RE='read_dir|[Ww]alk[Dd]ir|walkdir|ignore::Walk|WalkBuilder|include_dir!|glob::|globwalk|jwalk|"ls-files"|"find"'

# Column $2 (the first by default) of the table $1, one value per line.
col() { awk -v n="${2:-1}" 'NF { print $n }' <<<"$1"; }

# The ERE for a GitHub path filter pattern: `**/` matches any number of
# folders (none included), `**` anything, `*` and `?` stay within one folder.
glob_re() {
  local p=$1 re='' c i=0
  while [ "$i" -lt "${#p}" ]; do
    if [ "${p:i:3}" = '**/' ]; then re+='(.*/)?'; i=$((i + 3)); continue; fi
    if [ "${p:i:2}" = '**' ]; then re+='.*'; i=$((i + 2)); continue; fi
    c=${p:i:1}
    case "$c" in
      '*') re+='[^/]*' ;;
      '?') re+='[^/]' ;;
      '.' | '+' | '(' | ')' | '|' | '^' | '$' | '{' | '}' | '[' | ']' | '\') re+="\\$c" ;;
      *) re+=$c ;;
    esac
    i=$((i + 1))
  done
  printf '^%s$' "$re"
}

# The push filter lines for the RUST_READS pattern $1: the pattern, then, when
# it has a `**/`, the pattern with every `**/` matching no folder.
filter_lines() {
  # The pattern sits in a variable, quoted where it is used: bash 3.2 (macOS's
  # /bin/bash) keeps single quotes written inside a double-quoted ${1//...}, so
  # "${1//'**/'/}" replaced nothing there and --check failed where bash 5 passed.
  local z='**/'
  printf '%s\n' "$1"
  [[ "$1" != *"$z"* ]] || printf '%s\n' "${1//"$z"/}"
}

# One path a pattern matches: `**/` as nothing, other wildcards as "probe".
concrete() {
  local s=$1
  s=${s//'**/'/}
  s=${s//'**'/probe}
  s=${s//'*'/probe}
  s=${s//'?'/p}
  printf '%s' "$s"
}

SITE=() READS=() READ_RES=()
while IFS= read -r _v; do SITE+=("$_v"); done < <(col "$WEBSITE")
while IFS= read -r _v; do READS+=("$_v"); READ_RES+=("$(glob_re "$_v")"); done < <(col "$RUST_READS")
unset _v

# Succeeds when $1 lies inside a website folder.
in_website() {
  local w
  for w in "${SITE[@]}"; do
    [[ "$1" == "$w"* ]] && return 0
  done
  return 1
}

# Succeeds when the folder $1 (ending in /) holds a website folder and is not one.
above_website() {
  local w
  for w in "${SITE[@]}"; do
    [[ "$w" == "$1"?* ]] && return 0
  done
  return 1
}

# Prints the end of a nested website folder's path (for a folder a/b/, the b/)
# when $1 is that end or starts with it; fails when it is not.
piece_of() {
  local w rest
  for w in "${SITE[@]}"; do
    rest=${w%/}
    while [[ "$rest" == */* ]]; do
      rest=${rest#*/}
      if [[ "$1" == "$rest" || "$1" == "$rest/"* ]]; then
        printf '%s/' "$rest"
        return 0
      fi
    done
  done
  return 1
}

# Sets HITS to the RUST_READS patterns that match the path $1, and succeeds
# when there is one: the Rust build reads that file.
read_hits() {
  local i
  HITS=()
  for i in "${!READS[@]}"; do
    [[ "$1" =~ ${READ_RES[i]} ]] && HITS+=("${READS[i]}")
  done
  [ "${#HITS[@]}" -gt 0 ]
}
rust_reads() { read_hits "$1"; }

# Website paths that stand for what a walk of the folder $1, reading the
# pattern $2 under it, reaches: files that exist or may come, in every website
# folder the walk covers and a folder below.
walk_probes() {
  local dir=$1 pat=$2 w re tail c
  re=$(glob_re "$dir$pat")
  for w in "${SITE[@]}"; do
    [[ "$w" == "$dir"* || "$dir" == "$w"* ]] || continue
    set -- "$dir$(concrete "$pat")"
    if [[ "$pat" == '**/'* ]]; then
      tail=$(concrete "${pat#'**/'}")
      set -- "$@" "${dir}probe/$tail" "$w$tail" "${w}probe/$tail"
    fi
    for c in "$@"; do
      if in_website "$c" && [[ "$c" =~ $re ]]; then printf '%s\n' "$c"; fi
    done
  done | awk '!seen[$0]++'
}

# A line of `git diff --raw --no-renames`: the old and new modes, the two
# objects, the status, a tab, then the one path (quoted by git when it must be).
RAW_RE=$'^:([0-7]{6}) ([0-7]{6}) [0-9a-f]+ [0-9a-f]+ [A-Z][0-9]*\t(.+)$'

decide_from_diff() {
  local out event base head raw line f modes code=() site=0
  out="${GITHUB_OUTPUT:-/dev/stdout}"
  decide() {
    echo "website_only=$1" >> "$out"
    if [ "$1" = true ]; then
      echo "website only: the Rust jobs are skipped ($2)"
    else
      echo "not website only: the Rust jobs run ($2)"
    fi
    exit 0
  }

  event="${WEBSITE_ONLY_EVENT:-${GITHUB_EVENT_NAME:-}}"
  [ "$event" = pull_request ] || decide false "the event is ${event:-not named}, not pull_request"
  [ "${CI_FULL_SUITE:-false}" != true ] || decide false "the pull request is labelled ci:full"
  base=$(git rev-parse -q --verify "${WEBSITE_ONLY_BASE:-HEAD^1}^{commit}") \
    || decide false "the checkout holds no base commit to diff against"
  head=$(git rev-parse -q --verify "${WEBSITE_ONLY_HEAD:-HEAD}^{commit}") \
    || decide false "the head commit does not resolve"
  raw=$(git -c core.quotePath=true diff --raw --no-renames --no-color "$base" "$head") \
    || decide false "the diff could not be read"
  [ -n "$raw" ] || decide false "the change lists no files"

  while IFS= read -r line; do
    [ -n "$line" ] || continue
    if ! [[ "$line" =~ $RAW_RE ]]; then
      code+=("$line (a line of the diff this script cannot read)")
      continue
    fi
    modes=" ${BASH_REMATCH[1]} ${BASH_REMATCH[2]} "
    f=${BASH_REMATCH[3]}
    if [[ "$modes" == *' 120000 '* ]]; then
      code+=("$f (a symbolic link, before or after the change: a Rust walk of its folder follows it)")
    elif [[ "$modes" == *' 160000 '* ]]; then
      code+=("$f (a submodule, before or after the change: its content is not in the diff)")
    elif in_website "$f"; then
      if rust_reads "$f"; then code+=("$f (the Rust build reads it)"); else site=$((site + 1)); fi
    else
      code+=("$f")
    fi
  done <<<"$raw"

  if [ "${#code[@]}" -gt 0 ]; then
    printf '  %s\n' "${code[@]:0:20}"
    [ "${#code[@]}" -le 20 ] || echo "  and $(( ${#code[@]} - 20 )) more"
    decide false "${#code[@]} changed file(s) are not website only"
  fi
  decide true "all $site changed file(s) are in the website folders: ${SITE[*]}"
}

# Prints, one per line, what is wrong with how the rust.yml at $1 wires the
# `changes` job to the Rust jobs and the gate, each line starting with $2.
# python3's standard library only: PyYAML is not on every runner, so the file
# is read by line, as a workflow in this repository is laid out.
wiring() {
  python3 -I - "$1" "$2" <<'PY'
import re
import sys

PATH, SHOWN = sys.argv[1], sys.argv[2]
CHANGES, GUARDS, GATE = "changes", "guards", "test (ubuntu-latest)"
SCRIPT = "scripts/ci/website-only.sh"
NOT_CANCELLED = ["!", "cancelled()"]
WEBSITE_TEST = ["needs.changes.outputs.website_only", "!=", "'true'"]
ON_PULL_REQUEST = ["github.event_name", "==", "'pull_request'"]
errors = []


def fail(message):
    errors.append(f"{SHOWN}: {message}")


def uncomment(value):
    """The value without a YAML comment (a # after a space, outside quotes)."""
    quote = None
    for i, c in enumerate(value):
        if quote:
            if c == quote:
                quote = None
        elif c in "'\"":
            quote = c
        elif c == "#" and (i == 0 or value[i - 1].isspace()):
            return value[:i].rstrip()
    return value.rstrip()


def expression(value):
    """The expression of an `if:` written on one line, or None."""
    if value is None:
        return None
    v = uncomment(value).strip()
    if v.startswith("${{"):
        return v[3:-2].strip() if v.endswith("}}") else None
    if not v or v[0] in "|>":
        return None
    if v[0] in "'\"" and v[-1:] == v[0]:
        v = v[1:-1]
    return v


def tokens(expr):
    """An expression's tokens; a function call with its arguments is one token."""
    out, i = [], 0
    while i < len(expr):
        c = expr[i]
        if c.isspace():
            i += 1
            continue
        if c == "'":
            j = i + 1
            while True:
                j = expr.find("'", j)
                if j < 0:
                    raise ValueError("an unclosed string")
                if expr[j + 1:j + 2] == "'":
                    j += 2
                    continue
                break
            out.append(expr[i:j + 1])
            i = j + 1
            continue
        if expr[i:i + 2] in ("&&", "||", "==", "!=", "<=", ">="):
            out.append(expr[i:i + 2])
            i += 2
            continue
        if c in "!()<>":
            out.append(c)
            i += 1
            continue
        m = re.match(r"[A-Za-z0-9_][A-Za-z0-9_.*-]*", expr[i:])
        if not m:
            raise ValueError(f"an unexpected {c!r}")
        j = i + m.end()
        if j < len(expr) and expr[j] == "(":
            depth, k, quoted = 0, j, False
            while k < len(expr):
                ch = expr[k]
                if ch == "'":
                    quoted = not quoted
                elif not quoted and ch == "(":
                    depth += 1
                elif not quoted and ch == ")":
                    depth -= 1
                    if depth == 0:
                        break
                k += 1
            if depth:
                raise ValueError("an unclosed call")
            j = k + 1
        out.append(expr[i:j])
        i = j
    return out


def parsed_if(body):
    """The tokens of a job's `if:`, [] when it has none, None when unreadable."""
    i, value = field(body, "if")
    if i is None:
        return []
    expr = expression(value)
    if expr is None:
        return None
    try:
        return tokens(expr)
    except ValueError:
        return None


def conjuncts(toks):
    """The parts joined by a top level &&; the whole when a top level || joins any."""
    parts, cur, depth = [], [], 0
    for t in toks:
        if t == "(":
            depth += 1
        elif t == ")":
            depth -= 1
        if depth == 0 and t == "||":
            return [toks]
        if depth == 0 and t == "&&":
            parts.append(cur)
            cur = []
            continue
        cur.append(t)
    parts.append(cur)
    return parts


UNKNOWN = object()


def truth(v):
    if v is UNKNOWN or isinstance(v, bool):
        return v
    return v != ""


def evaluate(toks, env):
    """True, False or UNKNOWN: GitHub's `if:` with what env names, all else unknown."""
    pos = 0

    def peek():
        return toks[pos] if pos < len(toks) else None

    def take():
        nonlocal pos
        if pos >= len(toks):
            raise ValueError("the expression ends early")
        pos += 1
        return toks[pos - 1]

    def either():
        v = both()
        while peek() == "||":
            take()
            a, b = truth(v), truth(both())
            v = True if True in (a, b) else (UNKNOWN if UNKNOWN in (a, b) else False)
        return v

    def both():
        v = negation()
        while peek() == "&&":
            take()
            a, b = truth(v), truth(negation())
            v = False if False in (a, b) else (UNKNOWN if UNKNOWN in (a, b) else True)
        return v

    def negation():
        if peek() == "!":
            take()
            v = truth(negation())
            return UNKNOWN if v is UNKNOWN else not v
        return comparison()

    def comparison():
        a = atom()
        if peek() in ("==", "!=", "<", ">", "<=", ">="):
            op, b = take(), atom()
            if UNKNOWN in (a, b) or op not in ("==", "!="):
                return UNKNOWN
            same = str(a).lower() == str(b).lower()
            return same if op == "==" else not same
        return a

    def atom():
        t = take()
        if t == "(":
            v = either()
            if take() != ")":
                raise ValueError("an unclosed (")
            return v
        if t.startswith("'"):
            return t[1:-1].replace("''", "'")
        return env.get(t, UNKNOWN)

    v = either()
    if pos != len(toks):
        raise ValueError("more after the expression")
    return truth(v)


# A pull request that is not website only, on a run nobody cancelled.
ON_A_PULL_REQUEST = {
    "github.event_name": "pull_request",
    "needs.changes.outputs.website_only": "false",
    "cancelled()": False,
    "always()": True,
    "success()": True,
    "failure()": False,
    "true": True,
    "false": False,
}


def may_run_on_a_pull_request(body):
    toks = parsed_if(body)
    if not toks:
        return True
    try:
        return evaluate(toks, ON_A_PULL_REQUEST) is not False
    except ValueError:
        return True


def field(body, key):
    pattern = re.compile(r"^    " + re.escape(key) + r":(.*)$")
    for i, raw in enumerate(body):
        m = pattern.match(raw)
        if m:
            return i, m.group(1)
    return None, None


def needs_of(body):
    i, value = field(body, "needs")
    if i is None:
        return []
    value = uncomment(value).strip()
    if value.startswith("["):
        items = value.strip("[]").split(",")
    elif value:
        items = [value]
    else:
        items = []
        for raw in body[i + 1:]:
            if not raw.strip() or raw.lstrip().startswith("#"):
                continue
            m = re.match(r"^      - (.*)$", raw)
            if not m:
                break
            items.append(uncomment(m.group(1)))
    return [x.strip().strip("'\"") for x in items if x.strip()]


def steps_of(body):
    i, _ = field(body, "steps")
    steps = []
    if i is None:
        return steps
    for raw in body[i + 1:]:
        if raw.strip() and not raw.lstrip().startswith("#") and not raw.startswith("     "):
            break
        m = re.match(r"^      - (.*)$", raw)
        if m:
            steps.append(["        " + m.group(1)])
        elif steps:
            steps[-1].append(raw)
    return steps


def scalar(body, key):
    _, value = field(body, key)
    return None if value is None else uncomment(value).strip().strip("'\"")


try:
    with open(PATH, encoding="utf-8") as handle:
        lines = handle.read().splitlines()
except OSError as e:
    print(f"{SHOWN}: cannot be read ({e})")
    sys.exit(0)

# The pull_request trigger, with no path filter: a workflow that never starts
# leaves its required checks pending forever.
top, on_block = None, []
for raw in lines:
    if raw[:1] not in ("", " ", "#"):
        top = uncomment(raw).strip()
        continue
    if top in ("on:", "'on':", '"on":'):
        on_block.append(raw)
trigger = [i for i, raw in enumerate(on_block) if re.match(r"^  pull_request:", raw)]
if not trigger:
    fail("rust.yml must start on every pull request, and on.pull_request is missing")
else:
    first = trigger[0]
    inline = uncomment(on_block[first].split(":", 1)[1]).strip()
    filtered = "paths" in inline
    for raw in on_block[first + 1:]:
        if raw.strip() and not raw.lstrip().startswith("#") and not raw.startswith("   "):
            break
        if re.match(r"^\s+(paths|paths-ignore):", raw):
            filtered = True
    if filtered:
        fail("on.pull_request must have no path filter: a run that never starts leaves the required checks pending forever")

# The jobs, by key, each with the lines under it.
jobs, order, in_jobs, current = {}, [], False, None
for raw in lines:
    if raw[:1] not in ("", " ", "#"):
        in_jobs = uncomment(raw).strip() == "jobs:"
        current = None
        continue
    if not in_jobs:
        continue
    m = re.match(r"^  ([A-Za-z0-9_-]+):\s*(#.*)?$", raw)
    if m:
        current = m.group(1)
        jobs[current] = []
        order.append(current)
    elif current is not None:
        jobs[current].append(raw)

# `changes`: on pull requests only, answering through the script.
if CHANGES not in jobs:
    fail("there is no `changes` job, which decides whether a pull request is website only")
else:
    body = jobs[CHANGES]
    if parsed_if(body) != ON_PULL_REQUEST:
        fail("the `changes` job must run on pull requests only: `if: github.event_name == 'pull_request'`")
    if not any(re.match(r"^      website_only:\s*\$\{\{\s*steps\.decide\.outputs\.website_only\s*\}\}\s*(#.*)?$", raw) for raw in body):
        fail("the `changes` job must output `website_only: ${{ steps.decide.outputs.website_only }}`")
    decide = []
    for step in steps_of(body):
        keys = {}
        for raw in step:
            m = re.match(r"^        ([A-Za-z-]+):(.*)$", raw)
            if m:
                keys[m.group(1)] = uncomment(m.group(2)).strip()
        if keys.get("id") == "decide":
            decide.append(keys)
    if not decide:
        fail("the `changes` job must have a step with `id: decide`: its output is that step's answer")
    elif not any(keys.get("run") in (SCRIPT, "./" + SCRIPT) for keys in decide):
        fail(f"the `changes` job's step `decide` must run {SCRIPT}, and nothing else")

# Every other job but `guards` and the gate builds or tests Rust: it needs
# `changes`, and its `if:` joins !cancelled() and the website test with &&.
gates = [key for key in order if scalar(jobs[key], "name") == GATE]
rust = [key for key in order if key not in (CHANGES, GUARDS) and key not in gates]
for key in rust:
    body = jobs[key]
    if CHANGES not in needs_of(body):
        fail(f"job `{key}` builds or tests Rust, so it must need `changes` (`needs: changes`)")
    toks = parsed_if(body)
    parts = conjuncts(toks) if toks else []
    if NOT_CANCELLED not in parts:
        fail(f"job `{key}`: its `if:` must join `!cancelled()` to the rest with &&, written as "
             "`${{ !cancelled() && ... }}`, so it still runs when `changes` fails or is skipped")
    if WEBSITE_TEST not in parts:
        fail(f"job `{key}`: its `if:` must join `needs.changes.outputs.website_only != 'true'` "
             "to the rest with &&, so it skips only on an answer of exactly true")

# The gate: it needs `changes`, `guards` and every ubuntu job that builds or
# tests Rust on a pull request, runs when one of them failed, and fails unless
# each succeeded or was skipped.
if len(gates) != 1:
    fail(f"exactly one job must be named `{GATE}` (a required check); found {len(gates)}")
else:
    body = jobs[gates[0]]
    toks = parsed_if(body)
    if NOT_CANCELLED not in (conjuncts(toks) if toks else []):
        fail(f"the gate `{GATE}` must ask `!cancelled()` in its `if:`, or a failed job it needs "
             "skips it, and a skipped required check passes")
    have = needs_of(body)
    want = [CHANGES, GUARDS] + [
        key for key in rust
        if "ubuntu" in (scalar(jobs[key], "runs-on") or "") and may_run_on_a_pull_request(jobs[key])
    ]
    for key in want:
        if key not in have:
            fail(f"the gate `{GATE}` must also need {key}: it guards `changes`, `guards` and every "
                 "ubuntu job that builds or tests Rust on a pull request")
    text = "\n".join(body)
    for piece in ("${{ toJSON(needs) }}", '.value.result != "success" and .value.result != "skipped"'):
        if piece not in text:
            fail(f"the gate `{GATE}` must fail unless every job it needs succeeded or was skipped; "
                 f"its step lacks `{piece}`")
    if not re.search(r"(^|\s)exit 1(\s|$)", text, re.M):
        fail(f"the gate `{GATE}` must fail unless every job it needs succeeded or was skipped; "
             "its step lacks `exit 1`")

# CI_FULL_SUITE, true on every event but a pull request without the ci:full
# label. The workflow's env sets it once: website-only.sh and
# choose-os-suite.sh read it from the environment, and steps read it as
# env.CI_FULL_SUITE. Removed or renamed, the label is ignored without a word.
FULL_EXPR = ("github.event_name != 'pull_request' || "
             "contains(github.event.pull_request.labels.*.name, 'ci:full')")
top, env_top = None, []
for raw in lines:
    if raw[:1] not in ("", " ", "#"):
        top = uncomment(raw).strip()
        continue
    if top == "env:":
        env_top.append(raw)
full = [m.group(1) for m in (re.match(r"^  CI_FULL_SUITE:(.*)$", raw) for raw in env_top) if m]
if len(full) != 1:
    fail("the workflow's `env:` must set CI_FULL_SUITE once: website-only.sh, choose-os-suite.sh "
         "and the steps that read `env.CI_FULL_SUITE` take the ci:full label from it, and without "
         "it the label is ignored")
else:
    expr = expression(full[0])
    try:
        got = tokens(expr) if expr is not None else None
    except ValueError:
        got = None
    if got != tokens(FULL_EXPR):
        fail(f"the workflow's `env:` must set `CI_FULL_SUITE: ${{{{ {FULL_EXPR} }}}}`, "
             "true on every event but a pull request without the ci:full label")

# No job puts its own value in its place: a job or step `env:` key, or an
# assignment (a write to $GITHUB_ENV, a command's own environment).
for key in order:
    for raw in jobs[key]:
        text = uncomment(raw)
        if (re.match(r"^\s+(-\s+)?CI_FULL_SUITE\s*:", text)
                or re.search(r"\benv:\s*\{[^}]*\bCI_FULL_SUITE\s*:", text)
                or re.search(r"(^|[^\w.$])CI_FULL_SUITE=(?!=)", text)):
            fail(f"job `{key}` sets its own CI_FULL_SUITE, so the scripts and steps there that "
                 "read it no longer see the workflow's value, which carries the ci:full label")
            break

# Every env name an expression reads is one the file sets, in an `env:` at any
# level or with a write to $GITHUB_ENV. A read of a name nothing sets is always
# empty, so a reader of CI_FULL_SUITE renamed alone would skip its step quietly.
env_set = set()
for i, raw in enumerate(lines):
    m = re.match(r"^(\s*)(-\s+)?env:\s*$", uncomment(raw))
    if m:
        indent = len(m.group(1)) + len(m.group(2) or "")
        for nxt in lines[i + 1:]:
            if not nxt.strip() or nxt.lstrip().startswith("#"):
                continue
            if len(nxt) - len(nxt.lstrip()) <= indent:
                break
            k = re.match(r"^\s+([A-Za-z_][A-Za-z0-9_]*)\s*:", nxt)
            if k:
                env_set.add(k.group(1))
    if "GITHUB_ENV" in raw:
        env_set.update(re.findall(r"([A-Za-z_][A-Za-z0-9_]*)=", raw))
unset = []
for raw in lines:
    text = uncomment(raw)
    exprs = re.findall(r"\$\{\{(.*?)\}\}", text)
    m = re.match(r"^\s+(-\s+)?if:(.*)$", text)
    if m and "${{" not in m.group(2):
        exprs.append(m.group(2))
    for e in exprs:
        for name in re.findall(r"(?<![\w.])env\.([A-Za-z_][A-Za-z0-9_]*)", e):
            if name not in env_set and name not in unset:
                unset.append(name)
for name in unset:
    fail(f"an expression reads `env.{name}`, but no `env:` in the file sets {name} and no step "
         "writes it to $GITHUB_ENV, so it is always empty and a step that waits for it never runs")

for message in errors:
    print(message)
PY
}

self_test() {
  local self tmp repo base want got name passed=0 site_a site_b parent leaf w probe
  local wfile wdir wpat rest
  self="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)/$(basename "${BASH_SOURCE[0]}")"
  tmp=$(mktemp -d)
  # The value now: `tmp` is local and gone by the time the shell exits.
  trap "rm -rf -- '$tmp'" EXIT
  # The caller's git configuration must not decide a case: diff.renames off in
  # it would make the rename case pass without --no-renames.
  export GIT_CONFIG_GLOBAL=/dev/null GIT_CONFIG_NOSYSTEM=1
  unset GIT_DIR GIT_WORK_TREE GIT_INDEX_FILE GIT_OBJECT_DIRECTORY GIT_ALTERNATE_OBJECT_DIRECTORIES
  g() {
    git -C "$repo" -c user.name=self-test -c user.email=self-test@example.invalid \
      -c commit.gpgsign=false -c core.hooksPath=/dev/null "$@"
  }
  fail() { echo "website-only.sh self test FAILED: $1" >&2; exit 1; }

  # Every path below comes from WEBSITE: the first folder, and the first one
  # nested in another folder, whose parent a walk can start from.
  site_a=${SITE[0]} site_b=''
  for w in "${SITE[@]}"; do
    if [[ "${w%/}" == */* ]]; then site_b=$w; break; fi
  done
  [ -n "$site_b" ] || fail "WEBSITE has no folder nested in another, which the walk cases need"
  parent=${site_b%/}; parent="${parent%/*}/"
  leaf=${site_b%/}; leaf=${leaf##*/}

  # Runs the script in $repo with the given environment and checks its answer.
  # CI_FULL_SUITE goes too: rust.yml sets it for every job, `guards` included.
  expect() {
    name=$1 want=$2
    shift 2
    : > "$tmp/out"
    (cd "$repo" && env -u GITHUB_EVENT_NAME -u WEBSITE_ONLY_EVENT -u WEBSITE_ONLY_BASE \
      -u WEBSITE_ONLY_HEAD -u CI_FULL_SUITE GITHUB_OUTPUT="$tmp/out" "$@" "$self" \
      < /dev/null > "$tmp/log" 2>&1) \
      || { cat "$tmp/log" >&2; fail "$name: the script exited with an error"; }
    got=$(cat "$tmp/out")
    [ "$got" = "website_only=$want" ] \
      || { cat "$tmp/log" >&2; fail "$name: wrote '$got', expected 'website_only=$want'"; }
    passed=$((passed + 1))
  }

  # A commit on top of the base, made by the edit function $1 and checked out,
  # so the script's own default HEAD^1..HEAD is the case's diff.
  on_base() {
    g checkout -q --detach "$base"
    "$1"
    g add -A
    g commit -q --allow-empty -m "$1"
  }

  repo="$tmp/repo"
  git -c init.defaultBranch=main init -q "$repo"
  mkdir -p "$repo/crates/a/src" "$repo/$site_a" "$repo/${site_b}pages" \
    "$repo/${site_a%/}-x" "$repo/${site_b%/}s"
  echo 'pub fn a() {}' > "$repo/crates/a/src/lib.rs"
  echo '<p>home</p>' > "$repo/${site_a}index.html"
  echo '<p>page</p>' > "$repo/${site_b}pages/a.html"
  echo '<p>x</p>' > "$repo/${site_a%/}-x/page.html"
  echo '<p>y</p>' > "$repo/${site_b%/}s/page.html"
  g add -A
  g commit -q -m base
  base=$(g rev-parse HEAD)

  site_edit() {
    echo more >> "$repo/${site_a}index.html"
    echo more >> "$repo/${site_b}pages/a.html"
    echo '<main></main>' > "$repo/${site_b}shell.html"
  }
  on_base site_edit
  local site_commit
  site_commit=$(g rev-parse HEAD)
  expect "website only" true WEBSITE_ONLY_EVENT=pull_request
  # As rust.yml runs it on a pull request with no ci:full label.
  expect "website only, event from GITHUB_EVENT_NAME" true GITHUB_EVENT_NAME=pull_request \
    CI_FULL_SUITE=false
  expect "website only, labelled ci:full" false WEBSITE_ONLY_EVENT=pull_request CI_FULL_SUITE=true

  expect "a push" false WEBSITE_ONLY_EVENT=push
  expect "a schedule" false GITHUB_EVENT_NAME=schedule
  expect "no event named" false

  mixed_edit() { site_edit; echo '// more' >> "$repo/crates/a/src/lib.rs"; }
  on_base mixed_edit
  expect "website and crates" false WEBSITE_ONLY_EVENT=pull_request

  rename_edit() { mkdir -p "$repo/${site_a}moved"; g mv crates/a/src/lib.rs "${site_a}moved/lib.rs"; }
  on_base rename_edit
  [ "$(g diff --name-only HEAD^1 HEAD)" = "${site_a}moved/lib.rs" ] \
    || fail "a plain diff of the rename case does not list only ${site_a}moved/lib.rs, so the case proves nothing"
  expect "a rename from crates/ into $site_a" false WEBSITE_ONLY_EVENT=pull_request

  delete_edit() { site_edit; g rm -q crates/a/src/lib.rs; }
  on_base delete_edit
  expect "a crate file deleted beside a website edit" false WEBSITE_ONLY_EVENT=pull_request

  empty_edit() { :; }
  on_base empty_edit
  expect "an empty diff" false WEBSITE_ONLY_EVENT=pull_request

  suffixed_edit() { echo more >> "$repo/${site_a%/}-x/page.html"; }
  on_base suffixed_edit
  expect "${site_a%/}-x/" false WEBSITE_ONLY_EVENT=pull_request

  plural_edit() { echo more >> "$repo/${site_b%/}s/page.html"; }
  on_base plural_edit
  expect "${site_b%/}s/" false WEBSITE_ONLY_EVENT=pull_request

  file_named_like_edit() { echo text > "$repo/${site_b%/}.md"; }
  on_base file_named_like_edit
  expect "${site_b%/}.md" false WEBSITE_ONLY_EVENT=pull_request

  # Every RUST_READS pattern, and every website file a walk in RUST_WALKS
  # reaches, is a change to Rust.
  probe_edit() { mkdir -p "$(dirname "$repo/$probe")"; echo x >> "$repo/$probe"; }
  for w in "${READS[@]}"; do
    probe=$(concrete "$w")
    on_base probe_edit
    expect "a website file the Rust build reads ($probe, for $w)" false WEBSITE_ONLY_EVENT=pull_request
  done
  while read -r wfile wdir wpat rest; do
    [ -n "$wfile" ] || continue
    while IFS= read -r probe; do
      on_base probe_edit
      expect "a website file $wfile walks to ($probe)" false WEBSITE_ONLY_EVENT=pull_request
    done < <(walk_probes "$wdir" "$wpat")
  done <<<"$RUST_WALKS"

  # An exact RUST_READS entry names one file: a sibling that starts with the
  # same name is site only.
  local first_read=''
  for w in "${READS[@]}"; do
    if [[ "$w" != *[\*\?]* ]]; then first_read=$w; break; fi
  done
  [ -n "$first_read" ] || fail "RUST_READS names no file exactly, so the sibling case cannot run"
  probe="$first_read.orig"
  on_base probe_edit
  expect "a sibling of a website file the Rust build reads" true WEBSITE_ONLY_EVENT=pull_request

  # A path git quotes counts as code. The name is octal so this file stays ASCII.
  quoted_edit() { echo x > "$repo/${site_a}"$'\303\251.png'; }
  on_base quoted_edit
  [[ "$(g diff --name-only HEAD^1 HEAD)" == "\"$site_a"* ]] \
    || fail "git did not quote the name outside ASCII, so the quoted path case proves nothing"
  expect "a path git quotes (a name outside ASCII)" false WEBSITE_ONLY_EVENT=pull_request

  # A newline is quoted whatever core.quotePath says. Read with -z, this name
  # would split or count as site, so the case also holds the read loop.
  newline_edit() { echo x > "$repo/${site_a}a"$'\n'"b.png"; }
  on_base newline_edit
  expect "a path git quotes (a newline in the name)" false WEBSITE_ONLY_EVENT=pull_request

  space_edit() { echo x > "$repo/${site_a}a b.png"; }
  on_base space_edit
  [ "$(g diff --name-only HEAD^1 HEAD)" = "${site_a}a b.png" ] \
    || fail "git quoted a name with a space, so the space case proves nothing"
  expect "a name with a space, which git does not quote" true WEBSITE_ONLY_EVENT=pull_request

  # A symbolic link or a submodule counts as code wherever it is. Each case
  # changes one website path that no RUST_READS pattern matches, so its mode
  # is the only thing that can make it code; the plain website edit above
  # answers true through the same read of the diff.
  mode_case() {
    local path=$1 mode=$2
    [ "$(g diff --name-only HEAD^1 HEAD)" = "$path" ] && in_website "$path" && ! rust_reads "$path" \
      || fail "the $mode case does not change only $path, a website path RUST_READS leaves out, so it proves nothing"
    { g ls-tree HEAD^1 -- "$path"; g ls-tree HEAD -- "$path"; } | cut -c1-6 | grep -qx "$mode" \
      || fail "$path is mode $mode neither before nor after the change, so the case proves nothing"
    expect "$3" false WEBSITE_ONLY_EVENT=pull_request
  }
  link_in_b() { ln -s .. "$repo/${site_b}loop"; }
  on_base link_in_b
  mode_case "${site_b}loop" 120000 "a symbolic link added under $site_b"
  link_in_a() { ln -s ../crates "$repo/${site_a}crates"; }
  on_base link_in_a
  mode_case "${site_a}crates" 120000 "a symbolic link added under $site_a"
  gitlink_in_a() {
    mkdir -p "$repo/${site_a}sub"
    g update-index --add --cacheinfo "160000,$base,${site_a}sub"
  }
  on_base gitlink_in_a
  mode_case "${site_a}sub" 160000 "a submodule added under $site_a"
  file_to_link() { rm -f -- "$repo/${site_a}index.html"; ln -s ../crates/a/src/lib.rs "$repo/${site_a}index.html"; }
  on_base file_to_link
  [ "$(g ls-tree HEAD^1 -- "${site_a}index.html" | cut -c1-6)" = 100644 ] \
    || fail "${site_a}index.html was not a regular file at the base, so the type change case proves nothing"
  mode_case "${site_a}index.html" 120000 "a website file changed into a symbolic link"
  link_to_file() {
    link_in_a
    g add -A
    g commit -q -m link
    rm -f -- "$repo/${site_a}crates"
    echo text > "$repo/${site_a}crates"
  }
  on_base link_to_file
  [ "$(g ls-tree HEAD -- "${site_a}crates" | cut -c1-6)" = 100644 ] \
    || fail "${site_a}crates is not a regular file at the head, so the case does not test the old mode"
  mode_case "${site_a}crates" 120000 "a symbolic link under $site_a changed into a regular file"

  # The replay variables: checked out at the base, told to diff the website commit.
  g checkout -q --detach "$base"
  expect "replayed website commit" true WEBSITE_ONLY_EVENT=pull_request \
    WEBSITE_ONLY_BASE="$base" WEBSITE_ONLY_HEAD="$site_commit"
  expect "a head that does not resolve" false WEBSITE_ONLY_EVENT=pull_request \
    WEBSITE_ONLY_BASE="$base" WEBSITE_ONLY_HEAD=no-such-commit

  # No base commit: the checkout holds one commit, so HEAD^1 does not resolve.
  repo="$tmp/root-only"
  git -c init.defaultBranch=main init -q "$repo"
  mkdir -p "$repo/$site_a"
  echo '<p>home</p>' > "$repo/${site_a}index.html"
  g add -A
  g commit -q -m root
  expect "no base commit" false WEBSITE_ONLY_EVENT=pull_request

  # A diff git cannot read: both commits resolve, but the head's tree object is
  # gone, so `git diff` fails. A website only change, so an answer of true here
  # could only come from the failure being read as a pass.
  local tree obj
  repo="$tmp/unreadable"
  git -c init.defaultBranch=main init -q "$repo"
  mkdir -p "$repo/$site_a"
  echo '<p>home</p>' > "$repo/${site_a}index.html"
  g add -A
  g commit -q -m base
  echo more >> "$repo/${site_a}index.html"
  g add -A
  g commit -q -m site
  tree=$(g rev-parse 'HEAD^{tree}')
  obj="$repo/.git/objects/${tree:0:2}/${tree:2}"
  [ -f "$obj" ] || fail "the head's tree is not a loose object, so the unreadable diff case cannot remove it"
  rm -f -- "$obj"
  g rev-parse -q --verify 'HEAD^1^{commit}' > /dev/null \
    && g rev-parse -q --verify 'HEAD^{commit}' > /dev/null \
    || fail "a commit stopped resolving, so the unreadable diff case tests the wrong rule"
  if g diff --name-only HEAD^1 HEAD > /dev/null 2>&1; then
    fail "git still reads the diff with the head's tree removed, so the case proves nothing"
  fi
  expect "a diff git cannot read" false WEBSITE_ONLY_EVENT=pull_request

  # ── --check ────────────────────────────────────────────────────────────────
  # Each case builds a fresh repository that --check passes on, changes one
  # thing in it (a Rust source, a workflow, or this script's own lists) and
  # runs --check there. A case that expects a failure also matches the
  # failure's message, so a fixture broken some other way cannot pass it.
  local real_root last_pattern lib check_n=0 checker first_name first_name_file
  local first_walk_file first_walk_dir first_walk_pat walk_ext
  real_root="$(cd "$(dirname "$self")/../.." && pwd)"
  last_pattern=${READS[${#READS[@]} - 1]}
  read -r first_name first_name_file rest < <(col "$NAMED_NOT_READ" 0)
  read -r first_walk_file first_walk_dir first_walk_pat rest < <(col "$RUST_WALKS" 0)
  walk_ext=${first_walk_pat##*.}

  # The passing fixture: a Rust source naming every RUST_READS file exactly
  # (after ../ and after a format placeholder), a walk at each RUST_WALKS file,
  # each NAMED_NOT_READ string in its file (beside a walk for a folder), the
  # website files the walks reach, and copies of this repository's two workflow
  # files. apps-smoke.yml also has a pull_request paths list, which must not be
  # read as its push filter.
  check_fixture() {
    local p f d pat s
    check_n=$((check_n + 1))
    repo="$tmp/check-$check_n"
    git -c init.defaultBranch=main init -q "$repo"
    mkdir -p "$repo/crates/a/src" "$repo/.github/workflows" "$repo/${site_b}pages"
    cp -- "$real_root/.github/workflows/rust.yml" "$real_root/.github/workflows/apps-smoke.yml" \
      "$repo/.github/workflows/"
    for p in "${READS[@]}"; do
      [[ "$p" != *[\*\?]* ]] || continue
      printf 'const _: &[u8] = include_bytes!("../../../%s");\n' "$p"
      printf 'let _ = format!("{root}/%s");\n' "$p"
    done > "$repo/crates/a/src/reads.rs"
    while read -r f d pat _; do
      [ -n "$f" ] || continue
      mkdir -p "$(dirname "$repo/$f")"
      {
        printf 'let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../%s");\n' "${d%/}"
        printf 'for _ in std::fs::read_dir(&dir) {}\n'
        printf 'let _ = ext == "%s";\n' "${pat##*.}"
      } >> "$repo/$f"
      while IFS= read -r p; do
        mkdir -p "$(dirname "$repo/$p")"
        echo '# reached' > "$repo/$p"
      done < <(walk_probes "$d" "$pat")
    done <<<"$RUST_WALKS"
    while read -r s f _; do
      [ -n "$s" ] || continue
      mkdir -p "$(dirname "$repo/$f")"
      printf 'let _ = "%s";\n' "$s" >> "$repo/$f"
      [[ "$s" != */ ]] || echo 'let _ = walkdir::WalkDir::new("x");' >> "$repo/$f"
    done <<<"$NAMED_NOT_READ"
    echo '<p>page</p>' > "$repo/${site_b}pages/a.html"
    printf '[package]\nname = "a"\n' > "$repo/crates/a/Cargo.toml"
  }

  # Runs --check (of $checker, this script by default) on a fresh fixture
  # changed by the edit function $3. It must pass, or fail with a message that
  # holds $4.
  expect_check() {
    local edit=$3 needle=${4:-} rc=0
    name=$1 want=$2
    check_fixture
    "$edit"
    g add -A
    "${checker:-$self}" --check "$repo" < /dev/null > "$tmp/log" 2>&1 || rc=$?
    checker=''
    case "$want:$rc" in
      pass:0) ;;
      fail:1)
        grep -qF -- "$needle" "$tmp/log" \
          || { cat "$tmp/log" >&2; fail "--check, $name: it failed, but not with '$needle'"; } ;;
      *) cat "$tmp/log" >&2; fail "--check, $name: exited $rc, expected to $want" ;;
    esac
    passed=$((passed + 1))
  }

  # Rewrites the workflow file $1 with the awk program $2 (and any -v after it),
  # and fails when that changes nothing: a mutant that is not one proves nothing.
  rewrite() {
    local wf="$repo/.github/workflows/$1" prog=$2
    shift 2
    awk "$@" "$prog" "$wf" > "$wf.new"
    if cmp -s -- "$wf" "$wf.new"; then
      fail "--check, $name: the edit changed nothing in $1, so the case proves nothing"
    fi
    mv -- "$wf.new" "$wf"
  }
  # Rewrites rust.yml with the awk program $2 run on the lines of the job $1
  # only (`injob` is 1 there); every line is printed after it.
  in_job() {
    local job=$1 prog=$2
    shift 2
    rewrite rust.yml '
      /^[^ #]/ { injob = 0 }
      /^  [A-Za-z0-9_-]+:[[:space:]]*$/ { injob = ($1 == job ":") }
      '"$prog"'
      { print }' -v job="$job" "$@"
  }
  # A copy of this script made by the awk program $1, to run --check with.
  mutant_script() {
    local prog=$1
    shift
    checker="$tmp/mutant-$check_n.sh"
    awk "$@" "$prog" "$self" > "$checker"
    cmp -s -- "$self" "$checker" && fail "the mutant script for the next case changed nothing"
    chmod +x "$checker"
  }
  lib="crates/a/src/lib.rs"

  unchanged() { :; }
  expect_check "the passing fixture" pass unchanged

  new_include() { echo "const _: &str = include_str!(\"../../../${site_a}new.json\");" >> "$repo/$lib"; }
  expect_check "a new website file compiled in" fail new_include "$lib names ${site_a}new.json"

  after_placeholder() { echo "let _ = format!(\"{root}/${site_b}new.html\");" >> "$repo/$lib"; }
  expect_check "a docs page after a format placeholder and a slash" fail after_placeholder \
    "$lib names ${site_b}new.html"

  # No slash between the placeholder and the folder: only the } finds it.
  glued_to_placeholder() { echo "let _ = format!(\"{dir}${site_a}new.json\");" >> "$repo/$lib"; }
  expect_check "a website path right after a format placeholder" fail glued_to_placeholder \
    "$lib names ${site_a}new.json"

  in_concat() {
    echo "const _: &str = concat!(env!(\"CARGO_MANIFEST_DIR\"), \"/../../${site_a}new.js\");" >> "$repo/$lib"
  }
  expect_check "a website path in concat!" fail in_concat "$lib names ${site_a}new.js"

  joined_site() { echo "let _ = root.join(\"${site_a%/}\").join(\"new.json\");" >> "$repo/$lib"; }
  expect_check "a website folder named on its own for join" fail joined_site \
    "$lib has the string \"${site_a%/}\", which names the website folder $site_a on its own"

  joined_piece() {
    echo "let _ = root.join(\"${parent%/}\").join(\"$leaf\").join(\"a.html\");" >> "$repo/$lib"
  }
  expect_check "the end of a nested website folder named on its own for join" fail joined_piece \
    "$lib has the string \"$leaf\""

  in_manifest() { echo "include = [\"../../${site_a}new.json\"]" >> "$repo/crates/a/Cargo.toml"; }
  expect_check "a website path in a Cargo manifest" fail in_manifest \
    "crates/a/Cargo.toml names ${site_a}new.json"

  stale_read() {
    local reads="$repo/crates/a/src/reads.rs"
    grep -vF -- "$first_read" "$reads" > "$reads.new" || true
    mv -- "$reads.new" "$reads"
  }
  expect_check "a RUST_READS line no Rust source names" fail stale_read \
    "$first_read is listed in RUST_READS, but"

  stale_name() { rm -f -- "$repo/$first_name_file"; }
  expect_check "a NAMED_NOT_READ line whose file no longer has the string" fail stale_name \
    "\"$first_name\" in $first_name_file is listed in NAMED_NOT_READ, but"

  # Walks of a folder that holds website files.
  walk_above() {
    printf '%s\n' "let docs = Path::new(env!(\"CARGO_MANIFEST_DIR\")).join(\"../../${parent%/}\");" \
      'for _ in std::fs::read_dir(&docs) {}' >> "$repo/$lib"
  }
  expect_check "a new walk of a folder above the website" fail walk_above "$lib walks $parent"

  walk_site() {
    printf '%s\n' "for _ in walkdir::WalkDir::new(root.join(\"../../${site_a%/}\")) {}" >> "$repo/$lib"
  }
  expect_check "a new walk of a website folder" fail walk_site "$lib walks $site_a"

  walk_inside() {
    printf '%s\n' "for _ in std::fs::read_dir(root.join(\"../../${site_b}pages\")) {}" >> "$repo/$lib"
  }
  expect_check "a new walk of a folder inside the website" fail walk_inside "$lib walks ${site_b}pages/"

  walk_embedded() {
    printf '%s\n' "static SITE: Dir = include_dir!(\"\$CARGO_MANIFEST_DIR/../../${site_a%/}\");" >> "$repo/$lib"
  }
  expect_check "a website folder embedded with include_dir!" fail walk_embedded "$lib walks $site_a"

  walk_no_ext() {
    local f="$repo/$first_walk_file"
    grep -vF -- "\"$walk_ext\"" "$f" > "$f.new" || true
    mv -- "$f.new" "$f"
  }
  expect_check "a RUST_WALKS file that no longer spells its pattern's extension" fail walk_no_ext \
    "but the file does not spell \"$walk_ext\""

  walk_gone() { rm -f -- "$repo/$first_walk_file"; }
  expect_check "a RUST_WALKS line whose file no longer walks" fail walk_gone \
    "RUST_WALKS lists $first_walk_file walking $first_walk_dir, but"

  # The census must catch RUST_READS missing what a walk reads: this script with
  # the RUST_READS lines that count the first walk's first website file removed.
  local reached
  reached=$(walk_probes "$first_walk_dir" "$first_walk_pat" | head -n 1)
  [ -n "$reached" ] || fail "the first RUST_WALKS line reaches no website file, so the missing entry case proves nothing"
  read_hits "$reached" || fail "RUST_READS does not count $reached, which the first walk reaches"
  local counting="${HITS[*]}"
  drop_counting() {
    mutant_script 'BEGIN { n = split(drop, d, " "); for (i = 1; i <= n; i++) gone[d[i]] = 1 }
      !($1 in gone) { print }' -v drop="$counting"
  }
  drop_counting
  expect_check "RUST_READS without the pattern a walk needs ($counting)" fail unchanged \
    "so it reads website files such as $reached"

  mutant_script '{ print } $0 == "RUST_READS='"'"'" { print "crates/a/src/lib.rs  outside the website" }'
  expect_check "a RUST_READS pattern outside the website" fail unchanged \
    "crates/a/src/lib.rs is listed in RUST_READS, but it is not inside a website folder"

  # The push filters.
  filter_missing_line() { rewrite rust.yml '$0 != drop' -v drop="      - '$last_pattern'"; }
  expect_check "rust.yml's push filter missing a line" fail filter_missing_line \
    ".github/workflows/rust.yml: on.push.paths must be"

  # The exclusion moved last would leave the files Rust reads out again.
  filter_reordered() {
    rewrite apps-smoke.yml '$0 == move { next } { print } $0 == after { print move }' \
      -v move="      - '!$site_a**'" -v after="      - '$last_pattern'"
  }
  expect_check "apps-smoke.yml's push filter reordered" fail filter_reordered \
    ".github/workflows/apps-smoke.yml: on.push.paths must be"

  # The derivation itself, in whatever bash runs this: macOS's /bin/bash 3.2
  # once kept the quote marks of the pattern and wrote docs/website/'//*.md.
  got=$(filter_lines 'a/**/b/**/*.md')
  [ "$got" = "$(printf '%s\n' 'a/**/b/**/*.md' 'a/b/*.md')" ] \
    || fail "filter_lines under bash $BASH_VERSION derived '$(sed -n 2p <<<"$got")' from a/**/b/**/*.md, expected a/b/*.md"
  passed=$((passed + 1))

  # The line derived from a `**/` pattern, with no folder in that place.
  local zero_folder=''
  for w in "${READS[@]}"; do
    if [[ "$w" == *'**/'* ]]; then zero_folder=$(filter_lines "$w" | sed -n 2p); break; fi
  done
  [ -n "$zero_folder" ] || fail "RUST_READS has no pattern with **/, so the derived filter line case cannot run"
  filter_no_zero_folder() { rewrite apps-smoke.yml '$0 != drop' -v drop="      - '$zero_folder'"; }
  expect_check "apps-smoke.yml's push filter without $zero_folder" fail filter_no_zero_folder \
    ".github/workflows/apps-smoke.yml: on.push.paths must be"

  filter_absent() {
    rewrite rust.yml '
      /^  push:[[:space:]]*$/ { push = 1; print; next }
      push && /^    paths:[[:space:]]*$/ { drop = 1; next }
      drop && /^      - / { next }
      { drop = 0 }
      /^  [^ #]/ { push = 0 }
      { print }'
  }
  expect_check "rust.yml with no push filter" fail filter_absent "(no push paths filter)"

  # Double quotes and a trailing comment are the same filter.
  filter_restyled() {
    rewrite rust.yml '
      /^  push:[[:space:]]*$/ { push = 1 }
      /^  [^ #]/ && !/^  push:/ { push = 0 }
      push && index($0, "      - " q) == 1 { gsub(q, "\""); $0 = $0 "  # restyled" }
      { print }' -v q="'"
    grep -qF -- "- \"**\"  # restyled" "$repo/.github/workflows/rust.yml" \
      || fail "the restyled push filter case changed nothing, so it proves nothing"
  }
  expect_check "a push filter in double quotes with comments" pass filter_restyled

  # rust.yml's wiring: each mutant removes or bends one piece of it.
  w_needs() { in_job lib-tests 'injob && $0 == "    needs: changes" { next }'; }
  expect_check "a Rust job without needs: changes" fail w_needs \
    "job \`lib-tests\` builds or tests Rust, so it must need \`changes\`"

  w_cancelled() { in_job test-macos 'injob && /^    if:/ { sub(/!cancelled\(\) && /, "") }'; }
  expect_check "a Rust job's if: without !cancelled()" fail w_cancelled \
    "job \`test-macos\`: its \`if:\` must join \`!cancelled()\`"

  w_gate_rust() { in_job test-ubuntu 'injob && /^    needs:/ { sub(/, lib-tests/, "") }'; }
  expect_check "a Rust job dropped from the gate's needs" fail w_gate_rust \
    "must also need lib-tests"

  w_gate_changes() { in_job test-ubuntu 'injob && /^    needs:/ { sub(/changes, /, "") }'; }
  expect_check "changes dropped from the gate's needs" fail w_gate_changes \
    "must also need changes"

  w_gate_if() { in_job test-ubuntu 'injob && /^    if:/ { next }'; }
  expect_check "the gate without !cancelled()" fail w_gate_if \
    "the gate \`test (ubuntu-latest)\` must ask \`!cancelled()\`"

  w_gate_exit() { in_job test-ubuntu 'injob && /exit 1$/ { sub(/exit 1$/, "exit 0") }'; }
  expect_check "the gate's step that cannot fail" fail w_gate_exit "its step lacks \`exit 1\`"

  # The gate reading no job's result: an empty object has nothing to fail on.
  w_gate_json() {
    in_job test-ubuntu 'injob && /^          NEEDS:/ { sub(/[$][{][{] toJSON[(]needs[)] [}][}]/, q "{}" q) }' -v q="'"
  }
  expect_check "the gate's step without toJSON(needs)" fail w_gate_json \
    "its step lacks \`\${{ toJSON(needs) }}\`"

  # The gate failing on a failed job only: a cancelled one would pass it.
  w_gate_result() {
    in_job test-ubuntu 'injob && /select[(]/ {
        sub(/\.value\.result != "success" and \.value\.result != "skipped"/, ".value.result == \"failure\"")
      }'
  }
  expect_check "the gate's result test weakened to failures only" fail w_gate_result \
    "its step lacks \`.value.result != \"success\" and .value.result != \"skipped\"\`"

  w_form() {
    in_job cross-check 'injob && /^    if:/ { sub(/website_only != .true./, "website_only == " q "false" q) }' \
      -v q="'"
  }
  expect_check "the website test in another form" fail w_form \
    "job \`cross-check\`: its \`if:\` must join \`needs.changes.outputs.website_only != 'true'\`"

  w_or() {
    in_job integration 'injob && /^    if:/ {
        $0 = "    if: ${{ !cancelled() && (github.event_name == " q "push" q " || needs.changes.outputs.website_only != " q "true" q ") }}"
      }' -v q="'"
  }
  expect_check "the website test inside an ||" fail w_or \
    "job \`integration\`: its \`if:\` must join \`needs.changes.outputs.website_only != 'true'\`"

  w_nightly() {
    in_job cross-build-nightly 'injob && /^    needs:/ { next }'
  }
  expect_check "a Rust job that runs only nightly, without needs: changes" fail w_nightly \
    "job \`cross-build-nightly\` builds or tests Rust, so it must need \`changes\`"

  w_new_job() {
    rewrite rust.yml '{ print } END { print "  new-rust:"; print "    runs-on: ubuntu-latest";
      print "    steps:"; print "      - run: cargo test --workspace" }'
  }
  expect_check "a new job with none of the wiring" fail w_new_job \
    "job \`new-rust\` builds or tests Rust, so it must need \`changes\`"

  w_changes_if() { in_job changes 'injob && /^    if:/ { next }'; }
  expect_check "changes on every event" fail w_changes_if \
    "the \`changes\` job must run on pull requests only"

  w_changes_run() {
    in_job changes 'injob && /^        run: / { $0 = "        run: echo website_only=true >> \"$GITHUB_OUTPUT\"" }'
  }
  expect_check "changes answering without the script" fail w_changes_run \
    "the \`changes\` job's step \`decide\` must run scripts/ci/website-only.sh"

  w_changes_id() { in_job changes 'injob && $0 == "        id: decide" { $0 = "        id: choose" }'; }
  expect_check "changes running the script in a step not named decide" fail w_changes_id \
    "the \`changes\` job must have a step with \`id: decide\`"

  w_changes_output() {
    in_job changes 'injob && /^      website_only:/ { sub(/steps\.decide\./, "steps.choose.") }'
  }
  expect_check "changes outputting another step's answer" fail w_changes_output \
    "the \`changes\` job must output \`website_only: \${{ steps.decide.outputs.website_only }}\`"

  # CI_FULL_SUITE, which carries the ci:full label to the script.
  w_full_renamed() { rewrite rust.yml '/^  CI_FULL_SUITE:/ { sub(/CI_FULL_SUITE/, "CI_FULL") } { print }'; }
  expect_check "CI_FULL_SUITE renamed in the workflow's env" fail w_full_renamed \
    "the workflow's \`env:\` must set CI_FULL_SUITE once"

  w_full_expr() { rewrite rust.yml '/^  CI_FULL_SUITE:/ { sub(/ [|][|] contains[(].*[)]/, "") } { print }'; }
  expect_check "CI_FULL_SUITE without the ci:full label" fail w_full_expr \
    "the workflow's \`env:\` must set \`CI_FULL_SUITE: \${{ github.event_name != 'pull_request' || contains("

  w_full_override() {
    in_job changes 'injob && $0 == "    runs-on: ubuntu-latest" { $0 = $0 "\n    env:\n      CI_FULL_SUITE: " q "false" q }' \
      -v q="'"
  }
  expect_check "the changes job setting its own CI_FULL_SUITE" fail w_full_override \
    "job \`changes\` sets its own CI_FULL_SUITE"

  w_full_reader() { rewrite rust.yml '{ gsub(/env\.CI_FULL_SUITE/, "env.CI_FULL") } { print }'; }
  expect_check "a step reading CI_FULL_SUITE under another name" fail w_full_reader \
    "an expression reads \`env.CI_FULL\`, but no \`env:\` in the file sets CI_FULL"

  w_pr_paths() { rewrite rust.yml '{ print } /^  pull_request:[[:space:]]*$/ { print "    paths: [\"crates/**\"]" }'; }
  expect_check "a path filter on pull_request" fail w_pr_paths \
    "on.pull_request must have no path filter"

  echo "website-only.sh self test: $passed cases passed"
}

# The `on.push.paths` list of workflow file $1, one pattern per line, quotes and
# trailing comments removed.
push_paths() {
  awk '
    /^[^ #]/ { push = 0; paths = 0 }
    /^  [^ #]/ { push = 0; paths = 0 }
    /^  push:[[:space:]]*$/ { push = 1; next }
    push && /^    paths:[[:space:]]*$/ { paths = 1; next }
    paths && /^      - / {
      item = $0
      sub(/^      - /, "", item)
      sub(/[[:space:]]+#.*$/, "", item)
      print item
      next
    }
    paths && /^[[:space:]]*(#.*)?$/ { next }
    paths { paths = 0 }
  ' "$1" | sed -E "s/^[\"']//; s/[\"']\$//"
}

# Succeeds when the string $1 in the file $2 is listed in NAMED_NOT_READ.
named() { awk -v s="$1" -v f="$2" 'NF && $1 == s && $2 == f { hit = 1 } END { exit !hit }' <<<"$NAMED_NOT_READ"; }
# Succeeds when the walk of the folder $2 in the file $1 is listed in RUST_WALKS.
walk_listed() { awk -v f="$1" -v d="$2" 'NF && $1 == f && $2 == d { hit = 1 } END { exit !hit }' <<<"$RUST_WALKS"; }
# Succeeds when $1 is one of the arguments after it.
has() {
  local x=$1 y
  shift
  for y; do [ "$y" = "$x" ] && return 0; done
  return 1
}

check() {
  local root=${1:-} found rc line file lit n d w p s f wfile wdir wpat leaf ext re out
  local segs from_seg errors=() seen=() named_seen=() walk_seen=() cands=() bad=() want got wf
  # The self test names a throwaway repository; otherwise this one.
  [ -n "$root" ] || root="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
  [ -d "$root" ] || { echo "website-only.sh check FAILED: $root is not a folder" >&2; exit 2; }

  # Every folder name in the website's paths: a string that holds one as a path
  # segment may name a website path, a folder above the website, or a piece.
  segs=$(for w in "${SITE[@]}"; do tr '/' '\n' <<<"${w%/}"; done \
    | awk 'NF && !seen[$0]++' | sed 's/[][\\.^$*+?(){}|]/\\&/g' | paste -sd'|' -)
  from_seg="(^|[/}])(($segs)(/.*)?)\$"

  # Every string in a Rust source or a Cargo manifest with such a segment at its
  # start, or after a / or a format placeholder's }:
  # `include_bytes!("../../../<folder>/x")`, `format!("{root}/<folder>/x")`,
  # `concat!(env!("CARGO_MANIFEST_DIR"), "/../../<folder>/x")`, `"<folder>"`,
  # `join("../../<folder above>")`. A path put together any other way is not
  # found, so a website path is written whole, in one string.
  set +e
  found=$(git -C "$root" grep -oE "\"([^\"]*[/}])?($segs)(/[^\"]*)?\"" -- '*.rs' '*Cargo.toml')
  rc=$?
  set -e
  [ "$rc" -le 1 ] || { echo "website-only.sh check FAILED: git grep exited $rc" >&2; exit 2; }

  while IFS= read -r line; do
    [ -n "$line" ] || continue
    file=${line%%:*}
    lit=${line#*:}
    lit=${lit#\"}
    lit=${lit%\"}
    # An address, not a path.
    [[ "$lit" != *://* ]] || continue
    # From the folder's name on: `../../<folder>/x` and `{root}/<folder>/x` are `<folder>/x`.
    [[ "$lit" =~ $from_seg ]] || continue
    n=${BASH_REMATCH[2]}
    n=${n%/}
    d="$n/"
    if in_website "$d"; then
      if has "$d" "${SITE[@]}" || [ -n "$(git -C "$root" ls-files -- ":(literal)$d")" ]; then
        # A folder of the website: walked, or the start of a path built in pieces.
        if grep -qE -- "$WALK_RE" "$root/$file"; then
          cands+=("$file"$'\t'"$d")
        elif named "$d" "$file"; then
          named_seen+=("$d"$'\t'"$file")
        else
          errors+=("$file has the string \"$lit\", which names the website folder $d on its own. A path built in pieces cannot be held to RUST_READS: write the whole path in one string. If the string builds no path, add it to NAMED_NOT_READ with the file and the reason")
        fi
      elif named "$n" "$file"; then
        named_seen+=("$n"$'\t'"$file")
      elif read_hits "$n"; then
        seen+=("${HITS[@]}")
      else
        errors+=("$file names $n, which is on neither list in scripts/ci/website-only.sh. If the Rust build or a test reads it, add it to RUST_READS and to the push filters of rust.yml and apps-smoke.yml; if the string only names it, add it to NAMED_NOT_READ with the file and the reason")
      fi
    elif above_website "$d"; then
      # A folder that holds the website: only a walk of it can reach a website file.
      if grep -qE -- "$WALK_RE" "$root/$file"; then cands+=("$file"$'\t'"$d"); fi
    elif p=$(piece_of "$n"); then
      if named "$n" "$file"; then
        named_seen+=("$n"$'\t'"$file")
      else
        errors+=("$file has the string \"$lit\", the end of a website folder's path ($p) on its own. A path built in pieces cannot be held to RUST_READS: write the whole path in one string. If the string builds no path, add it to NAMED_NOT_READ with the file and the reason")
      fi
    fi
  done <<<"$found"

  # The walks found: each listed in RUST_WALKS, or named as walking something else.
  while IFS=$'\t' read -r file d; do
    [ -n "$file" ] || continue
    if named "$d" "$file"; then
      named_seen+=("$d"$'\t'"$file")
    elif walk_listed "$file" "$d"; then
      walk_seen+=("$file"$'\t'"$d")
    else
      errors+=("$file walks $d, a folder that holds website files: it names the folder and lists files ($WALK_RE). Add a line to RUST_WALKS with the file, the folder and the files it reads there, and make RUST_READS (and both push filters) count every website file that reaches. If it walks some other folder of that name, add the string to NAMED_NOT_READ with the file and the reason")
    fi
  done < <(printf '%s\n' "${cands[@]+"${cands[@]}"}" | sort -u)

  # Each RUST_WALKS line: still a walk, true to its file's filter, and every
  # website file it reaches, now or to come, counted by RUST_READS.
  while read -r wfile wdir wpat _; do
    [ -n "$wfile" ] || continue
    has "$wfile"$'\t'"$wdir" "${walk_seen[@]+"${walk_seen[@]}"}" \
      || errors+=("RUST_WALKS lists $wfile walking $wdir, but that file no longer names the folder beside a call that lists files; delete the line")
    leaf=${wpat##*/}
    if [[ "$leaf" == '*.'* ]] && [ -f "$root/$wfile" ]; then
      ext=${leaf#'*.'}
      grep -qF -e "\"$ext\"" -e "\".$ext\"" -- "$root/$wfile" \
        || errors+=("RUST_WALKS says $wfile reads $wpat under $wdir, but the file does not spell \"$ext\", so the pattern cannot be its filter; write the files it reads")
    fi
    re=$(glob_re "$wdir$wpat")
    bad=()
    while IFS= read -r p; do
      [ -n "$p" ] || continue
      if in_website "$p" && [[ "$p" =~ $re ]]; then
        if read_hits "$p"; then
          seen+=("${HITS[@]}")
        elif ! has "$p" "${bad[@]+"${bad[@]}"}"; then
          bad+=("$p")
        fi
      fi
    done < <(git -C "$root" ls-files -- ":(literal)$wdir"; walk_probes "$wdir" "$wpat")
    [ "${#bad[@]}" -eq 0 ] \
      || errors+=("$wfile walks $wdir and reads $wpat there, so it reads website files such as ${bad[*]:0:3}, which RUST_READS does not count. Add a pattern to RUST_READS, and to both push filters, that counts them")
  done <<<"$RUST_WALKS"

  for p in "${READS[@]}"; do
    in_website "$p" \
      || errors+=("$p is listed in RUST_READS, but it is not inside a website folder (${SITE[*]}); delete its line")
    has "$p" "${seen[@]+"${seen[@]}"}" \
      || errors+=("$p is listed in RUST_READS, but no Rust source or Cargo manifest names it and no walk in RUST_WALKS reaches it any more; delete its line, and its line in the push filters")
  done
  while read -r s f _; do
    [ -n "$s" ] || continue
    has "$s"$'\t'"$f" "${named_seen[@]+"${named_seen[@]}"}" \
      || errors+=("\"$s\" in $f is listed in NAMED_NOT_READ, but that file no longer has the string (or, for a folder, no longer lists files); delete the line")
  done <<<"$NAMED_NOT_READ"

  # The push filters put back exactly RUST_READS after leaving the website out,
  # each `**/` pattern followed by its form with no folder there. The census
  # above reads RUST_READS only, so that derived line is never asked for a
  # Rust source that names it: every file it matches, the line before it
  # matches too, and that line is the one the census holds.
  want=$( { printf '%s\n' '**'
            for w in "${SITE[@]}"; do printf '!%s**\n' "$w"; done
            for p in "${READS[@]}"; do filter_lines "$p"; done; } )
  for wf in rust.yml apps-smoke.yml; do
    got=$(push_paths "$root/.github/workflows/$wf")
    [ "$got" = "$want" ] \
      || errors+=("$(printf '.github/workflows/%s: on.push.paths must be, in this order:\n%s\nbut it is:\n%s' "$wf" "$want" "${got:-(no push paths filter)}")")
  done

  # rust.yml's wiring, which is what makes the decision fail closed.
  if ! command -v python3 > /dev/null 2>&1; then
    errors+=("python3 is not installed, so rust.yml's wiring cannot be checked")
  else
    set +e
    out=$(wiring "$root/.github/workflows/rust.yml" .github/workflows/rust.yml)
    rc=$?
    set -e
    [ "$rc" -eq 0 ] || errors+=("the check of rust.yml's wiring exited $rc")
    while IFS= read -r line; do
      [ -z "$line" ] || errors+=("$line")
    done <<<"$out"
  fi

  if [ "${#errors[@]}" -gt 0 ]; then
    printf 'website-only.sh check FAILED: %s\n' "${errors[@]}" >&2
    exit 1
  fi
  echo "website-only.sh check: ${#READS[@]} website files and patterns the Rust build reads, $(col "$RUST_WALKS" | wc -l | tr -d ' ') walks of a folder that holds website files, all listed and put back by both push filters; rust.yml's wiring holds"
}

case "${1:-}" in
  --self-test) self_test ;;
  --check) check "${2:-}" ;;
  "") decide_from_diff ;;
  *) echo "usage: website-only.sh [--self-test | --check [ROOT]]" >&2; exit 2 ;;
esac
