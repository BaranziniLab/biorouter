#!/usr/bin/env bash
# Decides whether a pull request changes only the website, and writes
# `website_only=true|false` to GITHUB_OUTPUT. rust.yml's `changes` job runs it,
# and every job there that builds or tests Rust is skipped when it says true.
#
#   scripts/ci/website-only.sh               decide, in CI or replayed (below)
#   scripts/ci/website-only.sh --self-test   prove each rule, and each --check rule, in
#                                            throwaway repositories
#   scripts/ci/website-only.sh --check       hold RUST_READS to the Rust sources and
#                                            to the push filters of rust.yml and apps-smoke.yml
#                                            (an optional ROOT after it is for the self test)
#
# The website is landing/ (biorouter.ucsf.edu, published by deploy-landing.yml)
# and docs/website/ (the docs page's sources). frontend.yml runs the site's own
# checks on every pull request and none of them is Rust, so a change that
# touches nothing else gains nothing from the Rust jobs but an hour of runners.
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
#     crates/ into landing/ lists its crates/ path as well as its new one;
#   * every path is under landing/ or docs/website/, at a folder boundary:
#     landing-x/ and docs/websites/ are not the website;
#   * no path is in RUST_READS, the website files the Rust build or its tests
#     read. A change to one of those changes what Rust compiles or tests.
#
# Anything else is false, and false runs every Rust job: an answer this script
# cannot reach costs runner time, never coverage. git quotes a path that holds
# a byte outside printable ASCII, a double quote or a backslash (the diff pins
# core.quotePath on, so a local setting cannot change that), and a quoted path
# is under neither folder, so it counts as code too. A space is not quoted.
#
# WEBSITE_ONLY_EVENT, WEBSITE_ONLY_BASE and WEBSITE_ONLY_HEAD replay a decision
# locally (the event defaults to GITHUB_EVENT_NAME, the base to HEAD^1 and the
# head to HEAD), e.g.
#   WEBSITE_ONLY_EVENT=pull_request WEBSITE_ONLY_BASE=X^1 WEBSITE_ONLY_HEAD=X \
#   GITHUB_OUTPUT=/dev/null scripts/ci/website-only.sh
set -euo pipefail

# The website files the Rust build or its tests read: the path, then the reader.
# A line that ends in / covers the folder. `--check` fails when a Rust source
# names a website path in a string that is on neither list, when a line here
# names a path no Rust source names any more, or when the push filters of
# rust.yml and apps-smoke.yml do not put back exactly these paths. It finds a
# path written whole in one string, and a string that is only a website
# folder's name, as a path built in pieces with `join` has. A path put together
# any other way is not found, so write a website path whole, in one string.
RUST_READS='
landing/registry.json                          compiled in: crates/biorouter/src/marketplace.rs and marketplace_credits.rs
landing/credits.json                           compiled in: crates/biorouter/src/marketplace_credits.rs
landing/scripts/fixtures/baseten-catalog.json  compiled in and read: providers/live_catalog.rs, tests/baseten_live_catalog.rs
landing/scripts/build-provider-catalog.mjs     its bounds are read by a test in providers/live_catalog.rs
landing/marketplace-search.js                  its thresholds are read by tests/catalog_search_mirrors.rs
'

# Strings in Rust sources that name a website path without reading it.
NAMED_NOT_READ='
docs/website/pages/<page>.html                 crates/biorouter/src/agents/bug_report/mod.rs tells the model where a docs page lives
'

# The table's paths, one per line.
paths_of() { awk 'NF { print $1 }' <<<"$1"; }

# Succeeds when the website path $1 is one the Rust build reads.
rust_reads() {
  local entry
  while IFS= read -r entry; do
    case "$entry" in
      */) [[ "$1" == "$entry"* ]] && return 0 ;;
      *) [ "$1" = "$entry" ] && return 0 ;;
    esac
  done < <(paths_of "$RUST_READS")
  return 1
}

decide_from_diff() {
  local out event base head files f code=() site=0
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
  files=$(git -c core.quotePath=true diff --name-only --no-renames "$base" "$head") \
    || decide false "the diff could not be read"
  [ -n "$files" ] || decide false "the change lists no files"

  while IFS= read -r f; do
    [ -n "$f" ] || continue
    case "$f" in
      landing/*|docs/website/*)
        if rust_reads "$f"; then code+=("$f (the Rust build reads it)"); else site=$((site + 1)); fi ;;
      *) code+=("$f") ;;
    esac
  done <<<"$files"

  if [ "${#code[@]}" -gt 0 ]; then
    printf '  %s\n' "${code[@]:0:20}"
    [ "${#code[@]}" -le 20 ] || echo "  and $(( ${#code[@]} - 20 )) more"
    decide false "${#code[@]} changed file(s) are not website only"
  fi
  decide true "all $site changed file(s) are under landing/ or docs/website/"
}

self_test() {
  local self tmp repo base want got name passed=0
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

  # Runs the script in $repo with the given environment and checks its answer.
  # CI_FULL_SUITE goes too: rust.yml sets it for every job, `guards` included.
  expect() {
    name=$1 want=$2
    shift 2
    : > "$tmp/out"
    (cd "$repo" && env -u GITHUB_EVENT_NAME -u WEBSITE_ONLY_EVENT -u WEBSITE_ONLY_BASE \
      -u WEBSITE_ONLY_HEAD -u CI_FULL_SUITE GITHUB_OUTPUT="$tmp/out" "$@" "$self" > "$tmp/log" 2>&1) \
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
  mkdir -p "$repo/crates/a/src" "$repo/landing/scripts" "$repo/docs/website/pages" \
    "$repo/landing-x" "$repo/docs/websites"
  echo 'pub fn a() {}' > "$repo/crates/a/src/lib.rs"
  echo '<p>home</p>' > "$repo/landing/index.html"
  echo '{}' > "$repo/landing/registry.json"
  echo '<p>page</p>' > "$repo/docs/website/pages/a.html"
  echo '<p>x</p>' > "$repo/landing-x/page.html"
  echo '<p>y</p>' > "$repo/docs/websites/page.html"
  g add -A
  g commit -q -m base
  base=$(g rev-parse HEAD)

  site_edit() { echo more >> "$repo/landing/index.html"; echo more >> "$repo/docs/website/pages/a.html"; }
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

  rename_edit() { mkdir -p "$repo/landing/moved"; g mv crates/a/src/lib.rs landing/moved/lib.rs; }
  on_base rename_edit
  [ "$(g diff --name-only HEAD^1 HEAD)" = landing/moved/lib.rs ] \
    || fail "a plain diff of the rename case does not list only landing/moved/lib.rs, so the case proves nothing"
  expect "a rename from crates/ into landing/" false WEBSITE_ONLY_EVENT=pull_request

  delete_edit() { site_edit; g rm -q crates/a/src/lib.rs; }
  on_base delete_edit
  expect "a crate file deleted beside a website edit" false WEBSITE_ONLY_EVENT=pull_request

  empty_edit() { :; }
  on_base empty_edit
  expect "an empty diff" false WEBSITE_ONLY_EVENT=pull_request

  landing_like() { echo more >> "$repo/landing-x/page.html"; }
  on_base landing_like
  expect "landing-x/" false WEBSITE_ONLY_EVENT=pull_request

  websites_like() { echo more >> "$repo/docs/websites/page.html"; }
  on_base websites_like
  expect "docs/websites/" false WEBSITE_ONLY_EVENT=pull_request

  website_file_like() { echo text > "$repo/docs/website.md"; }
  on_base website_file_like
  expect "docs/website.md" false WEBSITE_ONLY_EVENT=pull_request

  rust_read_edit() { echo '{"a": 1}' > "$repo/landing/registry.json"; }
  on_base rust_read_edit
  expect "a website file the Rust build reads" false WEBSITE_ONLY_EVENT=pull_request

  # RUST_READS names files exactly: a sibling that starts with the same name is
  # site only.
  rust_read_sibling() { echo '{}' > "$repo/landing/registry.json.orig"; }
  on_base rust_read_sibling
  expect "a sibling of a website file the Rust build reads" true WEBSITE_ONLY_EVENT=pull_request

  # A path git quotes counts as code. The name is octal so this file stays ASCII.
  quoted_edit() { echo x > "$repo/"$'landing/\303\251.png'; }
  on_base quoted_edit
  [[ "$(g diff --name-only HEAD^1 HEAD)" == '"landing/'* ]] \
    || fail "git did not quote the name outside ASCII, so the quoted path case proves nothing"
  expect "a path git quotes (a name outside ASCII)" false WEBSITE_ONLY_EVENT=pull_request

  # A newline is quoted whatever core.quotePath says. Read with -z, this name
  # would split or count as site, so the case also holds the read loop.
  newline_edit() { echo x > "$repo/"$'landing/a\nb.png'; }
  on_base newline_edit
  expect "a path git quotes (a newline in the name)" false WEBSITE_ONLY_EVENT=pull_request

  space_edit() { echo x > "$repo/landing/a b.png"; }
  on_base space_edit
  [ "$(g diff --name-only HEAD^1 HEAD)" = 'landing/a b.png' ] \
    || fail "git quoted a name with a space, so the space case proves nothing"
  expect "a name with a space, which git does not quote" true WEBSITE_ONLY_EVENT=pull_request

  # The replay variables: checked out at the base, told to diff the website commit.
  g checkout -q --detach "$base"
  expect "replayed website commit" true WEBSITE_ONLY_EVENT=pull_request \
    WEBSITE_ONLY_BASE="$base" WEBSITE_ONLY_HEAD="$site_commit"
  expect "a head that does not resolve" false WEBSITE_ONLY_EVENT=pull_request \
    WEBSITE_ONLY_BASE="$base" WEBSITE_ONLY_HEAD=no-such-commit

  # No base commit: the checkout holds one commit, so HEAD^1 does not resolve.
  repo="$tmp/root-only"
  git -c init.defaultBranch=main init -q "$repo"
  mkdir -p "$repo/landing"
  echo '<p>home</p>' > "$repo/landing/index.html"
  g add -A
  g commit -q -m root
  expect "no base commit" false WEBSITE_ONLY_EVENT=pull_request

  # A diff git cannot read: both commits resolve, but the head's tree object is
  # gone, so `git diff` fails. A website only change, so an answer of true here
  # could only come from the failure being read as a pass.
  local tree obj
  repo="$tmp/unreadable"
  git -c init.defaultBranch=main init -q "$repo"
  mkdir -p "$repo/landing"
  echo '<p>home</p>' > "$repo/landing/index.html"
  g add -A
  g commit -q -m base
  echo more >> "$repo/landing/index.html"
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
  # thing in it and runs --check there. A case that expects a failure also
  # matches the failure's message, so a fixture broken some other way cannot
  # pass it.
  local real_root first_read first_name last_pattern lib check_n=0
  real_root="$(cd "$(dirname "$self")/../.." && pwd)"
  first_read=$(paths_of "$RUST_READS" | head -n 1)
  first_name=$(paths_of "$NAMED_NOT_READ" | head -n 1)
  last_pattern=$(paths_of "$RUST_READS" | sed 's|/$|/**|' | tail -n 1)

  # The passing fixture: a Rust source that names every RUST_READS path two
  # ways (after ../ and after a format placeholder), one that names every
  # NAMED_NOT_READ string, and copies of this repository's two workflow files.
  # apps-smoke.yml also has a pull_request paths list, which must not be read
  # as its push filter.
  check_fixture() {
    local p
    check_n=$((check_n + 1))
    repo="$tmp/check-$check_n"
    git -c init.defaultBranch=main init -q "$repo"
    mkdir -p "$repo/crates/a/src" "$repo/.github/workflows"
    cp -- "$real_root/.github/workflows/rust.yml" "$real_root/.github/workflows/apps-smoke.yml" \
      "$repo/.github/workflows/"
    while IFS= read -r p; do
      case "$p" in */) p="${p}x.json" ;; esac
      printf 'const _: &[u8] = include_bytes!("../../../%s");\n' "$p"
      printf 'let _ = format!("{root}/%s");\n' "$p"
    done < <(paths_of "$RUST_READS") > "$repo/crates/a/src/reads.rs"
    while IFS= read -r p; do
      printf 'let _ = "%s";\n' "$p"
    done < <(paths_of "$NAMED_NOT_READ") > "$repo/crates/a/src/names.rs"
    printf '[package]\nname = "a"\n' > "$repo/crates/a/Cargo.toml"
  }

  # Runs --check on a fresh fixture changed by the edit function $3. It must
  # pass, or fail with a message that holds $4.
  expect_check() {
    local edit=$3 needle=${4:-} rc=0
    name=$1 want=$2
    check_fixture
    "$edit"
    g add -A
    "$self" --check "$repo" > "$tmp/log" 2>&1 || rc=$?
    case "$want:$rc" in
      pass:0) ;;
      fail:1)
        grep -qF -- "$needle" "$tmp/log" \
          || { cat "$tmp/log" >&2; fail "--check, $name: it failed, but not with '$needle'"; } ;;
      *) cat "$tmp/log" >&2; fail "--check, $name: exited $rc, expected to $want" ;;
    esac
    passed=$((passed + 1))
  }

  # Rewrites the workflow file $1 with the awk program $2 (and any -v after it).
  rewrite() {
    local wf="$repo/.github/workflows/$1" prog=$2
    shift 2
    awk "$@" "$prog" "$wf" > "$wf.new"
    mv -- "$wf.new" "$wf"
  }
  lib="crates/a/src/lib.rs"

  unchanged() { :; }
  expect_check "the passing fixture" pass unchanged

  new_include() { echo 'const _: &str = include_str!("../../../landing/new.json");' >> "$repo/$lib"; }
  expect_check "a new website file compiled in" fail new_include "$lib names landing/new.json"

  after_placeholder() { echo 'let _ = format!("{root}/docs/website/new.html");' >> "$repo/$lib"; }
  expect_check "a docs page after a format placeholder and a slash" fail after_placeholder \
    "$lib names docs/website/new.html"

  # No slash between the placeholder and the folder: only the } finds it.
  glued_to_placeholder() { echo 'let _ = format!("{dir}landing/new.json");' >> "$repo/$lib"; }
  expect_check "a website path right after a format placeholder" fail glued_to_placeholder \
    "$lib names landing/new.json"

  in_concat() {
    echo 'const _: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../landing/new.js");' >> "$repo/$lib"
  }
  expect_check "a website path in concat!" fail in_concat "$lib names landing/new.js"

  joined_landing() { echo 'let _ = root.join("landing").join("new.json");' >> "$repo/$lib"; }
  expect_check "landing named on its own for join" fail joined_landing \
    "$lib has the string \"landing\", a website folder's name"

  joined_website() { echo 'let _ = root.join("docs").join("website").join("a.html");' >> "$repo/$lib"; }
  expect_check "website named on its own for join" fail joined_website \
    "$lib has the string \"website\", a website folder's name"

  in_manifest() { echo 'include = ["../../landing/new.json"]' >> "$repo/crates/a/Cargo.toml"; }
  expect_check "a website path in a Cargo manifest" fail in_manifest \
    "crates/a/Cargo.toml names landing/new.json"

  stale_read() {
    local reads="$repo/crates/a/src/reads.rs"
    grep -vF -- "$first_read" "$reads" > "$reads.new" || true
    mv -- "$reads.new" "$reads"
  }
  expect_check "a RUST_READS line no Rust source names" fail stale_read \
    "$first_read is listed in scripts/ci/website-only.sh, but no Rust source"

  stale_name() { rm -f -- "$repo/crates/a/src/names.rs"; }
  expect_check "a NAMED_NOT_READ line no Rust source names" fail stale_name \
    "$first_name is listed in scripts/ci/website-only.sh, but no Rust source"

  filter_missing_line() { rewrite rust.yml '$0 != drop' -v drop="      - '$last_pattern'"; }
  expect_check "rust.yml's push filter missing a line" fail filter_missing_line \
    ".github/workflows/rust.yml: on.push.paths must be"

  # The exclusion moved last would leave the files Rust reads out again.
  filter_reordered() {
    rewrite apps-smoke.yml '$0 == move { next } { print } $0 == after { print move }' \
      -v move="      - '!landing/**'" -v after="      - '$last_pattern'"
  }
  expect_check "apps-smoke.yml's push filter reordered" fail filter_reordered \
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

check() {
  local root=${1:-} found rc line file lit errors=() seen=() entry wf want got
  local from_folder='(^|[/}])((landing|docs/website)/.*)$'
  # The self test names a throwaway repository; otherwise this one.
  [ -n "$root" ] || root="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
  [ -d "$root" ] || { echo "website-only.sh check FAILED: $root is not a folder" >&2; exit 2; }

  # Every string in a Rust source or a Cargo manifest that holds a website path,
  # at its start or after a / or a format placeholder's }:
  # `include_bytes!("../../../landing/x")`, `format!("{root}/landing/x")`,
  # `concat!(env!("CARGO_MANIFEST_DIR"), "/../../landing/x")`, `"landing/x"`.
  # And every string that is only a website folder's name (`"landing"`,
  # `"website"`, `"docs/website"`), which is what a path built in pieces with
  # `join` leaves to find.
  set +e
  found=$(git -C "$root" grep -oE \
    '"(([^"]*[/}])?(landing|docs/website)/[^"]*|(landing|website|docs/website)/?)"' \
    -- '*.rs' '*Cargo.toml')
  rc=$?
  set -e
  [ "$rc" -le 1 ] || { echo "website-only.sh check FAILED: git grep exited $rc" >&2; exit 2; }

  while IFS= read -r line; do
    [ -n "$line" ] || continue
    file=${line%%:*}
    lit=${line#*:}
    lit=${lit#\"}
    lit=${lit%\"}
    # From the folder's name on: `../../landing/x` and `{root}/landing/x` are `landing/x`.
    if [[ "$lit" =~ $from_folder ]]; then lit=${BASH_REMATCH[2]}; fi
    if [[ "$lit" =~ ^(landing|website|docs/website)/?$ ]] \
        && ! paths_of "$NAMED_NOT_READ" | grep -qxF -- "$lit"; then
      errors+=("$file has the string \"$lit\", a website folder's name on its own. A path built in pieces cannot be held to RUST_READS: write the whole path in one string. If the string builds no path, add it to NAMED_NOT_READ with the reason")
    elif paths_of "$NAMED_NOT_READ" | grep -qxF -- "$lit"; then
      seen+=("$lit")
    elif rust_reads "$lit"; then
      while IFS= read -r entry; do
        case "$entry" in
          */) [[ "$lit" == "$entry"* ]] && seen+=("$entry") ;;
          *) [ "$lit" = "$entry" ] && seen+=("$entry") ;;
        esac
      done < <(paths_of "$RUST_READS")
    else
      errors+=("$file names $lit, which is on neither list in scripts/ci/website-only.sh. If the Rust build or a test reads it, add it to RUST_READS and to the push filters of rust.yml and apps-smoke.yml; if the string only names it, add it to NAMED_NOT_READ with the reason")
    fi
  done <<<"$found"

  while IFS= read -r entry; do
    printf '%s\n' "${seen[@]+"${seen[@]}"}" | grep -qxF -- "$entry" \
      || errors+=("$entry is listed in scripts/ci/website-only.sh, but no Rust source or Cargo manifest names it any more; delete its line, and from RUST_READS also its line in the push filters")
  done < <(paths_of "$RUST_READS"; paths_of "$NAMED_NOT_READ")

  # The push filters put back exactly RUST_READS after leaving the website out.
  want=$( { printf '%s\n' '**' '!landing/**' '!docs/website/**'
            paths_of "$RUST_READS" | sed 's|/$|/**|'; } )
  for wf in rust.yml apps-smoke.yml; do
    got=$(push_paths "$root/.github/workflows/$wf")
    [ "$got" = "$want" ] \
      || errors+=("$(printf '.github/workflows/%s: on.push.paths must be, in this order:\n%s\nbut it is:\n%s' "$wf" "$want" "${got:-(no push paths filter)}")")
  done

  if [ "${#errors[@]}" -gt 0 ]; then
    printf 'website-only.sh check FAILED: %s\n' "${errors[@]}" >&2
    exit 1
  fi
  echo "website-only.sh check: $(paths_of "$RUST_READS" | wc -l | tr -d ' ') website files the Rust build reads, all listed and put back by both push filters"
}

case "${1:-}" in
  --self-test) self_test ;;
  --check) check "${2:-}" ;;
  "") decide_from_diff ;;
  *) echo "usage: website-only.sh [--self-test | --check [ROOT]]" >&2; exit 2 ;;
esac
