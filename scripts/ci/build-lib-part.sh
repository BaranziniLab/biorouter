#!/usr/bin/env bash
# Cargo's rustc wrapper for workspace crates in rust.yml's `lib-tests` job.
#
#   LIB_PART=biorouter|others|all  build-lib-part.sh RUSTC [ARGS...]
#
# The unit tests of the `biorouter` crate are one rustc process that grows to 13 GB over
# several minutes. Cargo starts it beside the `biorouter` library, so the crates that use
# the library build beside it when it is large. Together that needs more memory than the
# 16 GB machine has, and the machine is lost. So:
#
#   biorouter  builds the `biorouter` tests, and nothing that only the other job needs.
#   others     builds everything else.
#   all        builds everything, but the `biorouter` library and its tests in turn. What
#              uses the library then builds beside those tests while they are still small.
#
# Cargo still plans the whole workspace, so features resolve as before and main's cache
# fits. A crate that is left out is compiled from an empty file. run-lib-part.sh never
# runs such a crate's tests, and scripts/ci/test-run-lib-part.py holds that.
#
# Any other LIB_PART builds everything at once, as Cargo does without this script.
# ⚠ Cargo does not know what was left out: never use one target folder for two parts.
set -euo pipefail

crate="" kind=lib uses=""
previous=""
for arg in "$@"; do
  case "$previous $arg" in
    "--crate-name "*) crate=$arg ;;
    *" --test") kind=test ;;
    "--extern biorouter="*) uses=yes ;;
  esac
  previous=$arg
done
if [ "$crate" = biorouter ]; then uses=yes; fi

left_out=""
case "${LIB_PART:-all}/$crate/$kind" in
  biorouter/biorouter/test) ;;
  biorouter/*/test | others/biorouter/test) left_out=yes ;;
  biorouter/*/lib) left_out=$uses ;;
  # The library comes first, because Cargo can start it before what its tests link is built.
  all/biorouter/*) exec flock "$0" "$@" ;;
esac
if [ -n "$left_out" ]; then
  echo "not built here: $crate ($kind), which the other 'lib tests (ubuntu, ...)' job builds" >&2
  args=()
  for arg in "$@"; do
    case "$arg" in
      -*) ;;
      *.rs) arg=/dev/null ;;
    esac
    args+=("$arg")
  done
  set -- "${args[@]}"
fi
exec "$@"
