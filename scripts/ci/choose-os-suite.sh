#!/usr/bin/env bash
# Decides whether rust.yml's macOS or Windows job runs the full test suite or
# the pull request subset, and writes `full=true|false` to GITHUB_OUTPUT. For
# Windows it also writes `transfer=true|false`, which says whether the subset
# runs the transfer coordinator's test.
#
#   scripts/ci/choose-os-suite.sh windows|macos
#
# Runs in the job's checkout of a pull request, which is GitHub's merge commit
# (refs/pull/N/merge) fetched with `fetch-depth: 2`, so HEAD^1 is the base the
# change was merged onto and `git diff HEAD^1 HEAD` is the change itself.
#
# Full when:
#   * CI_FULL_SUITE is 'true' (a push to main, the nightly, a manual dispatch,
#     or a pull request labelled ci:full), or
#   * the change touches code specific to that OS:
#       - a code path (under crates/, scripts/ or vendor/) that names the OS,
#         such as shell_sandbox/windows.rs or system_auth_macos.rs;
#       - a Rust file whose diff hunks (the changed lines and three lines of
#         context) hold a cfg for the OS. The hunks and not the whole file,
#         because shared files such as session_manager.rs carry a Windows cfg
#         somewhere, and a whole-file match sent most pull requests to the
#         full suite;
#       - the toolchain (rust-toolchain.toml, .cargo/config.toml), and on
#         Windows the dependency set too (Cargo.lock, any Cargo.toml): a C or
#         C++ dependency can build on mingw and fail on MSVC. A Mac needs no
#         such rule: everyone who works here builds on one before pushing.
#         A release's version bump is not a dependency change: the root
#         Cargo.toml and Cargo.lock do not count when the workspace's own
#         version is all that moved (see version_only);
#   * the change cannot be read (no base commit in the checkout). Failing
#     toward the full suite costs time; failing toward the subset would cost
#     coverage.
#
# Otherwise the subset: nothing in the change runs only on that OS, so the
# ubuntu jobs (every suite) and the cross-check (every target's compile) cover
# it, and the full suite runs again on main after merge. Integration test files
# (crates/*/tests/) never select the suite: the few that run on macOS or
# Windows run in the subset as well, and the rest run on ubuntu only.
#
# The transfer test builds the whole `biorouter` library's test binary: 6.0 to
# 10.7 minutes of the 12.2 to 20.3 a subset job took, in nine runs between
# 2026-12-13 and 2026-12-17. It proves one thing, that a transfer published
# through a retained Windows handle is the file that was written. So the subset
# runs it when the change touches the code execution extension it lives in, the
# sandbox crate with its bounded file code (bounded_fs), the dependency set or
# the toolchain, and whenever the change cannot be read. The full suite runs it
# with every other lib test. scripts/ci/test-choose-os-suite.sh, in the `guards`
# job, holds every rule here.
set -euo pipefail

os="${1:?usage: choose-os-suite.sh windows|macos}"
out="${GITHUB_OUTPUT:-/dev/stdout}"

# Runs unless the whole change was read and none of it concerns the transfer.
transfer=true

decide() {
  echo "full=$1" >> "$out"
  if [ "$os" = windows ]; then echo "transfer=$transfer" >> "$out"; echo "transfer test: $transfer"; fi
  if [ "$1" = true ]; then echo "suite: full ($2)"; else echo "suite: pull request subset ($2)"; fi
  exit 0
}

case "$os" in
  windows)
    path_re='windows|win32|msvc|\.ps1$'
    # `cfg(windows)`, `cfg!(windows)`, `not(windows)`, `all(test, windows)`,
    # `any(unix, windows)` and the target_os / target_family spellings.
    code_re='target_os = "windows"|target_family = "windows"|[(, !]windows[),]'
    deps_re='(^|/)(Cargo\.lock|Cargo\.toml|rust-toolchain\.toml)$|(^|/)\.cargo/config(\.toml)?$'
    transfer_re='^crates/biorouter/src/agents/code_execution_extension(\.rs$|/)|^crates/biorouter-sandbox/'
    ;;
  macos)
    path_re='macos|darwin|apple|seatbelt'
    code_re='target_os = "macos"|target_vendor = "apple"'
    deps_re='(^|/)rust-toolchain\.toml$|(^|/)\.cargo/config(\.toml)?$'
    ;;
  *) echo "usage: choose-os-suite.sh windows|macos" >&2; exit 2 ;;
esac

# The root Cargo.toml or Cargo.lock at a revision, with the workspace's own
# version written as OWN: the `version` of [workspace.package], and in the
# lockfile the entries with no `source` (our crates) that carry that version.
# A registry crate that happens to share the number keeps it.
without_own_version() {
  local manifest version
  manifest=$(git show "$1:Cargo.toml") || return 1
  version=$(awk '/^\[/ { own = ($0 == "[workspace.package]") }
    own && /^version = "[0-9][^"]*"$/ { print; exit }' <<<"$manifest")
  [ -n "$version" ] || return 1
  if [ "$2" = Cargo.toml ]; then
    awk '/^\[/ { own = ($0 == "[workspace.package]") }
      own && /^version = "/ { $0 = "version = OWN" }
      { print }' <<<"$manifest"
  else
    git show "$1:$2" | awk -v version="$version" '
      function flush(  i) {
        for (i = 1; i <= n; i++) print (!sourced && line[i] == version) ? "version = OWN" : line[i]
        n = sourced = 0
      }
      /^\[\[package\]\]$/ { flush() }
      /^source = / { sourced = 1 }
      { line[++n] = $0 }
      END { flush() }'
  fi
}

# Whether the root Cargo.toml or Cargo.lock ($1) moved only that version. A
# file that cannot be read at either end is not a version bump.
version_only() {
  local before after
  [[ "$1" == Cargo.toml || "$1" == Cargo.lock ]] || return 1
  before=$(without_own_version "$base" "$1") && after=$(without_own_version "$head" "$1") || return 1
  [ -n "$before" ] && [ "$before" = "$after" ]
}

[ "${CI_FULL_SUITE:-true}" = true ] && decide true "not an unlabelled pull request"

# CHOOSE_SUITE_BASE / CHOOSE_SUITE_HEAD replay a decision locally, e.g.
#   CI_FULL_SUITE=false CHOOSE_SUITE_BASE=$(git merge-base origin/main X) \
#   CHOOSE_SUITE_HEAD=X GITHUB_OUTPUT=/dev/null scripts/ci/choose-os-suite.sh windows
head="${CHOOSE_SUITE_HEAD:-HEAD}"
base=$(git rev-parse -q --verify "${CHOOSE_SUITE_BASE:-HEAD^1}") \
  || decide true "the checkout holds no base commit to diff against"
# `--no-renames` lists both ends of a move.
files=$(git -c core.quotePath=false diff --name-only --no-renames "$base" "$head") \
  || decide true "the change cannot be read"
[ -n "$files" ] || decide true "the change lists no files"

hits=()
transfer_hits=()
while IFS= read -r f; do
  [ -n "$f" ] || continue
  if [[ "$f" =~ ${transfer_re:-^$} ]]; then transfer_hits+=("$f"); fi
  [[ "$f" =~ ^crates/[^/]+/tests/ ]] && continue
  if version_only "$f"; then echo "  $f (only the workspace's own version moved)"; continue; fi
  # A path names the OS only where it is code: a document or a packaging
  # workflow about Windows changes no behaviour these suites test.
  if [[ "$f" =~ ^(crates|scripts|vendor)/ ]] && [[ "$f" != *.md ]] \
      && grep -qiE "$path_re" <<<"$f"; then
    hits+=("$f (path)")
  elif grep -qE "$deps_re" <<<"$f"; then
    hits+=("$f (dependencies or toolchain)")
  elif [[ "$f" == *.rs ]]; then
    hunks=$(git diff -U3 "$base" "$head" -- "$f") || decide true "the change to $f cannot be read"
    if grep -qE "$code_re" <<<"$hunks"; then hits+=("$f (cfg in the change)"); fi
  fi
done <<<"$files"

if [ "${#hits[@]}" -gt 0 ]; then
  printf '  %s\n' "${hits[@]}"
  decide true "${#hits[@]} changed file(s) are specific to $os"
fi
# Every file was read, so the transfer test can follow what was found.
if [ "${#transfer_hits[@]}" -gt 0 ]; then
  printf '  %s (transfer test)\n' "${transfer_hits[@]}"
else
  transfer=false
fi
decide false "no changed file is specific to $os"
