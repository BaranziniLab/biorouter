#!/usr/bin/env bash
# Cargo's rustc wrapper for workspace crates in rust.yml's `lib-tests` job.
#
#   LIB_PART=biorouter|others|all  build-lib-part.sh RUSTC [ARGS...]
#
# The unit tests of the `biorouter` crate are one rustc process of 13 GB. Cargo builds
# them beside the `biorouter` library and the crates that use it, which together needs
# more memory than the 16 GB machine has, and the machine is lost. So they never build
# beside each other:
#
#   biorouter  builds the `biorouter` tests, and nothing that only the other job needs.
#   others     builds everything else.
#   all        builds everything, and the two sides take turns through a lock.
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
  all/biorouter/test) exec flock "$0" "$@" ;;
  all/*) if [ -n "$uses" ]; then exec flock --shared "$0" "$@"; fi ;;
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
